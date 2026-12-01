//! Geometry for smooth lighting: the multiplicative floor lightmap and
//! per-vertex lit sprite quads.

use sdl2::{pixels::Color, rect::FPoint, render::Vertex};

use super::field::{LightField, Rgb};
use crate::constants::{TARGET_HEIGHT_INT, TARGET_WIDTH_INT};
use crate::scenes::game::{FLOOR_TILE_HEIGHT, FLOOR_TILE_WIDTH, GameScene};
use crate::types::map::SUBPIXEL_UNIT;

/// Horizontal spacing (logical pixels) of the floor lightmap grid.
///
/// The grid is anchored to the ground, not the screen, and its spacing is the
/// on-screen size of half a tile (`8 × 4`): every vertex sits on a fixed
/// ground point (a tile centre, edge midpoint or corner, or the middle of a
/// half-tile cell), so a light or shadow that stays put on the map is sampled
/// identically while the camera scrolls instead of rippling.
const LIGHTMAP_STEP_X: f32 = (FLOOR_TILE_WIDTH / 4) as f32;

/// Vertical spacing (logical pixels) of the floor lightmap grid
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

/// Rebuilds the floor lightmap: a screen-space grid whose vertex colours
/// are the light field evaluated at the ground point under each vertex.
///
/// Drawn once over the unlit floor with `BlendMode::Mod`, this multiplies
/// every floor pixel by the light from the actual sources around it, and by
/// the field's soft visibility so the edge of sight fades out to black
/// instead of ending in tile diamonds. Each source is splatted only into the
/// grid points inside its radius, so the cost scales with lit area rather
/// than `points × sources`.
///
/// # Arguments
///
/// * `field` - Current light field.
/// * `cam_xoff` - Camera X offset in [`SUBPIXEL_UNIT`] units.
/// * `cam_yoff` - Camera Y offset in [`SUBPIXEL_UNIT`] units.
/// * `verts` - Output vertices (overwritten).
/// * `indices` - Grid triangle indices (rebuilt only when the grid size changes).
/// * `scratch` - Reusable per-vertex source-light accumulator.
pub(in crate::scenes::game) fn build_floor_lightmap(
    field: &LightField,
    cam_xoff: i32,
    cam_yoff: i32,
    verts: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    scratch: &mut Vec<f32>,
) {
    // Grid columns/rows: the screen plus up to two steps of anchoring slack.
    let cols = (TARGET_WIDTH_INT as f32 / LIGHTMAP_STEP_X).ceil() as usize + 3;
    let rows = (TARGET_HEIGHT_INT as f32 / LIGHTMAP_STEP_Y).ceil() as usize + 2;

    // Ground-plane centre of grid tile (0, 0); screen points are mapped back
    // to fractional tile coordinates relative to it.
    let (cx0, cy0) = GameScene::tile_ground_diamond_origin(0, 0, cam_xoff, cam_yoff);
    let cy0 = cy0 + (FLOOR_TILE_HEIGHT / 2) as f32;
    // Anchor vertex (0, 0) on a half-tile lattice point (`(kx + ky)` even
    // steps from the tile centre) at or just above-left of the screen corner.
    let ky = (cy0 / LIGHTMAP_STEP_Y).ceil() as i32;
    let mut kx = (cx0 / LIGHTMAP_STEP_X).ceil() as i32;
    if (kx + ky) % 2 != 0 {
        kx += 1;
    }
    let ox = cx0 - kx as f32 * LIGHTMAP_STEP_X;
    let oy = cy0 - ky as f32 * LIGHTMAP_STEP_Y;
    let screen_at = |i: usize, j: usize| {
        (
            ox + i as f32 * LIGHTMAP_STEP_X,
            oy + j as f32 * LIGHTMAP_STEP_Y,
        )
    };
    let tile_at = |i: usize, j: usize| {
        let (x, y) = screen_at(i, j);
        screen_to_tile_delta(x - cx0, y - cy0)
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
            let row = &mut scratch[j * cols..(j + 1) * cols];
            for (i, acc) in row.iter_mut().enumerate().take(i1 + 1).skip(i0) {
                let (u, v) = tile_at(i, j);
                *acc += src.light_at(u, v);
            }
        }
    }

    verts.clear();
    for j in 0..rows {
        for i in 0..cols {
            let (u, v) = tile_at(i, j);
            let vis = field.visibility(u, v);
            let shade = field.shade(u, v, scratch[j * cols + i]).map(|c| c * vis);
            let color = to_color(shade);
            let (x, y) = screen_at(i, j);
            verts.push(vertex(x, y, color, 0.0, 0.0));
        }
    }

    let expected = (cols - 1) * (rows - 1) * 6;
    if indices.len() != expected {
        indices.clear();
        let cols = cols as u32;
        for j in 0..rows as u32 - 1 {
            for i in 0..cols - 1 {
                let a = j * cols + i;
                let (b, c, d) = (a + 1, a + cols, a + cols + 1);
                // Split each cell along the diagonal joining its two lattice
                // points (vertex (0, 0) is one), so triangles stay fixed to
                // the ground as the grid follows the camera.
                if (i + j) % 2 == 0 {
                    indices.extend([a, b, d, a, d, c]);
                } else {
                    indices.extend([a, b, c, b, d, c]);
                }
            }
        }
    }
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

    #[test]
    fn floor_lightmap_grid_maps_vertices_to_ground_light() {
        use super::super::field::SourceInput;
        // A source under tile (40, 40); the vertex nearest its ground centre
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
        let (mut verts, mut indices, mut scratch) = (Vec::new(), Vec::new(), Vec::new());
        build_floor_lightmap(&field, 0, 0, &mut verts, &mut indices, &mut scratch);
        assert_eq!(indices.len() % 6, 0);
        assert!(indices.iter().all(|&i| (i as usize) < verts.len()));

        let (cx, cy) = GameScene::tile_ground_diamond_origin(40, 40, 0, 0);
        let centre = (cx, cy + (FLOOR_TILE_HEIGHT / 2) as f32);
        let nearest = verts
            .iter()
            .min_by(|a, b| {
                let da = (a.position.x - centre.0).hypot(a.position.y - centre.1);
                let db = (b.position.x - centre.0).hypot(b.position.y - centre.1);
                da.total_cmp(&db)
            })
            .unwrap();
        assert!(nearest.color.r > verts[0].color.r);

        // Splatting matches evaluating every source at every vertex.
        let (cx0, cy0) = GameScene::tile_ground_diamond_origin(0, 0, 0, 0);
        let cy0 = cy0 + (FLOOR_TILE_HEIGHT / 2) as f32;
        for vtx in verts.iter().step_by(97) {
            let (u, v) = screen_to_tile_delta(vtx.position.x - cx0, vtx.position.y - cy0);
            let vis = field.visibility(u, v);
            assert_eq!(vtx.color, to_color(field.sample(u, v).map(|c| c * vis)));
        }

        // Rebuilding keeps the cached index buffer.
        let before = indices.as_ptr();
        build_floor_lightmap(&field, 0, 0, &mut verts, &mut indices, &mut scratch);
        assert_eq!(before, indices.as_ptr());
    }

    #[test]
    fn floor_lightmap_vertices_stay_on_fixed_ground_points() {
        let mut field = LightField::default();
        field.update(&GameMap::new(), &[], 0.0);
        let (mut verts, mut indices, mut scratch) = (Vec::new(), Vec::new(), Vec::new());
        let on_grid = |x: f32, step: f32| ((x / step) - (x / step).round()).abs() < 1e-3;
        for (cam_x, cam_y) in [
            (0, 0),
            (3 * SUBPIXEL_UNIT + 7, -5 * SUBPIXEL_UNIT / 2),
            (-13 * SUBPIXEL_UNIT, 11),
        ] {
            build_floor_lightmap(&field, cam_x, cam_y, &mut verts, &mut indices, &mut scratch);
            let (cx0, cy0) = GameScene::tile_ground_diamond_origin(0, 0, cam_x, cam_y);
            let cy0 = cy0 + (FLOOR_TILE_HEIGHT / 2) as f32;
            // Every vertex is a quarter-tile ground point; the first is a
            // half-tile lattice point, so the triangulation is ground-fixed.
            for vtx in &verts {
                let (u, v) = screen_to_tile_delta(vtx.position.x - cx0, vtx.position.y - cy0);
                assert!(on_grid(u, 0.25) && on_grid(v, 0.25), "({u}, {v})");
            }
            let (u, v) = screen_to_tile_delta(verts[0].position.x - cx0, verts[0].position.y - cy0);
            assert!(on_grid(u, 0.5) && on_grid(v, 0.5), "({u}, {v})");
            // The grid still covers the whole screen.
            let last = verts.last().unwrap().position;
            assert!(verts[0].position.x <= 0.0 && verts[0].position.y <= 0.0);
            assert!(last.x >= TARGET_WIDTH_INT as f32 && last.y >= TARGET_HEIGHT_INT as f32);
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
