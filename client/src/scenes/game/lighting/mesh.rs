//! Smooth-lighting output: the multiplicative floor lightmap texture and
//! per-vertex lit sprite quads.

use sdl2::{
    pixels::Color,
    rect::{FPoint, FRect},
    render::Vertex,
};

use super::field::{LightField, Rgb};
use crate::constants::viewport_layout;
use crate::scenes::game::{FLOOR_TILE_HEIGHT, FLOOR_TILE_WIDTH, GameScene};
use crate::types::map::SUBPIXEL_UNIT;

/// Horizontal spacing (logical pixels) of the floor lightmap texels.
///
/// The grid is anchored to the ground, not the screen, and its spacing is the
/// on-screen size of half a tile (`8 × 4`): every texel centre sits on a fixed
/// ground point (a tile centre, edge midpoint or corner, or the middle of a
/// half-tile cell), so a light or shadow that stays put on the map is sampled
/// identically while the camera scrolls instead of rippling.
const LIGHTMAP_STEP_X: f32 = (FLOOR_TILE_WIDTH / 4) as f32;

/// Vertical spacing (logical pixels) of the floor lightmap texels
/// (see [`LIGHTMAP_STEP_X`]).
const LIGHTMAP_STEP_Y: f32 = (FLOOR_TILE_HEIGHT / 4) as f32;

/// Triangle indices of a lit sprite quad split into two columns.
///
/// Vertex layout: `0` top-left, `1` top-centre, `2` top-right,
/// `3` bottom-left, `4` bottom-centre, `5` bottom-right.
pub(in crate::scenes::game) const SPRITE_INDICES: [u16; 12] = [0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4];

/// Converts a brightness multiplier to an opaque vertex colour.
///
/// # Arguments
///
/// * `rgb` - Brightness per channel in `0.0..=1.0`.
///
/// # Returns
///
/// * The equivalent 8-bit colour with full alpha.
pub(in crate::scenes::game) fn to_color(rgb: Rgb) -> Color {
    let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    Color::RGBA(q(rgb[0]), q(rgb[1]), q(rgb[2]), 255)
}

/// Builds a vertex at `(x, y)` with colour `color` and texture coords `(u, v)`.
fn vertex(x: f32, y: f32, color: Color, u: f32, v: f32) -> Vertex {
    Vertex {
        position: FPoint::new(x, y),
        color,
        tex_coord: FPoint::new(u, v),
    }
}

/// Where the floor lightmap texture goes on screen.
///
/// Texel `(i, j)` holds the light at the ground point
/// [`LightmapLayout::texel_quarter`]`(i, j)`, which lies under the screen
/// position `origin + (i · step_x, j · step_y)`; drawing the texture into
/// [`LightmapLayout::dst_rect`] with linear filtering puts every texel centre
/// exactly there and interpolates bilinearly in between.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(in crate::scenes::game) struct LightmapLayout {
    /// Texture width in texels.
    pub cols: usize,
    /// Texture height in texels.
    pub rows: usize,
    /// Screen X of texel `(0, 0)`'s centre (logical pixels).
    origin_x: f32,
    /// Screen Y of texel `(0, 0)`'s centre (logical pixels).
    origin_y: f32,
    /// Ground position of texel `(0, 0)` in quarter tiles (grid column, row).
    quarter_origin: (i32, i32),
}

impl LightmapLayout {
    /// Ground point sampled by texel `(i, j)`, in quarter tiles.
    ///
    /// One texel step right is `(+¼, +¼)` tile and one step down `(+¼, −¼)`,
    /// so every texel lands exactly on the quarter-tile lattice; integer
    /// coordinates keep that exact (see [`LitSource::add_row`]).
    ///
    /// [`LitSource::add_row`]: super::field::LitSource::add_row
    ///
    /// # Arguments
    ///
    /// * `i` - Texel column.
    /// * `j` - Texel row.
    ///
    /// # Returns
    ///
    /// * `(qu, qv)`: the grid point `(qu / 4, qv / 4)`.
    pub(in crate::scenes::game) fn texel_quarter(&self, i: usize, j: usize) -> (i32, i32) {
        let (i, j) = (i as i32, j as i32);
        (self.quarter_origin.0 + i + j, self.quarter_origin.1 + i - j)
    }

