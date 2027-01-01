use mag_core::constants::{INVIS, TILEX, TILEY};

use crate::constants::{ViewportLayout, viewport_layout};
use crate::player_state::PlayerState;
use crate::types::map::SUBPIXEL_UNIT;

use super::{FLOOR_TILE_HEIGHT, FLOOR_TILE_WIDTH, GameScene, MAP_X_TWEAK, MAP_Y_TWEAK};

/// Returns the `(origin_x, origin_y)` tile projection offsets that place tile
/// `(TILEX/2, TILEY/2)` at the exact center of `layout`'s playable world rect.
pub(super) const fn map_origin(layout: ViewportLayout) -> (i32, i32) {
    let origin_x = layout.world_x as i32 + (layout.world_w as i32) / 2
        - ((TILEX / 2) as i32 * (FLOOR_TILE_WIDTH / 2)
            + (TILEY / 2) as i32 * (FLOOR_TILE_WIDTH / 2)
            + FLOOR_TILE_WIDTH)
        + MAP_X_TWEAK;
    let origin_y = layout.world_y as i32 + (layout.world_h as i32) / 2
        - (FLOOR_TILE_HEIGHT / 2)
        - ((TILEX / 2) as i32 * (FLOOR_TILE_WIDTH / 4)
            - (TILEY / 2) as i32 * (FLOOR_TILE_WIDTH / 4))
        + MAP_Y_TWEAK;
    (origin_x, origin_y)
}

impl GameScene {
    /// Returns `true` if the tile at `(x, y)` should be hidden in the "hide"
    /// display mode. Ported from the C `autohide()` function.
    pub(super) fn autohide(x: usize, y: usize) -> bool {
        !(x >= (TILEX / 2) || y <= (TILEX / 2))
    }

    /// Returns `true` if tile `(x, y)` is the cell directly in front of the
    /// player given facing direction `dir` (1=E, 2=W, 3=N, 4=S).
    pub(super) fn facing(x: usize, y: usize, dir: i32) -> bool {
        (dir == 1 && x == TILEX / 2 + 1 && y == TILEY / 2)
            || (dir == 2 && x == TILEX / 2 - 1 && y == TILEY / 2)
            || (dir == 4 && x == TILEX / 2 && y == TILEY / 2 + 1)
            || (dir == 3 && x == TILEX / 2 && y == TILEY / 2 - 1)
    }

    /// Computes the screen-space origin of the ground diamond for a given tile,
    /// accounting for the camera offset.
    ///
    /// # Arguments
    /// * `tile_x` - Tile column in the visible grid.
    /// * `tile_y` - Tile row in the visible grid.
    /// * `xoff_sub` - Combined horizontal camera/sprite offset in [`SUBPIXEL_UNIT`] units.
    /// * `yoff_sub` - Combined vertical camera/sprite offset in [`SUBPIXEL_UNIT`] units.
    ///
    /// # Returns
    /// `(cx, cy)` in logical screen coordinates, with the fractional part of the
    /// offsets preserved so the supersampled frame can place sprites on device
    /// pixels. Callers pass offsets already rounded by the interpolator, so the
    /// result lands exactly on a device pixel.
    pub(super) fn tile_ground_diamond_origin(
        tile_x: usize,
        tile_y: usize,
        xoff_sub: i32,
        yoff_sub: i32,
    ) -> (f32, f32) {
        let (origin_x, origin_y) = map_origin(viewport_layout());
        let xpos = (tile_x as i32) * FLOOR_TILE_WIDTH;
        let ypos = (tile_y as i32) * FLOOR_TILE_WIDTH;
        let cx = xpos / 2 + ypos / 2 + FLOOR_TILE_WIDTH + origin_x;
        let cy = xpos / 4 - ypos / 4 + origin_y;
        (
            cx as f32 + xoff_sub as f32 / SUBPIXEL_UNIT as f32,
            cy as f32 + yoff_sub as f32 / SUBPIXEL_UNIT as f32,
        )
    }

