//! Source-based light field.
//!
//! Light is rebuilt every frame from what the server sends:
//!
//! * **Light sources** (`SV_SETLIGHTSOURCES`): position and
//!   perception-scaled strength of every lit item and character in view.
//!   Each source lights the ground with `strength / r^2.5` (true circular
//!   distance), out to [`LIGHT_RADIUS`] tiles. This is a little steeper than
//!   the server's `strength / (chebyshev · manhattan)`, so light pools hug
//!   their sources more tightly than classic lighting. Walls cast shadows:
//!   every source replays the server's ring-by-ring line-of-sight flood
//!   (`build_vis` / `check_vis`) on the client tile grid, using the
//!   `MF_SIGHTBLOCK` bit the server sets for sight-blocking tiles and items.
//! * **Ambient light** (`SV_SETAMBIENT8`): the daylight reaching each tile,
//!   interpolated between tile centres and eased over [`FADE_SECS`].
//! * **Visibility** (`INVIS`): a soft mask that is `0` over every hidden
//!   tile and fades in across the edge of the visible area, so the limit of
//!   sight is a smooth outline rather than a staircase of tile diamonds.
//!
//! Like the server, the light at a point is `max(sources, ambient)`; it is then
//! mapped through the classic darkness curve and tinted for
//! infravision/underwater tiles. Where there is no ambient light, the curve's
//! floor fades to black as source light drops below [`DARK_FADE_LIGHT`], so
//! light pools in darkness have a soft edge.

use std::rc::Rc;

use mag_core::constants::{INFRARED, INVIS, MF_SIGHTBLOCK, TILEX, TILEY, UWATER};
use mag_core::lighting::{LIGHT_MAX, LIGHT_RADIUS, brightness, continuous_darkness_f32};

use crate::game_map::GameMap;

/// Linear RGB brightness multiplier, each channel in `0.0..=1.0`.
pub(in crate::scenes::game) type Rgb = [f32; 3];

/// Time constant of the exponential fade of ambient light (seconds).
const FADE_SECS: f32 = 0.12;

/// Colour of the light itself: a subtle warm white applied to every lit pixel.
const LIGHT_TINT: Rgb = [1.0, 0.96, 0.88];

/// Colour multiplier for underwater tiles.
const UWATER_TINT: Rgb = [0.70, 0.88, 1.0];

/// Colour multiplier for tiles seen only through infravision.
const INFRARED_TINT: Rgb = [1.0, 0.40, 0.40];

/// Minimum brightness of infravision tiles, so they read as "seen in the dark".
const INFRARED_MIN_BRIGHTNESS: f32 = 0.55;

/// Largest per-frame origin shift (in tiles) treated as a scroll.
const MAX_SCROLL_SHIFT: i32 = 4;

/// Source light (tile-light units) below which an unlit area (ambient < 1)
/// fades towards black, so a light pool in darkness dims out gradually
/// instead of sitting at the darkness curve's floor and then cutting to the
/// black of hidden tiles.
const DARK_FADE_LIGHT: f32 = 2.0;

/// Relative amplitude of torch flicker.
const FLICKER_AMOUNT: f32 = 0.06;

/// Side length of a source's occlusion mask (tiles).
const MASK_SIDE: usize = (2 * LIGHT_RADIUS + 1) as usize;

/// Side length of the flood buffer (mask plus a one-tile border).
const FLOOD_SIDE: usize = MASK_SIDE + 2;

/// Half-width of a source's falloff pattern in lattice steps (see
/// [`LitSource::pattern`]). A step is `(¼, ±¼)` tile, so a point `(s, t)`
/// steps away is `(s² + t²) / 8` tiles² from the source; `HALF² ≥ 8 · CUTOFF`
/// guarantees everything outside the pattern is beyond the light's reach.
const PATTERN_HALF: i32 = 3 * LIGHT_RADIUS;
const _: () = assert!(PATTERN_HALF * PATTERN_HALF >= 8 * (LIGHT_RADIUS * LIGHT_RADIUS + 1));

/// Side length of a source's precomputed falloff pattern (lattice steps).
const PATTERN_SIDE: usize = (2 * PATTERN_HALF + 1) as usize;

/// Squared radius beyond which a source contributes nothing (server: `R² + 1`).
const CUTOFF_R2: f32 = (LIGHT_RADIUS * LIGHT_RADIUS + 1) as f32;

/// Squared radius where the edge taper begins, hiding the hard cutoff ring.
const TAPER_R2: f32 = ((LIGHT_RADIUS - 1) * (LIGHT_RADIUS - 1)) as f32;

/// Columns of the visibility lattice: tile centres, edge midpoints and
/// corners, i.e. half-tile spacing. Lattice index `k` is grid coordinate
/// `(k - 1) / 2`, so odd indices are tile centres.
const VIS_W: usize = 2 * TILEX + 1;

/// Rows of the visibility lattice (see [`VIS_W`]).
const VIS_H: usize = 2 * TILEY + 1;

/// Masked blur passes over the visibility lattice. More passes round the
/// outline of the visible area further, at the cost of dimming more of the
/// outermost visible tiles.
const VIS_BLUR_PASSES: usize = 3;

/// A light source prepared by the caller for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::scenes::game) struct SourceInput {
    /// View-grid tile the source stands on (anchors its occlusion mask).
    pub tile_x: i32,
    /// View-grid tile row the source stands on.
    pub tile_y: i32,
    /// Exact position in fractional grid coordinates (tile centre plus any
    /// walking offset).
    pub u: f32,
    /// Exact position, fractional grid row.
    pub v: f32,
    /// Strength in tile-light units (including flicker).
    pub strength: f32,
}

/// Deterministic flicker multiplier for a light source.
///
/// # Arguments
///
/// * `time` - Seconds since an arbitrary epoch.
/// * `seed` - Per-source seed (e.g. derived from world coordinates).
///
/// # Returns
///
/// * A multiplier within `1 ± FLICKER_AMOUNT`.
pub(in crate::scenes::game) fn flicker(time: f32, seed: u32) -> f32 {
    let p1 = (seed % 997) as f32 * 0.37;
    let p2 = (seed % 613) as f32 * 0.91;
    let w1 = 6.1 + (seed % 7) as f32 * 0.4;
    1.0 + FLICKER_AMOUNT * (0.6 * (time * w1 + p1).sin() + 0.4 * (time * 13.7 + p2).sin())
}