    /// Screen position (logical pixels) of texel `(i, j)`'s centre.
    ///
    /// # Arguments
    ///
    /// * `i` - Texel column.
    /// * `j` - Texel row.
    ///
    /// # Returns
    ///
    /// * `(x, y)` on screen.
    #[cfg(test)]
    pub(in crate::scenes::game) fn texel_center(&self, i: usize, j: usize) -> (f32, f32) {
        (
            self.origin_x + i as f32 * LIGHTMAP_STEP_X,
            self.origin_y + j as f32 * LIGHTMAP_STEP_Y,
        )
    }

    /// Destination rect for the whole texture: half a texel beyond the
    /// outermost texel centres on every side.
    ///
    /// # Returns
    ///
    /// * The rect in logical pixels.
    pub(in crate::scenes::game) fn dst_rect(&self) -> FRect {
        FRect::new(
            self.origin_x - LIGHTMAP_STEP_X / 2.0,
            self.origin_y - LIGHTMAP_STEP_Y / 2.0,
            self.cols as f32 * LIGHTMAP_STEP_X,
            self.rows as f32 * LIGHTMAP_STEP_Y,
        )
    }
}

/// Rebuilds the floor lightmap: a screen-aligned texel grid whose colours are
/// the light field evaluated at the ground point under each texel centre.
///
/// Drawn once over the unlit floor with `BlendMode::MOD` and linear
/// filtering, this multiplies every floor pixel by the light from the actual
/// sources around it, and by the field's soft visibility so the edge of sight
/// fades out to black instead of ending in tile diamonds. Uploading one small
/// texture and drawing a single quad is far cheaper for the renderer than an
/// equivalent ~17k-vertex mesh. Each source is splatted only into the texels
/// inside its radius, so the cost scales with lit area rather than
/// `texels × sources`; texels sit on the quarter-tile ground lattice, where
/// static sources are a lookup into their precomputed falloff pattern.
///
/// # Arguments
///
/// * `field` - Current light field.
/// * `cam_xoff` - Camera X offset in [`SUBPIXEL_UNIT`] units.
/// * `cam_yoff` - Camera Y offset in [`SUBPIXEL_UNIT`] units.
/// * `pixels` - Output texels, row-major `[r, g, b, a]` bytes (the memory
///   layout of `PixelFormatEnum::ABGR8888`); overwritten.
/// * `scratch` - Reusable per-texel source-light accumulator.
///
/// # Returns
///
/// * Where the texture must be drawn this frame.
pub(in crate::scenes::game) fn build_floor_lightmap(
    field: &LightField,
    cam_xoff: i32,
    cam_yoff: i32,
    pixels: &mut Vec<u8>,
    scratch: &mut Vec<f32>,
) -> LightmapLayout {
    let vp = viewport_layout();
    // Grid columns/rows: the playable world viewport plus up to two steps of anchoring slack.
    let cols = (vp.world_w as f32 / LIGHTMAP_STEP_X).ceil() as usize + 3;
    let rows = (vp.world_h as f32 / LIGHTMAP_STEP_Y).ceil() as usize + 2;

    // Ground-plane centre of grid tile (0, 0); screen points are mapped back
    // to fractional tile coordinates relative to it.
    let (cx0, cy0) = GameScene::tile_ground_diamond_origin(0, 0, cam_xoff, cam_yoff);
    let cy0 = cy0 + (FLOOR_TILE_HEIGHT / 2) as f32;
    // Anchor texel (0, 0) on a half-tile lattice point (`(kx + ky)` even
    // steps from the tile centre) at or just above-left of the playable world
    // corner, so every texel samples a fixed ground point and light that stays
    // put on the map does not ripple while the camera scrolls.
    let ky = ((cy0 - vp.world_y as f32) / LIGHTMAP_STEP_Y).ceil() as i32;
    let mut kx = ((cx0 - vp.world_x as f32) / LIGHTMAP_STEP_X).ceil() as i32;
    if (kx + ky) % 2 != 0 {
        kx += 1;
    }
    let layout = LightmapLayout {
        cols,
        rows,
        origin_x: cx0 - kx as f32 * LIGHTMAP_STEP_X,
        origin_y: cy0 - ky as f32 * LIGHTMAP_STEP_Y,
        // Texel (0, 0) is (-kx, -ky) steps of (¼ tile width, ¼ tile height)
        // from the centre of grid tile (0, 0); see `screen_to_tile_delta`.
        quarter_origin: (-(kx + ky), ky - kx),
    };
    let (ox, oy) = (layout.origin_x, layout.origin_y);
    let tile_at = |i: usize, j: usize| {
        let (qu, qv) = layout.texel_quarter(i, j);
        (qu as f32 * 0.25, qv as f32 * 0.25)
    };

    scratch.clear();
    scratch.resize(cols * rows, 0.0);
    // A ground circle of radius R tiles spans ±R·√2 tile half-widths on screen.
    let reach = (mag_core::lighting::LIGHT_RADIUS as f32 + 1.0) * std::f32::consts::SQRT_2;
    let (reach_x, reach_y) = (
        reach * (FLOOR_TILE_WIDTH / 2) as f32,
        reach * (FLOOR_TILE_HEIGHT / 2) as f32,
    );
    for src in field.sources() {
        let (su, sv) = src.position();
        let sx = cx0 + (su + sv) * (FLOOR_TILE_WIDTH / 2) as f32;
        let sy = cy0 + (su - sv) * (FLOOR_TILE_HEIGHT / 2) as f32;
        let span = |c: f32, r: f32, o: f32, step: f32, n: usize| {
            let lo = ((c - r - o) / step).floor().max(0.0) as usize;
            let hi = (((c + r - o) / step).ceil().max(0.0) as usize).min(n - 1);
            (lo, hi)
        };
        let (i0, i1) = span(sx, reach_x, ox, LIGHTMAP_STEP_X, cols);
        let (j0, j1) = span(sy, reach_y, oy, LIGHTMAP_STEP_Y, rows);
        if i0 > i1 || j0 > j1 {
            continue;
        }
        for j in j0..=j1 {
            let (qu, qv) = layout.texel_quarter(i0, j);
            src.add_row(qu, qv, &mut scratch[j * cols + i0..=j * cols + i1]);
        }
    }

    pixels.clear();
    pixels.reserve(cols * rows * 4);
    for j in 0..rows {
        for i in 0..cols {
            let (u, v) = tile_at(i, j);
            let vis = field.visibility(u, v);
            let c = to_color(field.shade(u, v, scratch[j * cols + i]).map(|c| c * vis));
            pixels.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }
    layout
}

/// Footprint light samples for a sprite standing on a tile.
///
/// Vertical surfaces are lit by where they stand, so the whole sprite column
/// takes the light found along its ground footprint rather than the light of
/// the tiles drawn behind it on screen.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(in crate::scenes::game) struct SpriteShade {
    /// Light at the sprite's left ground point.
    pub left: Rgb,
    /// Light at the sprite's ground anchor (tile centre plus offset).
    pub center: Rgb,
    /// Light at the sprite's right ground point.
    pub right: Rgb,
}