    /// Returns the camera offsets, in [`SUBPIXEL_UNIT`] units, for the frame
    /// being rendered.
    ///
    /// The camera follows the centre tile's `obj_xoff_sub` / `obj_yoff_sub`
    /// (smooth scrolling between tiles), interpolated between the previous and
    /// current server tick so the world scrolls at display rate.
    ///
    /// # Arguments
    ///
    /// * `ps` - Player state owning the live map.
    ///
    /// # Returns
    ///
    /// * `(x, y)` camera offsets in [`SUBPIXEL_UNIT`] units.
    pub(super) fn camera_offsets(&self, ps: &PlayerState) -> (i32, i32) {
        self.world_interpolator.camera_offset(ps.map())
    }

    /// Converts a screen pixel coordinate to the map tile `(x, y)` it lies on,
    /// using the isometric diamond geometry.
    ///
    /// # Arguments
    /// * `screen_x` - Logical screen X coordinate.
    /// * `screen_y` - Logical screen Y coordinate.
    /// * `cam_xoff_sub` - Camera X offset in [`SUBPIXEL_UNIT`] units.
    /// * `cam_yoff_sub` - Camera Y offset in [`SUBPIXEL_UNIT`] units.
    ///
    /// # Returns
    /// `Some((mx, my))` if a valid tile is found, `None` otherwise.
    pub(super) fn screen_to_map_tile(
        screen_x: i32,
        screen_y: i32,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
    ) -> Option<(usize, usize)> {
        let layout = viewport_layout();
        if !(layout.world_x as i32..layout.world_right() as i32).contains(&screen_x)
            || !(layout.world_y as i32..layout.world_bottom() as i32).contains(&screen_y)
        {
            return None;
        }

        let mut best: Option<(usize, usize, f32)> = None;

        for my in 0..TILEY {
            for mx in 0..TILEX {
                let (cx, cy_top) =
                    Self::tile_ground_diamond_origin(mx, my, cam_xoff_sub, cam_yoff_sub);
                let dx = (screen_x as f32 - cx).abs();
                let dy = (screen_y as f32 - (cy_top + (FLOOR_TILE_HEIGHT / 2) as f32)).abs();

                // Inside 32x16 isometric floor diamond:
                // |dx|/16 + |dy|/8 <= 1  =>  dx*8 + dy*16 <= 128
                let metric =
                    dx * (FLOOR_TILE_HEIGHT / 2) as f32 + dy * (FLOOR_TILE_WIDTH / 2) as f32;
                if metric <= ((FLOOR_TILE_WIDTH / 2) * (FLOOR_TILE_HEIGHT / 2)) as f32 {
                    match best {
                        Some((_, _, cur_metric)) if metric >= cur_metric => {}
                        _ => best = Some((mx, my, metric)),
                    }
                }
            }
        }

        best.map(|(mx, my, _)| (mx, my))
    }

    /// Returns `true` if the screen coordinate falls within the map interaction
    /// area (the isometric viewport, excluding UI panels).
    ///
    /// # Arguments
    /// * `screen_x` - Logical screen X coordinate.
    /// * `screen_y` - Logical screen Y coordinate.
    /// * `cam_xoff_sub` - Camera X offset in [`SUBPIXEL_UNIT`] units.
    /// * `cam_yoff_sub` - Camera Y offset in [`SUBPIXEL_UNIT`] units.
    ///
    /// # Returns
    /// * `true` when the coordinate maps to a visible tile.
    pub(super) fn cursor_in_map_interaction_area(
        screen_x: i32,
        screen_y: i32,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
    ) -> bool {
        Self::screen_to_map_tile(screen_x, screen_y, cam_xoff_sub, cam_yoff_sub).is_some()
    }