/// Per-tile colour tint and minimum brightness from the tile flags.
///
/// # Arguments
///
/// * `flags` - Client tile flags.
///
/// # Returns
///
/// * `(tint, min_brightness)`.
fn tile_tint(flags: u32) -> (Rgb, f32) {
    let mut tint = [1.0f32; 3];
    let mut min_b = 0.0;
    if flags & INFRARED != 0 {
        tint = mul(tint, INFRARED_TINT);
        min_b = INFRARED_MIN_BRIGHTNESS;
    }
    if flags & UWATER != 0 {
        tint = mul(tint, UWATER_TINT);
    }
    (tint, min_b)
}

/// Component-wise product of two colours.
fn mul(a: Rgb, b: Rgb) -> Rgb {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}

/// Edge taper so a source fades out smoothly at its cutoff radius.
///
/// # Arguments
///
/// * `r2` - Squared distance from the source in tiles.
///
/// # Returns
///
/// * `1.0` inside the taper, falling to `0.0` at [`CUTOFF_R2`].
fn edge_taper(r2: f32) -> f32 {
    if r2 <= TAPER_R2 {
        1.0
    } else if r2 >= CUTOFF_R2 {
        0.0
    } else {
        let t = (CUTOFF_R2 - r2) / (CUTOFF_R2 - TAPER_R2);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Distance falloff of a source: `r^-2.5` for squared distance `r2`, with the
/// source tile itself (`r < 1`) at full strength.
///
/// Steeper than inverse-square so light pools stay tight around their
/// sources; `sqrt(sqrt(r2))` keeps it cheap enough for per-vertex use.
///
/// # Arguments
///
/// * `r2` - Squared distance from the source in tiles.
///
/// # Returns
///
/// * Multiplier in `0.0..=1.0`.
#[inline]
fn falloff(r2: f32) -> f32 {
    let r2 = r2.max(1.0);
    1.0 / (r2 * r2.sqrt().sqrt())
}

/// Entries in the light-to-brightness lookup table over `0..=LIGHT_MAX`.
const BRIGHTNESS_LUT_LEN: usize = 512;

/// One source with its per-frame occlusion mask.
pub(in crate::scenes::game) struct LitSource {
    input: SourceInput,
    /// `1.0` where the source reaches the tile, `0.0` where it is shadowed;
    /// indexed `(dx + R) + (dy + R) * MASK_SIDE` relative to the source tile.
    /// Shared so a source that stays on its tile reuses last frame's mask.
    mask: Rc<[f32]>,
    /// Unit-strength light (occlusion × taper × falloff) at the floor
    /// lightmap's texel positions around the source, laid out like the
    /// texels themselves so a screen row is a contiguous slice: entry
    /// `(s + PATTERN_HALF) + (t + PATTERN_HALF) * PATTERN_SIDE` is the ground
    /// point `(s + t, s − t) / 4` tiles from the source (`s` steps one texel
    /// right, `t` one texel down). Only present for a source standing exactly
    /// on its tile centre (items, idle characters); walking characters sit
    /// between lattice points and are evaluated directly.
    pattern: Option<Rc<[f32]>>,
}

impl LitSource {
    /// Mask value at tile offset `(dx, dy)` from the source tile.
    fn mask_at(&self, dx: i32, dy: i32) -> f32 {
        let r = LIGHT_RADIUS;
        if dx < -r || dx > r || dy < -r || dy > r {
            return 0.0;
        }
        self.mask[((dx + r) + (dy + r) * MASK_SIDE as i32) as usize]
    }

    /// Exact source position in fractional grid coordinates.
    ///
    /// # Returns
    ///
    /// * `(u, v)`.
    pub(in crate::scenes::game) fn position(&self) -> (f32, f32) {
        (self.input.u, self.input.v)
    }

    /// Light contributed at fractional grid point `(u, v)`.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * Light in tile-light units (`0.0` beyond the cutoff or in shadow).
    #[inline]
    pub(in crate::scenes::game) fn light_at(&self, u: f32, v: f32) -> f32 {
        self.input.strength * self.unit_light_at(u, v)
    }

    /// Light a unit-strength copy of this source contributes at `(u, v)`:
    /// occlusion × edge taper × distance falloff.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * Multiplier in `0.0..=1.0` (`0.0` beyond the cutoff or in shadow).
    #[inline]
    fn unit_light_at(&self, u: f32, v: f32) -> f32 {
        let (du, dv) = (u - self.input.u, v - self.input.v);
        let r2 = du * du + dv * dv;
        if r2 >= CUTOFF_R2 {
            return 0.0;
        }
        // Occlusion is defined per tile; interpolate it between tile centres
        // so shadow edges are soft instead of tile-shaped.
        let (fu, fv) = (u.floor(), v.floor());
        let (tx, ty) = (u - fu, v - fv);
        let (bx, by) = (fu as i32 - self.input.tile_x, fv as i32 - self.input.tile_y);
        let m = self.mask_at(bx, by) * (1.0 - tx) * (1.0 - ty)
            + self.mask_at(bx + 1, by) * tx * (1.0 - ty)
            + self.mask_at(bx, by + 1) * (1.0 - tx) * ty
            + self.mask_at(bx + 1, by + 1) * tx * ty;
        if m <= 0.0 {
            return 0.0;
        }
        m * edge_taper(r2) * falloff(r2)
    }

    /// Adds this source's light to a run of consecutive lightmap texels.
    ///
    /// Element `k` of `out` is the ground point `(qu + k, qv + k) / 4`, i.e.
    /// one screen row of the floor lightmap starting at `(qu, qv) / 4`. The
    /// result is bit-identical to adding [`LitSource::light_at`] at every
    /// point, but a source with a precomputed pattern adds a contiguous slice
    /// of it instead of evaluating each point.
    ///
    /// # Arguments
    ///
    /// * `qu` - Grid column of the first point, in quarter tiles.
    /// * `qv` - Grid row of the first point, in quarter tiles.
    /// * `out` - Per-texel light accumulators to add to.
    pub(in crate::scenes::game) fn add_row(&self, qu: i32, qv: i32, out: &mut [f32]) {
        let (ku, kv) = (qu - 4 * self.input.tile_x, qv - 4 * self.input.tile_y);
        let pattern = match &self.pattern {
            // Texel rows always have even `ku + kv`; anything else is off
            // the pattern's lattice.
            Some(p) if (ku + kv) % 2 == 0 => p,
            _ => {
                for (k, acc) in (0..).zip(out.iter_mut()) {
                    *acc += self.light_at((qu + k) as f32 * 0.25, (qv + k) as f32 * 0.25);
                }
                return;
            }
        };
        let (s0, t) = ((ku + kv) / 2, (ku - kv) / 2);
        if t.abs() > PATTERN_HALF {
            return;
        }
        let first = (-PATTERN_HALF - s0).max(0);
        let last = (PATTERN_HALF - s0).min(out.len() as i32 - 1);
        if first > last {
            return;
        }
        let row = &pattern[(t + PATTERN_HALF) as usize * PATTERN_SIDE..][..PATTERN_SIDE];
        let from = (s0 + first + PATTERN_HALF) as usize;
        let n = (last - first + 1) as usize;
        let strength = self.input.strength;
        for (acc, &w) in out[first as usize..][..n]
            .iter_mut()
            .zip(&row[from..from + n])
        {
            *acc += strength * w;
        }
    }

    /// Precomputes [`LitSource::pattern`] for a source on its tile centre.
    ///
    /// # Returns
    ///
    /// * The unit-strength pattern (see [`LitSource::pattern`]).
    fn falloff_pattern(&self) -> Rc<[f32]> {
        let (qx, qy) = (4 * self.input.tile_x, 4 * self.input.tile_y);
        let mut pattern = vec![0.0f32; PATTERN_SIDE * PATTERN_SIDE];
        for t in -PATTERN_HALF..=PATTERN_HALF {
            for s in -PATTERN_HALF..=PATTERN_HALF {
                // Same expressions as `add_row`'s direct path, so the lookup
                // is bit-identical to evaluating the point.
                let (u, v) = ((qx + s + t) as f32 * 0.25, (qy + s - t) as f32 * 0.25);
                let idx = (s + PATTERN_HALF) as usize + (t + PATTERN_HALF) as usize * PATTERN_SIDE;
                pattern[idx] = self.unit_light_at(u, v);
            }
        }
        pattern.into()
    }
}

/// Light field for the visible `TILEX × TILEY` grid.
#[derive(Default)]
pub(in crate::scenes::game) struct LightField {
    /// Eased ambient light per tile (meaningful for visible tiles).
    ambient_shown: Vec<f32>,
    /// Whether each tile was visible at the last update.
    visible: Vec<bool>,
    /// Ambient for visible tiles, neighbour average for hidden ones.
    ambient: Vec<f32>,
    /// Tint per tile (filled like `ambient`).
    tint: Vec<Rgb>,
    /// Minimum brightness per tile (infravision floor).
    min_brightness: Vec<f32>,
    /// Whether `ambient`/`tint` hold a value for the tile.
    has_value: Vec<bool>,
    /// Sight/light-blocking tiles.
    blocked: Vec<bool>,
    /// `blocked` as it was when the masks in `sources` were built; while it
    /// is unchanged, a source on the same tile reuses its mask.
    mask_blocked: Vec<bool>,
    /// This frame's sources with occlusion masks.
    sources: Vec<LitSource>,
    /// Per-tile `[ambient, r, g, b, min_brightness]` pre-multiplied by the
    /// tile's weight, for closure-free bilinear sampling.
    params: Vec<[f32; 5]>,
    /// `1.0` for tiles with a value, `0.0` otherwise.
    weight: Vec<f32>,
    /// Brightness for evenly spaced light values in `0..=LIGHT_MAX`.
    lut: Vec<f32>,
    /// Soft visibility on the half-tile lattice (see [`VIS_W`]).
    vis_lattice: Vec<f32>,
    /// Scratch buffer for blurring `vis_lattice`.
    vis_scratch: Vec<f32>,
    /// `visible` as it was when `vis_lattice` was built. The lattice only
    /// depends on `visible`, which changes at most once per server tick, so
    /// it is rebuilt only when this differs.
    vis_built_from: Vec<bool>,
    /// World coordinate of grid tile `(0, 0)` at the last update.
    origin: Option<(i32, i32)>,
}

impl LightField {
    /// Rebuilds the field from the current map and light sources.
    ///
    /// # Arguments
    ///
    /// * `map` - Current client map.
    /// * `sources` - This frame's light sources.
    /// * `dt` - Seconds since the previous update (drives the ambient fade).
    pub(in crate::scenes::game) fn update(
        &mut self,
        map: &GameMap,
        sources: &[SourceInput],
        dt: f32,
    ) {
        let total = TILEX * TILEY;
        if self.ambient_shown.len() != total {
            self.ambient_shown = vec![0.0; total];
            self.visible = vec![false; total];
            self.ambient = vec![0.0; total];
            self.tint = vec![[1.0; 3]; total];
            self.min_brightness = vec![0.0; total];
            self.has_value = vec![false; total];
            self.blocked = vec![false; total];
            self.params = vec![[0.0; 5]; total];
            self.weight = vec![0.0; total];
            self.vis_lattice = vec![0.0; VIS_W * VIS_H];
            self.vis_scratch = vec![0.0; VIS_W * VIS_H];
            self.vis_built_from.clear();
            self.mask_blocked.clear();
            self.sources.clear();
            self.origin = None;
        }
        if self.lut.is_empty() {
            let max = f32::from(LIGHT_MAX);
            self.lut = (0..BRIGHTNESS_LUT_LEN)
                .map(|k| {
                    let light = k as f32 * max / (BRIGHTNESS_LUT_LEN - 1) as f32;
                    brightness(continuous_darkness_f32(light))
                })
                .collect();
        }

        let origin = map.tile_at_xy(TILEX / 2, TILEY / 2).map(|t| {
            (
                i32::from(t.x) - (TILEX / 2) as i32,
                i32::from(t.y) - (TILEY / 2) as i32,
            )
        });
        match (self.origin, origin) {
            (Some(old), Some(new)) if old != new => self.shift(new.0 - old.0, new.1 - old.1),
            (None, _) => self.visible.fill(false),
            _ => {}
        }
        self.origin = origin;

        let alpha = if FADE_SECS > 0.0 {
            1.0 - (-dt.max(0.0) / FADE_SECS).exp()
        } else {
            1.0
        };
        for i in 0..total {
            let Some(tile) = map.tile_at_index(i) else {
                continue;
            };
            self.blocked[i] = tile.flags2 & MF_SIGHTBLOCK != 0;
            let vis = tile.flags & INVIS == 0;
            if vis {
                let target = f32::from(tile.ambient);
                if self.visible[i] {
                    self.ambient_shown[i] += (target - self.ambient_shown[i]) * alpha;
                } else {
                    self.ambient_shown[i] = target;
                }
                let (tint, min_b) = tile_tint(tile.flags);
                self.tint[i] = tint;
                self.min_brightness[i] = min_b;
            }
            self.visible[i] = vis;
        }
        self.fill_hidden();
        if self.vis_built_from != self.visible {
            self.build_visibility();
            self.vis_built_from.clone_from(&self.visible);
        }
        for i in 0..total {
            let w = if self.has_value[i] { 1.0 } else { 0.0 };
            let [r, g, b] = self.tint[i];
            self.params[i] = [
                self.ambient[i] * w,
                r * w,
                g * w,
                b * w,
                self.min_brightness[i] * w,
            ];
            self.weight[i] = w;
        }

        // A mask depends only on `blocked` and the source's tile, both of
        // which change at most once per server tick, so carry masks (and the
        // falloff patterns built from them) over between frames instead of
        // re-running the flood for every source.
        let reuse = self.mask_blocked == self.blocked;
        let previous = std::mem::take(&mut self.sources);
        self.sources.reserve(sources.len());
        for &input in sources {
            let cached = reuse
                .then(|| {
                    previous
                        .iter()
                        .find(|s| s.input.tile_x == input.tile_x && s.input.tile_y == input.tile_y)
                })
                .flatten();
            let mask = cached.map_or_else(
                || self.occlusion_mask(input.tile_x, input.tile_y).into(),
                |s| Rc::clone(&s.mask),
            );
            let mut lit = LitSource {
                input,
                mask,
                pattern: None,
            };
            let centred = input.u == input.tile_x as f32 && input.v == input.tile_y as f32;
            if centred {
                let shared = cached.and_then(|s| s.pattern.as_ref()).map(Rc::clone);
                lit.pattern = Some(shared.unwrap_or_else(|| lit.falloff_pattern()));
            }
            self.sources.push(lit);
        }
        if !reuse {
            self.mask_blocked.clone_from(&self.blocked);
        }
    }

    /// Moves eased ambient values with a map scroll.
    ///
    /// # Arguments
    ///
    /// * `dx` - Change of the grid origin's world X.
    /// * `dy` - Change of the grid origin's world Y.
    fn shift(&mut self, dx: i32, dy: i32) {
        if dx.abs() > MAX_SCROLL_SHIFT || dy.abs() > MAX_SCROLL_SHIFT {
            self.visible.fill(false);
            return;
        }
        let old_shown = self.ambient_shown.clone();
        let old_visible = self.visible.clone();
        for gy in 0..TILEY as i32 {
            for gx in 0..TILEX as i32 {
                let (ox, oy) = (gx + dx, gy + dy);
                let i = (gx + gy * TILEX as i32) as usize;
                if (0..TILEX as i32).contains(&ox) && (0..TILEY as i32).contains(&oy) {
                    let o = (ox + oy * TILEX as i32) as usize;
                    self.ambient_shown[i] = old_shown[o];
                    self.visible[i] = old_visible[o];
                } else {
                    self.visible[i] = false;
                }
            }
        }
    }

    /// Fills hidden tiles' ambient and tint with their visible 8-neighbours'
    /// average so they never darken the edges of visible tiles.
    fn fill_hidden(&mut self) {
        for y in 0..TILEY {
            for x in 0..TILEX {
                let i = x + y * TILEX;
                if self.visible[i] {
                    self.ambient[i] = self.ambient_shown[i];
                    self.has_value[i] = true;
                    continue;
                }
                let (mut amb, mut tint, mut min_b, mut n) = (0.0f32, [0.0f32; 3], 0.0f32, 0.0f32);
                for ny in y.saturating_sub(1)..=(y + 1).min(TILEY - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(TILEX - 1) {
                        let j = nx + ny * TILEX;
                        if self.visible[j] {
                            amb += self.ambient_shown[j];
                            for c in 0..3 {
                                tint[c] += self.tint[j][c];
                            }
                            min_b += self.min_brightness[j];
                            n += 1.0;
                        }
                    }
                }
                self.has_value[i] = n > 0.0;
                if n > 0.0 {
                    self.ambient[i] = amb / n;
                    self.tint[i] = tint.map(|c| c / n);
                    self.min_brightness[i] = min_b / n;
                } else {
                    self.ambient[i] = 0.0;
                    self.tint[i] = [1.0; 3];
                    self.min_brightness[i] = 0.0;
                }
            }
        }
    }

    /// Rebuilds the soft visibility lattice from the tiles' visibility.
    ///
    /// A lattice point starts at `1.0` only when every tile it touches is
    /// visible (a tile centre touches one tile, an edge midpoint two, a corner
    /// four), so whole hidden diamonds are `0.0`. Masked blur passes then
    /// round the outline while keeping those points at `0.0`.
    fn build_visibility(&mut self) {
        // Grid tiles a lattice index touches along one axis.
        let span = |k: usize| -> (i32, i32) {
            let k = k as i32;
            if k % 2 == 1 {
                ((k - 1) / 2, (k - 1) / 2)
            } else {
                (k / 2 - 1, k / 2)
            }
        };
        let visible = |x: i32, y: i32| {
            (0..TILEX as i32).contains(&x)
                && (0..TILEY as i32).contains(&y)
                && self.visible[x as usize + y as usize * TILEX]
        };
        for j in 0..VIS_H {
            let (y0, y1) = span(j);
            for i in 0..VIS_W {
                let (x0, x1) = span(i);
                let all = (y0..=y1).all(|y| (x0..=x1).all(|x| visible(x, y)));
                self.vis_lattice[i + j * VIS_W] = if all { 1.0 } else { 0.0 };
            }
        }

        for _ in 0..VIS_BLUR_PASSES {
            let (src, dst) = (&self.vis_lattice, &mut self.vis_scratch);
            for j in 0..VIS_H {
                for i in 0..VIS_W {
                    let idx = i + j * VIS_W;
                    // Blurring never zeroes a positive point, so `> 0` is
                    // still exactly the original mask.
                    if src[idx] <= 0.0 {
                        dst[idx] = 0.0;
                        continue;
                    }
                    // 3×3 tent kernel (1 2 1 / 2 4 2 / 1 2 1) / 16; outside is 0.
                    let mut sum = 0.0;
                    for dj in -1i32..=1 {
                        let y = j as i32 + dj;
                        if !(0..VIS_H as i32).contains(&y) {
                            continue;
                        }
                        for di in -1i32..=1 {
                            let x = i as i32 + di;
                            if !(0..VIS_W as i32).contains(&x) {
                                continue;
                            }
                            let w = ((2 - di.abs()) * (2 - dj.abs())) as f32;
                            sum += w * src[x as usize + y as usize * VIS_W];
                        }
                    }
                    dst[idx] = sum / 16.0;
                }
            }
            std::mem::swap(&mut self.vis_lattice, &mut self.vis_scratch);
        }
    }

    /// How much of the point `(u, v)` lies in the visible area.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * `0.0` over hidden tiles, rising smoothly to `1.0` inside the
    ///   visible area.
    #[inline]
    pub(in crate::scenes::game) fn visibility(&self, u: f32, v: f32) -> f32 {
        if self.vis_lattice.is_empty() {
            return 1.0;
        }
        let (lu, lv) = (2.0 * u + 1.0, 2.0 * v + 1.0);
        let (fu, fv) = (lu.floor(), lv.floor());
        let (fx, fy) = (lu - fu, lv - fv);
        let (x0, y0) = (fu as i32, fv as i32);
        let at = |x: i32, y: i32| {
            if (0..VIS_W as i32).contains(&x) && (0..VIS_H as i32).contains(&y) {
                self.vis_lattice[x as usize + y as usize * VIS_W]
            } else {
                0.0
            }
        };
        let s = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + at(x0 + 1, y0) * fx * (1.0 - fy)
            + at(x0, y0 + 1) * (1.0 - fx) * fy
            + at(x0 + 1, y0 + 1) * fx * fy;
        s * s * (3.0 - 2.0 * s)
    }

    /// Whether grid tile `(x, y)` blocks light; tiles outside the grid do.
    fn is_blocked(&self, x: i32, y: i32) -> bool {
        if !(0..TILEX as i32).contains(&x) || !(0..TILEY as i32).contains(&y) {
            return true;
        }
        self.blocked[x as usize + y as usize * TILEX]
    }

    /// Replays the server's light line-of-sight for a source on tile
    /// `(sx, sy)`: a ring-by-ring flood (`build_vis`) that only enters
    /// unblocked tiles touching the previous ring, followed by `check_vis`
    /// (a tile is lit when any 8-neighbour was reached, so wall faces light up).
    ///
    /// # Arguments
    ///
    /// * `sx` - Source grid column.
    /// * `sy` - Source grid row.
    ///
    /// # Returns
    ///
    /// * The `MASK_SIDE × MASK_SIDE` mask (see [`LitSource::mask`]).
    fn occlusion_mask(&self, sx: i32, sy: i32) -> Vec<f32> {
        let r = LIGHT_RADIUS;
        let side = FLOOD_SIDE as i32;
        let off = r + 1;
        let mut vis = vec![0i8; FLOOD_SIDE * FLOOD_SIDE];
        let at = |vis: &[i8], lx: i32, ly: i32| vis[(lx + ly * side) as usize];
        let neighbour_has = |vis: &[i8], lx: i32, ly: i32, value: i8| {
            (-1..=1).any(|dy| {
                (-1..=1).any(|dx| (dx != 0 || dy != 0) && at(vis, lx + dx, ly + dy) == value)
            })
        };

        vis[(off + off * side) as usize] = 1;
        for dist in 1..=r {
            let visit = |vis: &mut Vec<i8>, dx: i32, dy: i32| {
                let (lx, ly) = (dx + off, dy + off);
                if !self.is_blocked(sx + dx, sy + dy)
                    && neighbour_has(vis, lx, ly, dist as i8)
                    && vis[(lx + ly * side) as usize] == 0
                {
                    vis[(lx + ly * side) as usize] = (dist + 1) as i8;
                }
            };
            for dx in -dist..=dist {
                visit(&mut vis, dx, -dist);
                visit(&mut vis, dx, dist);
            }
            for dy in (-dist + 1)..dist {
                visit(&mut vis, -dist, dy);
                visit(&mut vis, dist, dy);
            }
        }

        let mut mask = vec![0.0f32; MASK_SIDE * MASK_SIDE];
        for dy in -r..=r {
            for dx in -r..=r {
                let (lx, ly) = (dx + off, dy + off);
                let lit = (dx == 0 && dy == 0)
                    || (-1..=1).any(|ny| {
                        (-1..=1).any(|nx| (nx != 0 || ny != 0) && at(&vis, lx + nx, ly + ny) != 0)
                    });
                if lit {
                    mask[((dx + r) + (dy + r) * MASK_SIDE as i32) as usize] = 1.0;
                }
            }
        }
        mask
    }

    /// Bilinear sample of the per-tile `[ambient, r, g, b, min_brightness]`
    /// over tiles with a value (weights renormalised).
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * The interpolated parameters, or `None` when no nearby tile has a value.
    #[inline]
    fn params_at(&self, u: f32, v: f32) -> Option<[f32; 5]> {
        let (fu, fv) = (u.floor(), v.floor());
        let (fx, fy) = (u - fu, v - fv);
        let (x0, y0) = (fu as i32, fv as i32);
        let mut sum = [0.0f32; 5];
        let mut wsum = 0.0f32;
        let mut add = |x: i32, y: i32, w: f32| {
            if w > 0.0 && x >= 0 && y >= 0 && (x as usize) < TILEX && (y as usize) < TILEY {
                let t = x as usize + y as usize * TILEX;
                let p = &self.params[t];
                sum[0] += p[0] * w;
                sum[1] += p[1] * w;
                sum[2] += p[2] * w;
                sum[3] += p[3] * w;
                sum[4] += p[4] * w;
                wsum += self.weight[t] * w;
            }
        };
        add(x0, y0, (1.0 - fx) * (1.0 - fy));
        add(x0 + 1, y0, fx * (1.0 - fy));
        add(x0, y0 + 1, (1.0 - fx) * fy);
        add(x0 + 1, y0 + 1, fx * fy);
        if wsum > 0.0 {
            let inv = 1.0 / wsum;
            Some([
                sum[0] * inv,
                sum[1] * inv,
                sum[2] * inv,
                sum[3] * inv,
                sum[4] * inv,
            ])
        } else {
            None
        }
    }

    /// This frame's sources (for callers that splat them over a grid).
    ///
    /// # Returns
    ///
    /// * The sources with their occlusion masks.
    pub(in crate::scenes::game) fn sources(&self) -> &[LitSource] {
        &self.sources
    }

    /// Light value (tile-light units, `0..=LIGHT_MAX`) at fractional grid
    /// coordinates, where integer coordinates are tile centres.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * `max(sum of sources, ambient)`, clamped.
    #[cfg(test)]
    pub(in crate::scenes::game) fn light(&self, u: f32, v: f32) -> f32 {
        let sources: f32 = self.sources.iter().map(|s| s.light_at(u, v)).sum();
        let ambient = self.params_at(u, v).map_or(0.0, |p| p[0]);
        sources.max(ambient).clamp(0.0, f32::from(LIGHT_MAX))
    }

    /// Colour multiplier at `(u, v)` given the summed source light there.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    /// * `source_light` - Sum of [`LitSource::light_at`] over all sources.
    ///
    /// # Returns
    ///
    /// * RGB brightness multiplier.
    #[inline]
    pub(in crate::scenes::game) fn shade(&self, u: f32, v: f32, source_light: f32) -> Rgb {
        let p = self.params_at(u, v).unwrap_or([0.0, 1.0, 1.0, 1.0, 0.0]);
        let max = f32::from(LIGHT_MAX);
        let light = source_light.max(p[0]).clamp(0.0, max);
        let k = (light * (BRIGHTNESS_LUT_LEN - 1) as f32 / max + 0.5) as usize;
        // Where no ambient light reaches, fade the curve's floor out to black
        // as the sources' light runs out.
        let t = (source_light / DARK_FADE_LIGHT).clamp(0.0, 1.0);
        let fade = p[0].clamp(0.0, 1.0).max(t * t * (3.0 - 2.0 * t));
        let b = (self.lut[k.min(BRIGHTNESS_LUT_LEN - 1)] * fade).max(p[4]);
        [
            (p[1] * b * LIGHT_TINT[0]).clamp(0.0, 1.0),
            (p[2] * b * LIGHT_TINT[1]).clamp(0.0, 1.0),
            (p[3] * b * LIGHT_TINT[2]).clamp(0.0, 1.0),
        ]
    }

    /// Colour multiplier at fractional grid coordinates.
    ///
    /// # Arguments
    ///
    /// * `u` - Fractional grid column.
    /// * `v` - Fractional grid row.
    ///
    /// # Returns
    ///
    /// * RGB brightness multiplier.
    pub(in crate::scenes::game) fn sample(&self, u: f32, v: f32) -> Rgb {
        let mut light = 0.0;
        for s in &self.sources {
            light += s.light_at(u, v);
        }
        self.shade(u, v, light)
    }

    /// Whether tile `(x, y)` was visible (not `INVIS`) at the last update.
    ///
    /// # Arguments
    ///
    /// * `x` - Grid column.
    /// * `y` - Grid row.
    ///
    /// # Returns
    ///
    /// * `false` for hidden or out-of-range tiles.
    #[cfg(test)]
    pub(in crate::scenes::game) fn is_visible(&self, x: usize, y: usize) -> bool {
        x < TILEX && y < TILEY && self.visible.get(x + y * TILEX).copied().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark_map() -> GameMap {
        GameMap::new()
    }

    fn source_at(x: i32, y: i32, strength: f32) -> SourceInput {
        SourceInput {
            tile_x: x,
            tile_y: y,
            u: x as f32,
            v: y as f32,
            strength,
        }
    }

    fn field(map: &GameMap, sources: &[SourceInput]) -> LightField {
        let mut f = LightField::default();
        f.update(map, sources, 0.0);
        f
    }

    #[test]
    fn source_falls_off_steeper_than_inverse_square() {
        let f = field(&dark_map(), &[source_at(40, 40, 60.0)]);
        assert_eq!(f.light(40.0, 40.0), 60.0);
        assert_eq!(f.light(40.5, 40.0), 60.0);
        assert!((f.light(41.0, 40.0) - 60.0).abs() < 1e-3);
        assert!((f.light(44.0, 40.0) - 60.0 / 32.0).abs() < 1e-3);
        assert!(f.light(42.0, 40.0) < 60.0 / 4.0);
        assert_eq!(f.light(51.0, 40.0), 0.0);
    }

    #[test]
    fn source_light_is_circular_in_ground_space() {
        let f = field(&dark_map(), &[source_at(40, 40, 60.0)]);
        let d = 3.0 / std::f32::consts::SQRT_2;
        assert!((f.light(43.0, 40.0) - f.light(40.0 + d, 40.0 + d)).abs() < 0.05);
    }

    #[test]
    fn edge_taper_reaches_zero_at_cutoff() {
        assert_eq!(edge_taper(0.0), 1.0);
        assert_eq!(edge_taper(TAPER_R2), 1.0);
        assert_eq!(edge_taper(CUTOFF_R2), 0.0);
        let mid = edge_taper((TAPER_R2 + CUTOFF_R2) / 2.0);
        assert!(mid > 0.0 && mid < 1.0);
    }

    #[test]
    fn walls_cast_shadows_but_their_faces_are_lit() {
        let mut map = dark_map();
        // Vertical wall at x = 43 spanning y = 30..=50.
        for y in 30..=50 {
            let i = GameMap::tile_index(43, y).unwrap();
            map.tile_at_index_mut(i).unwrap().flags2 = MF_SIGHTBLOCK;
        }
        let f = field(&map, &[source_at(40, 40, 60.0)]);
        assert!(f.light(43.0, 40.0) > 0.0, "wall face lit");
        assert_eq!(f.light(45.0, 40.0), 0.0, "behind the wall is dark");
        // Same distance with no wall in between stays lit.
        assert!(f.light(35.0, 40.0) > 0.0);
    }

    #[test]
    fn ambient_wins_over_weaker_sources() {
        let mut map = dark_map();
        for i in 0..map.len() {
            map.tile_at_index_mut(i).unwrap().ambient = 30;
        }
        let f = field(&map, &[source_at(40, 40, 60.0)]);
        assert_eq!(f.light(40.0, 40.0), 60.0);
        assert!((f.light(45.0, 40.0) - 30.0).abs() < 1e-3);
    }

    #[test]
    fn sources_add_and_negative_sources_darken() {
        let both = field(
            &dark_map(),
            &[source_at(40, 40, 30.0), source_at(42, 40, 30.0)],
        );
        assert!((both.light(41.0, 40.0) - 60.0).abs() < 1e-3);
        let cancel = field(
            &dark_map(),
            &[source_at(40, 40, 30.0), source_at(40, 40, -30.0)],
        );
        assert_eq!(cancel.light(40.0, 40.0), 0.0);
    }

    #[test]
    fn moving_source_uses_its_exact_position() {
        let mut src = source_at(40, 40, 60.0);
        src.u = 40.5;
        let f = field(&dark_map(), &[src]);
        assert!(f.light(41.0, 40.0) > f.light(39.0, 40.0));
    }

    #[test]
    fn hidden_tiles_take_neighbour_ambient() {
        let mut map = dark_map();
        for i in 0..map.len() {
            map.tile_at_index_mut(i).unwrap().ambient = LIGHT_MAX;
        }
        let i = GameMap::tile_index(5, 5).unwrap();
        let t = map.tile_at_index_mut(i).unwrap();
        t.flags = INVIS;
        t.ambient = 0;
        let f = field(&map, &[]);
        assert!(!f.is_visible(5, 5));
        assert_eq!(f.light(5.0, 5.0), f32::from(LIGHT_MAX));
    }

    #[test]
    fn ambient_fades_in_and_follows_scrolls() {
        let mut map = dark_map();
        let mut f = LightField::default();
        f.update(&map, &[], 0.0);
        for i in 0..map.len() {
            map.tile_at_index_mut(i).unwrap().ambient = LIGHT_MAX;
        }
        f.update(&map, &[], FADE_SECS);
        let partial = f.light(10.0, 10.0);
        assert!(partial > 0.0 && partial < f32::from(LIGHT_MAX));

        // Scroll one column: the eased value moves with its world tile.
        let i = GameMap::tile_index(20, 10).unwrap();
        map.tile_at_index_mut(i).unwrap().ambient = 0;
        f.update(&map, &[], 100.0);
        let dark = f.light(20.0, 10.0);
        map.scroll_right();
        map.set_origin(1, 0);
        f.update(&map, &[], 0.0);
        assert!((f.light(19.0, 10.0) - dark).abs() < 1e-3);
    }

    #[test]
    fn tints_and_infravision_floor() {
        let mut map = dark_map();
        let i = GameMap::tile_index(10, 10).unwrap();
        map.tile_at_index_mut(i).unwrap().flags = INFRARED;
        let j = GameMap::tile_index(30, 30).unwrap();
        let t = map.tile_at_index_mut(j).unwrap();
        t.flags = UWATER;
        t.ambient = LIGHT_MAX;
        let k = GameMap::tile_index(50, 50).unwrap();
        map.tile_at_index_mut(k).unwrap().ambient = 1;
        let f = field(&map, &[]);
        let ratio = |c: Rgb, a: usize, b: usize| c[a] / c[b];
        // Infravision shows unlit tiles, tinted redder than plain light.
        let infra = f.sample(10.0, 10.0);
        assert!(infra[0] > f.sample(20.0, 20.0)[0]);
        assert!(ratio(infra, 1, 0) < ratio(LIGHT_TINT, 1, 0));
        // Underwater is bluer than plain light.
        let water = f.sample(30.0, 30.0);
        assert!(ratio(water, 2, 0) > ratio(LIGHT_TINT, 2, 0));
        // Plain light is the darkness curve's brightness in the light's colour.
        let b = brightness(continuous_darkness_f32(1.0));
        assert_eq!(f.sample(50.0, 50.0), LIGHT_TINT.map(|c| b * c));
    }

    #[test]
    fn light_pool_in_darkness_fades_to_black() {
        let f = field(&dark_map(), &[source_at(40, 40, 250.0)]);
        let lum = |x: f32| f.sample(x, 40.0).iter().sum::<f32>();
        let floor = brightness(continuous_darkness_f32(0.0)) * LIGHT_TINT.iter().sum::<f32>();
        let xs: Vec<f32> = (0..=(LIGHT_RADIUS + 1) * 10)
            .map(|d| 40.0 + d as f32 / 10.0)
            .collect();
        let profile: Vec<f32> = xs.iter().map(|&x| lum(x)).collect();
        assert!(profile[0] > 0.0);
        assert!(profile.windows(2).all(|w| w[1] <= w[0]), "{profile:?}");
        assert_eq!(*profile.last().unwrap(), 0.0);
        // Where the curve has bottomed out, weak source light dims below its
        // floor instead of holding there until the edge of sight.
        let faded: Vec<f32> = xs
            .iter()
            .filter(|&&x| {
                let l = f.light(x, 40.0);
                l > 0.0
                    && l < DARK_FADE_LIGHT / 2.0
                    && continuous_darkness_f32(l) >= continuous_darkness_f32(0.0)
            })
            .map(|&x| lum(x))
            .collect();
        assert!(!faded.is_empty());
        assert!(faded.iter().all(|&l| l < floor), "{faded:?}");
    }

    #[test]
    fn visibility_is_zero_over_hidden_tiles_and_fades_in() {
        let mut map = dark_map();
        // Hide everything with x >= 40.
        for y in 0..TILEY {
            for x in 40..TILEX {
                let i = GameMap::tile_index(x, y).unwrap();
                map.tile_at_index_mut(i).unwrap().flags = INVIS;
            }
        }
        let f = field(&map, &[]);
        // The whole hidden diamond, corners included, is fully dark.
        for (u, v) in [(40.0, 20.0), (39.5, 20.0), (39.5, 19.5), (39.5, 20.5)] {
            assert_eq!(f.visibility(u, v), 0.0, "({u}, {v})");
        }
        // Well inside the visible area it is fully visible.
        assert_eq!(f.visibility(30.0, 20.0), 1.0);
        // It rises monotonically across the boundary.
        let mut prev = 0.0;
        for k in 0..=40 {
            let u = 39.5 - k as f32 * 0.1;
            let vis = f.visibility(u, 20.0);
            assert!(vis >= prev - 1e-6, "u {u}");
            prev = vis;
        }
        assert!(f.visibility(39.0, 20.0) > 0.0 && f.visibility(39.0, 20.0) < 1.0);
        // Visibility only affects the floor lightmap, not sprite shading.
        assert_eq!(f.sample(39.0, 20.0), f.sample(30.0, 20.0));
    }

    #[test]
    fn occlusion_masks_are_reused_until_walls_change() {
        let mut map = dark_map();
        let mut f = LightField::default();
        let mut src = source_at(40, 40, 60.0);
        f.update(&map, &[src], 0.0);
        let first = Rc::clone(&f.sources()[0].mask);

        // Same tile, new sub-tile position and flicker: the mask is shared.
        src.u = 40.3;
        src.strength = 55.0;
        f.update(&map, &[src, source_at(45, 40, 30.0)], 0.0);
        assert!(Rc::ptr_eq(&first, &f.sources()[0].mask));
        assert_eq!(f.sources()[0].position(), (40.3, 40.0));

        // A new wall invalidates every mask and its shadow shows up.
        for y in 30..=50 {
            let i = GameMap::tile_index(43, y).unwrap();
            map.tile_at_index_mut(i).unwrap().flags2 = MF_SIGHTBLOCK;
        }
        f.update(&map, &[source_at(40, 40, 60.0)], 0.0);
        assert!(!Rc::ptr_eq(&first, &f.sources()[0].mask));
        assert_eq!(f.light(45.0, 40.0), 0.0);
    }

    #[test]
    fn visibility_lattice_follows_newly_hidden_tiles() {
        let mut map = dark_map();
        let mut f = LightField::default();
        f.update(&map, &[], 0.0);
        f.update(&map, &[], 0.0);
        assert_eq!(f.visibility(50.0, 20.0), 1.0);
        for y in 0..TILEY {
            for x in 40..TILEX {
                let i = GameMap::tile_index(x, y).unwrap();
                map.tile_at_index_mut(i).unwrap().flags = INVIS;
            }
        }
        f.update(&map, &[], 0.0);
        assert_eq!(f.visibility(50.0, 20.0), 0.0);
        assert_eq!(f.visibility(30.0, 20.0), 1.0);
    }

    #[test]
    fn falloff_pattern_rows_match_direct_evaluation() {
        let mut map = dark_map();
        for y in 30..=50 {
            let i = GameMap::tile_index(43, y).unwrap();
            map.tile_at_index_mut(i).unwrap().flags2 = MF_SIGHTBLOCK;
        }
        let mut walking = source_at(30, 40, 40.0);
        walking.u = 30.37;
        let mut f = LightField::default();
        f.update(&map, &[source_at(40, 40, 57.3), walking], 0.0);
        let (lit, moving) = (&f.sources()[0], &f.sources()[1]);
        assert!(lit.pattern.is_some() && moving.pattern.is_none());

        // `add_row` must equal summing `light_at` along the row, for rows on
        // and off the pattern's lattice (odd `qu + qv`) and for rows that
        // start before, inside or after the light's reach.
        let row = |src: &LitSource, qu: i32, qv: i32, len: usize| {
            let mut out = vec![0.5f32; len];
            src.add_row(qu, qv, &mut out);
            out
        };
        let direct = |src: &LitSource, qu: i32, qv: i32, len: usize| {
            (0..len as i32)
                .map(|k| 0.5 + src.light_at((qu + k) as f32 * 0.25, (qv + k) as f32 * 0.25))
                .collect::<Vec<f32>>()
        };
        let reach = 4 * (LIGHT_RADIUS + 2);
        for src in [lit, moving] {
            let (cu, cv) = (4 * src.input.tile_x, 4 * src.input.tile_y);
            for dt in -reach..=reach {
                for start in [-2 * reach, -reach / 2, 0, 7, reach] {
                    for len in [1, 13, 2 * reach as usize + 5] {
                        let (qu, qv) = (cu + start + dt, cv + start - dt);
                        assert_eq!(
                            row(src, qu, qv, len),
                            direct(src, qu, qv, len),
                            "start ({qu}, {qv}) len {len}"
                        );
                        assert_eq!(row(src, qu + 1, qv, len), direct(src, qu + 1, qv, len));
                    }
                }
            }
        }
        // The wall's shadow is baked into the pattern.
        assert_eq!(row(lit, 4 * 45, 4 * 40, 1), vec![0.5]);
        assert!(row(lit, 4 * 37, 4 * 40, 1)[0] > 0.5);

        // Flicker changes the strength, not the shared pattern.
        let first = Rc::clone(lit.pattern.as_ref().unwrap());
        f.update(&map, &[source_at(40, 40, 61.0)], 0.0);
        let lit = &f.sources()[0];
        assert!(Rc::ptr_eq(&first, lit.pattern.as_ref().unwrap()));
        assert_eq!(row(lit, 4 * 41, 4 * 40, 3), direct(lit, 4 * 41, 4 * 40, 3));
    }

    #[test]
    fn flicker_is_bounded_and_deterministic() {
        for k in 0..200 {
            let t = k as f32 * 0.05;
            let f = flicker(t, 1234);
            assert!((f - 1.0).abs() <= FLICKER_AMOUNT + 1e-6);
            assert_eq!(f, flicker(t, 1234));
        }
        assert_ne!(flicker(1.0, 1), flicker(1.0, 2));
    }
}