impl SpriteShade {
    /// Samples the field along a sprite's ground footprint.
    ///
    /// # Arguments
    ///
    /// * `field` - Current light field.
    /// * `tile_x` - Grid column the sprite is anchored to.
    /// * `tile_y` - Grid row the sprite is anchored to.
    /// * `xoff_sub` - Sprite (not camera) X offset in [`SUBPIXEL_UNIT`] units.
    /// * `yoff_sub` - Sprite (not camera) Y offset in [`SUBPIXEL_UNIT`] units.
    /// * `width` - Sprite width in logical pixels.
    ///
    /// # Returns
    ///
    /// * The left/centre/right samples.
    pub(in crate::scenes::game) fn sample(
        field: &LightField,
        tile_x: usize,
        tile_y: usize,
        xoff_sub: i32,
        yoff_sub: i32,
        width: f32,
    ) -> Self {
        let (du, dv) = screen_to_tile_delta(
            xoff_sub as f32 / SUBPIXEL_UNIT as f32,
            yoff_sub as f32 / SUBPIXEL_UNIT as f32,
        );
        let (u, v) = (tile_x as f32 + du, tile_y as f32 + dv);
        let (hu, hv) = screen_to_tile_delta(width / 2.0, 0.0);
        Self {
            left: field.sample(u - hu, v - hv),
            center: field.sample(u, v),
            right: field.sample(u + hu, v + hv),
        }
    }

    /// Average brightness of the three samples (used for non-geometry fallbacks).
    ///
    /// # Returns
    ///
    /// * Mean RGB multiplier.
    pub(in crate::scenes::game) fn mean(&self) -> Rgb {
        [0, 1, 2].map(|c| (self.left[c] + self.center[c] + self.right[c]) / 3.0)
    }