    /// Scans visible map tiles for a character whose name is not yet known,
    /// returning its `ch_nr` for an auto-look request.
    pub(super) fn find_unknown_look_target(
        ps: &PlayerState,
        show_names: bool,
        show_proz: bool,
    ) -> Option<u32> {
        if !show_names && !show_proz {
            return None;
        }

        let map = ps.map();
        for idx in 0..map.len() {
            let Some(tile) = map.tile_at_index(idx) else {
                continue;
            };

            if tile.ch_nr == 0 {
                continue;
            }

            if (tile.flags & INVIS) != 0 {
                continue;
            }

            // Mirror C lookup() behavior: unknown if we don't have a known name for this nr/id.
            if ps.lookup_name(tile.ch_nr, tile.ch_id).is_none() {
                return Some(u32::from(tile.ch_nr));
            }
        }

        None
    }

    /// Finds the nearest tile within a ±2-tile radius of `(mx, my)` that has
    /// the given flag bit set (e.g. `ISCHAR`, `ISITEM`).
    ///
    /// # Returns
    /// `Some((x, y))` of the nearest matching tile, or `None` if none found.
    pub(super) fn nearest_tile_with_flag(
        ps: &PlayerState,
        mx: usize,
        my: usize,
        flag: u32,
    ) -> Option<(usize, usize)> {
        let mut best: Option<(usize, usize, i32)> = None;
        for dy in -2..=2 {
            for dx in -2..=2 {
                let nx = mx as i32 + dx;
                let ny = my as i32 + dy;
                if nx < 0 || ny < 0 || nx >= TILEX as i32 || ny >= TILEY as i32 {
                    continue;
                }
                let ux = nx as usize;
                let uy = ny as usize;
                let Some(tile) = ps.map().tile_at_xy(ux, uy) else {
                    continue;
                };
                if (tile.flags & flag) == 0 {
                    continue;
                }
                let dist = dx * dx + dy * dy;
                match best {
                    Some((_, _, cur_dist)) if dist >= cur_dist => {}
                    _ => best = Some((ux, uy, dist)),
                }
            }
        }
        best.map(|(x, y, _)| (x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- autohide --

    #[test]
    fn autohide_hidden_tile() {
        let center_x = TILEX / 2;
        let center_y = TILEY / 2;
        assert!(GameScene::autohide(center_x - 1, center_y + 1));
        assert!(GameScene::autohide(0, TILEY - 1));
        assert!(GameScene::autohide(center_x - 5, center_y + 8));
    }

    #[test]
    fn autohide_visible_tile() {
        let center_x = TILEX / 2;
        let center_y = TILEY / 2;
        assert!(!GameScene::autohide(center_x, center_y + 1));
        assert!(!GameScene::autohide(TILEX - 1, TILEY - 1));
        assert!(!GameScene::autohide(center_x - 5, center_y));
        assert!(!GameScene::autohide(10, 0));
    }

    // -- facing --

    #[test]
    fn facing_east() {
        assert!(GameScene::facing(TILEX / 2 + 1, TILEY / 2, 1));
    }

    #[test]
    fn facing_west() {
        assert!(GameScene::facing(TILEX / 2 - 1, TILEY / 2, 2));
    }

    #[test]
    fn facing_north() {
        assert!(GameScene::facing(TILEX / 2, TILEY / 2 - 1, 3));
    }

    #[test]
    fn facing_south() {
        assert!(GameScene::facing(TILEX / 2, TILEY / 2 + 1, 4));
    }

    #[test]
    fn facing_wrong_tile() {
        assert!(!GameScene::facing(0, 0, 1));
        assert!(!GameScene::facing(TILEX / 2, TILEY / 2, 1)); // center, not east
    }

    // -- tile_ground_diamond_origin --

    #[test]
    fn diamond_origin_at_zero() {
        let (origin_x, origin_y) = map_origin(viewport_layout());
        let (cx, cy) = GameScene::tile_ground_diamond_origin(0, 0, 0, 0);
        assert_eq!(cx, (FLOOR_TILE_WIDTH + origin_x) as f32);
        assert_eq!(cy, origin_y as f32);
    }

    #[test]
    fn diamond_origin_with_camera_offset() {
        let (origin_x, origin_y) = map_origin(viewport_layout());
        let (cx, cy) =
            GameScene::tile_ground_diamond_origin(0, 0, 10 * SUBPIXEL_UNIT, -5 * SUBPIXEL_UNIT);
        assert_eq!(cx, (FLOOR_TILE_WIDTH + origin_x + 10) as f32);
        assert_eq!(cy, (origin_y - 5) as f32);
    }

    #[test]
    fn diamond_origin_keeps_device_pixel_fractions() {
        let base = GameScene::tile_ground_diamond_origin(0, 0, 0, 0);
        let (cx, cy) =
            GameScene::tile_ground_diamond_origin(0, 0, SUBPIXEL_UNIT / 2, -SUBPIXEL_UNIT / 4);
        assert_eq!((cx, cy), (base.0 + 0.5, base.1 - 0.25));
    }

    #[test]
    fn diamond_origin_matches_linear_tile_projection() {
        let (origin_x, origin_y) = map_origin(viewport_layout());
        let tile_x = TILEX / 2;
        let tile_y = TILEY / 2;
        let (cx, cy) = GameScene::tile_ground_diamond_origin(tile_x, tile_y, 0, 0);
        let xpos = (tile_x as i32) * FLOOR_TILE_WIDTH;
        let ypos = (tile_y as i32) * FLOOR_TILE_WIDTH;
        assert_eq!(
            cx,
            (xpos / 2 + ypos / 2 + FLOOR_TILE_WIDTH + origin_x) as f32
        );
        assert_eq!(cy, (xpos / 4 - ypos / 4 + origin_y) as f32);
    }

    #[test]
    fn center_tile_is_at_screen_center() {
        let layout = viewport_layout();
        let (cx, cy) = GameScene::tile_ground_diamond_origin(TILEX / 2, TILEY / 2, 0, 0);
        assert_eq!(
            cx,
            (layout.world_x + layout.world_w / 2) as f32,
            "center tile X should equal the horizontal center of the playable world viewport"
        );
        // cy is the diamond top; the visual center is cy + FLOOR_TILE_HEIGHT / 2.
        assert_eq!(
            cy + (FLOOR_TILE_HEIGHT / 2) as f32,
            (layout.world_y + layout.world_h / 2) as f32,
            "center tile visual midpoint Y should equal the vertical center of the playable world viewport"
        );
    }

    // -- cursor_in_map_interaction_area --

    #[test]
    fn cursor_at_origin_outside() {
        assert!(!GameScene::cursor_in_map_interaction_area(
            -10_000, -10_000, 0, 0
        ));
    }

    #[test]
    fn cursor_center_inside() {
        let (cx, cy) = GameScene::tile_ground_diamond_origin(TILEX / 2, TILEY / 2, 0, 0);
        assert!(GameScene::cursor_in_map_interaction_area(
            cx as i32,
            cy as i32 + 8,
            0,
            0
        ));
    }

    // -- screen_to_map_tile --

    #[test]
    fn screen_to_map_tile_known_origin() {
        let center_x = TILEX / 2;
        let center_y = TILEY / 2;
        let (cx, cy) = GameScene::tile_ground_diamond_origin(center_x, center_y, 0, 0);
        let result =
            GameScene::screen_to_map_tile(cx as i32, cy as i32 + FLOOR_TILE_HEIGHT / 2, 0, 0);
        assert_eq!(result, Some((center_x, center_y)));
    }

    #[test]
    fn screen_to_map_tile_far_offscreen() {
        // Way off screen: should return None
        assert_eq!(GameScene::screen_to_map_tile(-10000, -10000, 0, 0), None);
    }

    #[test]
    fn screen_to_map_tile_ignores_hud_bars() {
        let layout = viewport_layout();
        let center_x = (layout.world_x + layout.world_w / 2) as i32;
        // Bottom HUD bar.
        assert_eq!(
            GameScene::screen_to_map_tile(center_x, layout.world_bottom() as i32, 0, 0),
            None
        );
        assert_eq!(
            GameScene::screen_to_map_tile(center_x, layout.world_bottom() as i32 + 40, 0, 0),
            None
        );
    }
}