    /// Builds the six vertices of a lit sprite quad covering `dst`.
    ///
    /// # Arguments
    ///
    /// * `x`, `y`, `w`, `h` - Destination rect in logical pixels.
    ///
    /// # Returns
    ///
    /// * Vertices in the [`SPRITE_INDICES`] layout.
    pub(in crate::scenes::game) fn vertices(&self, x: f32, y: f32, w: f32, h: f32) -> [Vertex; 6] {
        let (l, c, r) = (
            to_color(self.left),
            to_color(self.center),
            to_color(self.right),
        );
        let mx = x + w / 2.0;
        [
            vertex(x, y, l, 0.0, 0.0),
            vertex(mx, y, c, 0.5, 0.0),
            vertex(x + w, y, r, 1.0, 0.0),
            vertex(x, y + h, l, 0.0, 1.0),
            vertex(mx, y + h, c, 0.5, 1.0),
            vertex(x + w, y + h, r, 1.0, 1.0),
        ]
    }
}

/// Converts a screen-space displacement (logical pixels) into a displacement
/// in fractional tile coordinates (inverse of the diamond projection).
///
/// # Arguments
///
/// * `dx` - Horizontal screen displacement.
/// * `dy` - Vertical screen displacement.
///
/// # Returns
///
/// * `(du, dv)` grid displacement.
pub(in crate::scenes::game) fn screen_to_tile_delta(dx: f32, dy: f32) -> (f32, f32) {
    let w = FLOOR_TILE_WIDTH as f32;
    let h = FLOOR_TILE_HEIGHT as f32;
    (dx / w + dy / h, dx / w - dy / h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_map::GameMap;

    #[test]
    fn screen_to_tile_delta_inverts_projection() {
        // One tile step in x moves the diamond (+16, +8); in y (+16, -8).
        assert_eq!(screen_to_tile_delta(16.0, 8.0), (1.0, 0.0));
        assert_eq!(screen_to_tile_delta(16.0, -8.0), (0.0, 1.0));
        // A 32 px wide sprite's half-width reaches the tile's left/right corners.
        assert_eq!(screen_to_tile_delta(-16.0, 0.0), (-0.5, -0.5));
    }

    #[test]
    fn to_color_rounds_and_clamps() {
        assert_eq!(to_color([1.0, 0.0, 0.5]), Color::RGBA(255, 0, 128, 255));
        assert_eq!(to_color([2.0, -1.0, 0.0]), Color::RGBA(255, 0, 0, 255));
    }

    #[test]
    fn sprite_vertices_carry_footprint_colours_per_column() {
        let shade = SpriteShade {
            left: [0.0; 3],
            center: [0.5; 3],
            right: [1.0; 3],
        };
        let v = shade.vertices(10.0, 20.0, 32.0, 64.0);
        assert_eq!(v[0].color, v[3].color);
        assert_eq!(v[1].color, v[4].color);
        assert_eq!(v[2].color, v[5].color);
        assert_eq!(v[0].color, to_color([0.0; 3]));
        assert_eq!(v[2].color, to_color([1.0; 3]));
        assert_eq!((v[5].position.x, v[5].position.y), (42.0, 84.0));
        assert_eq!((v[5].tex_coord.x, v[5].tex_coord.y), (1.0, 1.0));
        assert!(SPRITE_INDICES.iter().all(|&i| i < 6));
    }

    /// Unpacks texel `(i, j)` from a lightmap buffer.
    fn texel(pixels: &[u8], layout: &LightmapLayout, i: usize, j: usize) -> Color {
        let k = (i + j * layout.cols) * 4;
        Color::RGBA(pixels[k], pixels[k + 1], pixels[k + 2], pixels[k + 3])
    }

    #[test]
    fn floor_lightmap_texels_hold_ground_light() {
        use super::super::field::SourceInput;
        // A source under tile (40, 40); the texel nearest its ground centre
        // must be brighter than a corner of the screen.
        let mut field = LightField::default();
        let src = SourceInput {
            tile_x: 40,
            tile_y: 40,
            u: 40.0,
            v: 40.0,
            strength: 60.0,
        };
        field.update(&GameMap::new(), &[src], 0.0);
        let (mut pixels, mut scratch) = (Vec::new(), Vec::new());
        let layout = build_floor_lightmap(&field, 0, 0, &mut pixels, &mut scratch);
        assert_eq!(pixels.len(), layout.cols * layout.rows * 4);

        let (cx, cy) = GameScene::tile_ground_diamond_origin(40, 40, 0, 0);
        let centre = (cx, cy + (FLOOR_TILE_HEIGHT / 2) as f32);
        let texels = (0..layout.rows).flat_map(|j| (0..layout.cols).map(move |i| (i, j)));
        let (ni, nj) = texels
            .clone()
            .min_by(|&(ai, aj), &(bi, bj)| {
                let (ax, ay) = layout.texel_center(ai, aj);
                let (bx, by) = layout.texel_center(bi, bj);
                let da = (ax - centre.0).hypot(ay - centre.1);
                let db = (bx - centre.0).hypot(by - centre.1);
                da.total_cmp(&db)
            })
            .unwrap();
        assert!(texel(&pixels, &layout, ni, nj).r > texel(&pixels, &layout, 0, 0).r);

        // Splatting matches evaluating every source at every texel.
        for (i, j) in texels.step_by(97) {
            let (qu, qv) = layout.texel_quarter(i, j);
            let (u, v) = (qu as f32 * 0.25, qv as f32 * 0.25);
            let vis = field.visibility(u, v);
            let expected = to_color(field.sample(u, v).map(|c| c * vis));
            assert_eq!(texel(&pixels, &layout, i, j), expected, "texel ({i}, {j})");
        }
    }

    #[test]
    fn floor_lightmap_texels_stay_on_fixed_ground_points() {
        let mut field = LightField::default();
        field.update(&GameMap::new(), &[], 0.0);
        let (mut pixels, mut scratch) = (Vec::new(), Vec::new());
        let on_grid = |x: f32, step: f32| ((x / step) - (x / step).round()).abs() < 1e-3;
        for (cam_x, cam_y) in [
            (0, 0),
            (3 * SUBPIXEL_UNIT + 7, -5 * SUBPIXEL_UNIT / 2),
            (-13 * SUBPIXEL_UNIT, 11),
        ] {
            let layout = build_floor_lightmap(&field, cam_x, cam_y, &mut pixels, &mut scratch);
            let (cx0, cy0) = GameScene::tile_ground_diamond_origin(0, 0, cam_x, cam_y);
            let cy0 = cy0 + (FLOOR_TILE_HEIGHT / 2) as f32;
            // Every texel centre is a quarter-tile ground point, exactly the
            // one its integer lattice coordinates name; the first is a
            // half-tile lattice point.
            for j in 0..layout.rows {
                for i in 0..layout.cols {
                    let (x, y) = layout.texel_center(i, j);
                    let (u, v) = screen_to_tile_delta(x - cx0, y - cy0);
                    assert!(on_grid(u, 0.25) && on_grid(v, 0.25), "({u}, {v})");
                    let (qu, qv) = layout.texel_quarter(i, j);
                    assert!((qu as f32 * 0.25 - u).abs() < 1e-3, "({i}, {j}) u {u}");
                    assert!((qv as f32 * 0.25 - v).abs() < 1e-3, "({i}, {j}) v {v}");
                }
            }
            let (x0, y0) = layout.texel_center(0, 0);
            let (u, v) = screen_to_tile_delta(x0 - cx0, y0 - cy0);
            assert!(on_grid(u, 0.5) && on_grid(v, 0.5), "({u}, {v})");
            // Texel centres (where filtering is exact) span the playable world viewport.
            let vp = viewport_layout();
            let (xn, yn) = layout.texel_center(layout.cols - 1, layout.rows - 1);
            assert!(x0 <= vp.world_x as f32 && y0 <= vp.world_y as f32);
            assert!(xn >= vp.world_right() as f32 && yn >= vp.world_bottom() as f32);
            // The draw rect puts each texel centre where it was sampled.
            let dst = layout.dst_rect();
            let (sx, sy) = (
                dst.width() / layout.cols as f32,
                dst.height() / layout.rows as f32,
            );
            assert!((dst.x() + 0.5 * sx - x0).abs() < 1e-3);
            assert!((dst.y() + (layout.rows as f32 - 0.5) * sy - yn).abs() < 1e-3);
        }
    }

    #[test]
    fn sprite_shade_samples_its_ground_footprint() {
        use super::super::field::SourceInput;
        let mut field = LightField::default();
        let src = SourceInput {
            tile_x: 31,
            tile_y: 31,
            u: 31.0,
            v: 31.0,
            strength: 60.0,
        };
        field.update(&GameMap::new(), &[src], 0.0);
        let shade = SpriteShade::sample(&field, 30, 30, 0, 0, 32.0);
        assert_eq!(shade.center, field.sample(30.0, 30.0));
        assert_eq!(shade.left, field.sample(29.5, 29.5));
        assert_eq!(shade.right, field.sample(30.5, 30.5));
        assert!(shade.right[0] > shade.left[0]);
    }
}
