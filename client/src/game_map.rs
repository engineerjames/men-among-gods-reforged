use mag_core::constants::{TILEX, TILEY};
use mag_core::lighting::{LightSource, LightSourceKind};

use crate::types::map::CMapTile;

/// Returns the protocol base status for a character animation.
///
/// # Arguments
/// * `status` - Character animation status to normalize.
///
/// # Returns
/// * The first status in the animation's frame range.
fn character_animation_base_status(status: u8) -> u8 {
    match status {
        16..=47 => 16 + (status - 16) / 8 * 8,
        48..=95 => 48 + (status - 48) / 12 * 12,
        96..=159 => 96 + (status - 96) / 4 * 4,
        160..=191 => 160 + (status - 160) / 8 * 8,
        _ => status,
    }
}

/// Returns the base status for a directional movement animation.
///
/// # Arguments
/// * `status` - Character animation status to classify.
///
/// # Returns
/// * The movement range's base status, or `None` for non-movement actions.
fn movement_base_status(status: u8) -> Option<u8> {
    match status {
        16..=95 => Some(character_animation_base_status(status)),
        _ => None,
    }
}

/// Fixed-size tile grid representing the player's visible map window.
///
/// The map is `TILEX × TILEY` tiles. Each tile stores background / item /
/// character sprite IDs, flags, lighting, and world coordinates. The server
/// streams incremental updates via `SV_SETMAP` commands; the client applies
/// them through [`apply_set_map`](Self::apply_set_map) and scrolls the grid
/// when the player moves.
#[derive(Debug)]
pub struct GameMap {
    tiles: Vec<CMapTile>,
    last_setmap_index: Option<u16>,
    light_sources: Vec<ViewLightSource>,
}

/// A light source in view-grid coordinates, kept in step with map scrolling
/// (so it may sit just outside the grid after a scroll).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewLightSource {
    /// View-grid column.
    pub x: i32,
    /// View-grid row.
    pub y: i32,
    /// Emitter kind.
    pub kind: LightSourceKind,
    /// Perception-scaled strength (negative values darken).
    pub strength: i16,
}

impl Default for GameMap {
    fn default() -> Self {
        Self::new()
    }
}

impl GameMap {
    /// Creates a new map with all tiles zero-initialized and local
    /// coordinates set to their grid position.
    ///
    /// # Returns
    /// * A `GameMap` of `TILEX × TILEY` default tiles.
    pub fn new() -> Self {
        let count = TILEX * TILEY;
        let mut tiles = vec![CMapTile::default(); count];

        for y in 0..TILEY {
            for x in 0..TILEX {
                let idx = x + y * TILEX;
                tiles[idx].x = x as u16;
                tiles[idx].y = y as u16;
            }
        }

        Self {
            tiles,
            last_setmap_index: None,
            light_sources: Vec::new(),
        }
    }

    /// Light sources currently in view.
    ///
    /// # Returns
    ///
    /// * The latest `SV_SETLIGHTSOURCES` list, shifted by any later scrolls.
    pub fn light_sources(&self) -> &[ViewLightSource] {
        &self.light_sources
    }

    /// Replaces the light-source list from an `SV_SETLIGHTSOURCES` packet.
    ///
    /// # Arguments
    ///
    /// * `sources` - Sources in view-grid coordinates.
    pub fn set_light_sources(&mut self, sources: &[LightSource]) {
        self.light_sources = sources
            .iter()
            .map(|s| ViewLightSource {
                x: i32::from(s.x),
                y: i32::from(s.y),
                kind: s.kind,
                strength: s.strength,
            })
            .collect();
    }

    /// Moves light sources with the tile grid after a scroll.
    ///
    /// # Arguments
    ///
    /// * `dx` - Grid column delta applied to every source.
    /// * `dy` - Grid row delta applied to every source.
    fn shift_light_sources(&mut self, dx: i32, dy: i32) {
        for s in &mut self.light_sources {
            s.x += dx;
            s.y += dy;
        }
    }

    /// Returns the total number of tiles in the grid (`TILEX * TILEY`).
    ///
    /// # Returns
    ///
    /// * Value returned by `len`.
    #[inline]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Returns `true` if the tile grid is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Resets the delta-index tracker used by [`apply_set_map`](Self::apply_set_map)
    /// so the next update must carry an absolute tile index.
    #[inline]
    pub fn reset_last_setmap_index(&mut self) {
        self.last_setmap_index = None;
    }

    /// Converts (x, y) grid coordinates to a flat index.
    ///
    /// # Arguments
    /// * `x` - Column (must be < `TILEX`).
    /// * `y` - Row (must be < `TILEY`).
    ///
    /// # Returns
    /// * `Some(index)` if in bounds, `None` otherwise.
    #[inline]
    pub fn tile_index(x: usize, y: usize) -> Option<usize> {
        if x < TILEX && y < TILEY {
            Some(x + y * TILEX)
        } else {
            None
        }
    }

    /// Returns a shared reference to the tile at the given flat index.
    ///
    /// # Arguments
    /// * `index` - Flat index into the tile array.
    ///
    /// # Returns
    /// * `Some(&CMapTile)` if in bounds, `None` otherwise.
    #[inline]
    pub fn tile_at_index(&self, index: usize) -> Option<&CMapTile> {
        self.tiles.get(index)
    }

    /// Returns a mutable reference to the tile at the given flat index.
    ///
    /// # Arguments
    /// * `index` - Flat index into the tile array.
    ///
    /// # Returns
    /// * `Some(&mut CMapTile)` if in bounds, `None` otherwise.
    #[inline]
    pub fn tile_at_index_mut(&mut self, index: usize) -> Option<&mut CMapTile> {
        self.tiles.get_mut(index)
    }

    /// Returns a shared reference to the tile at grid coordinates `(x, y)`.
    ///
    /// # Arguments
    /// * `x` - Column.
    /// * `y` - Row.
    ///
    /// # Returns
    /// * `Some(&CMapTile)` if in bounds, `None` otherwise.
    pub fn tile_at_xy(&self, x: usize, y: usize) -> Option<&CMapTile> {
        Self::tile_index(x, y).and_then(|idx| self.tiles.get(idx))
    }

    /// Applies an incremental `SV_SETMAP` update to a single tile.
    ///
    /// The target tile is identified either absolutely (when `off == 0`,
    /// using `absolute_tile_index`) or as a delta from the last update.
    /// Only fields wrapped in `Some(…)` are overwritten; `None` fields are
    /// left unchanged.
    ///
    /// # Arguments
    /// * `off` - Delta offset from the previous `SV_SETMAP` target (0 = absolute).
    /// * `absolute_tile_index` - Flat tile index used when `off` is 0.
    /// * `ba_sprite` .. `ch_proz` - Optional field updates for the target tile.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_set_map(
        &mut self,
        off: u8,
        absolute_tile_index: Option<u16>,
        ba_sprite: Option<u16>,
        flags1: Option<u32>,
        flags2: Option<u32>,
        it_sprite: Option<u16>,
        it_status: Option<u8>,
        ch_sprite: Option<u16>,
        ch_status: Option<u8>,
        ch_stat_off: Option<u8>,
        ch_nr: Option<u16>,
        ch_id: Option<u16>,
        ch_speed: Option<u8>,
        ch_aspeed: Option<u8>,
        ch_proz: Option<u8>,
    ) {
        let next_index = if off == 0 {
            absolute_tile_index
        } else {
            let base = self.last_setmap_index.map(i32::from).unwrap_or(-1);
            let next = base + i32::from(off);
            if next < 0 { None } else { Some(next as u16) }
        };

        let Some(tile_index) = next_index else {
            return;
        };

        let idx = tile_index as usize;
        if idx >= self.tiles.len() {
            return;
        }

        self.last_setmap_index = Some(tile_index);
        let Some(tile) = self.tiles.get_mut(idx) else {
            return;
        };

        if let Some(v) = ba_sprite {
            tile.ba_sprite = v as i16;
        }
        if let Some(v) = flags1 {
            tile.flags = v;
        }
        if let Some(v) = flags2 {
            tile.flags2 = v;
        }
        if let Some(v) = it_sprite {
            tile.it_sprite = v;
        }
        if let Some(v) = it_status {
            tile.it_status = v;
        }
        if let Some(v) = ch_sprite {
            tile.ch_sprite = v;
        }
        if let Some(v) = ch_status {
            let incoming_ch_nr = ch_nr.unwrap_or(tile.ch_nr);
            let incoming_ch_id = ch_id.unwrap_or(tile.ch_id);
            let same_character =
                tile.ch_nr != 0 && tile.ch_nr == incoming_ch_nr && tile.ch_id == incoming_ch_id;
            let starts_new_movement = movement_base_status(v).is_some()
                && movement_base_status(v) != movement_base_status(tile.ch_status);

            tile.movement_start_pending = same_character && starts_new_movement;
            tile.movement_start_lead_ticks = 0;
            tile.ch_status = v;
        }
        if let Some(v) = ch_stat_off {
            tile.ch_stat_off = v;
        }
        if let Some(v) = ch_nr {
            tile.ch_nr = v;
        }
        if let Some(v) = ch_id {
            tile.ch_id = v;
        }
        if let Some(v) = ch_speed {
            tile.ch_speed = v;
        }
        if let Some(v) = ch_aspeed {
            tile.ch_aspeed = v;
        }
        if let Some(v) = ch_proz {
            tile.ch_proz = v;
        }
    }

    /// Applies a `SV_SETLIGHT8` lighting update.
    ///
    /// Writes one 8-bit light value per tile, starting at `start_index`.
    /// Values past the end of the grid are ignored.
    ///
    /// # Arguments
    /// * `start_index` - Flat tile index of the first value.
    /// * `values` - Light values (`0..=LIGHT_MAX`, see `mag_core::lighting`).
    pub fn apply_set_light8(&mut self, start_index: u16, values: &[u8]) {
        let start = usize::from(start_index);
        if start >= self.tiles.len() {
            return;
        }
        for (tile, &light) in self.tiles[start..].iter_mut().zip(values) {
            tile.light = light;
        }
    }

    /// Applies a `SV_SETAMBIENT8` update (daylight-only light per tile).
    ///
    /// # Arguments
    /// * `start_index` - Flat tile index of the first value.
    /// * `values` - Ambient light values (`0..=LIGHT_MAX`).
    pub fn apply_set_ambient8(&mut self, start_index: u16, values: &[u8]) {
        let start = usize::from(start_index);
        if start >= self.tiles.len() {
            return;
        }
        for (tile, &ambient) in self.tiles[start..].iter_mut().zip(values) {
            tile.ambient = ambient;
        }
    }

    /// Sets the world-coordinate origin of every tile in the grid.
    ///
    /// After this call, tile at grid position `(gx, gy)` will have
    /// `tile.x = gx + xp` and `tile.y = gy + yp`.
    ///
    /// # Arguments
    /// * `xp` - World X offset to add to each tile's grid column.
    /// * `yp` - World Y offset to add to each tile's grid row.
    pub fn set_origin(&mut self, xp: i16, yp: i16) {
        if TILEX == 0 || TILEY == 0 {
            return;
        }

        let mut n = 0usize;
        for y in 0..TILEY {
            for x in 0..TILEX {
                if let Some(tile) = self.tiles.get_mut(n) {
                    tile.x = (x as i32 + i32::from(xp)) as u16;
                    tile.y = (y as i32 + i32::from(yp)) as u16;
                }
                n += 1;
                if n >= self.tiles.len() {
                    return;
                }
            }
        }
    }

    /// Scrolls all tiles one position to the right (drops the leftmost column).
    pub fn scroll_right(&mut self) {
        self.shift_light_sources(-1, 0);
        let len = self.tiles.len();
        if len < 2 {
            return;
        }
        self.tiles.copy_within(1..len, 0);
    }

    /// Scrolls all tiles one position to the left (drops the rightmost column).
    pub fn scroll_left(&mut self) {
        self.shift_light_sources(1, 0);
        let len = self.tiles.len();
        if len < 2 {
            return;
        }
        self.tiles.copy_within(0..len - 1, 1);
    }

    /// Scrolls all tiles one row downward (drops the top row).
    pub fn scroll_down(&mut self) {
        self.shift_light_sources(0, -1);
        let len = self.tiles.len();
        if TILEX == 0 || len <= TILEX {
            return;
        }
        self.tiles.copy_within(TILEX..len, 0);
    }

    /// Scrolls all tiles one row upward (drops the bottom row).
    pub fn scroll_up(&mut self) {
        self.shift_light_sources(0, 1);
        let len = self.tiles.len();
        if TILEX == 0 || len <= TILEX {
            return;
        }
        self.tiles.copy_within(0..len - TILEX, TILEX);
    }

    /// Scrolls tiles diagonally: one position left and one row up.
    pub fn scroll_left_up(&mut self) {
        self.shift_light_sources(1, 1);
        let len = self.tiles.len();
        let shift = TILEX + 1;
        if shift == 0 || len <= shift {
            return;
        }
        self.tiles.copy_within(0..len - shift, shift);
    }

    /// Scrolls tiles diagonally: one position left and one row down.
    pub fn scroll_left_down(&mut self) {
        self.shift_light_sources(1, -1);
        let len = self.tiles.len();
        if TILEX == 0 {
            return;
        }
        let shift = TILEX.saturating_sub(1);
        if len <= shift {
            return;
        }
        self.tiles.copy_within(shift..len, 0);
    }

    /// Scrolls tiles diagonally: one position right and one row up.
    pub fn scroll_right_up(&mut self) {
        self.shift_light_sources(-1, 1);
        let len = self.tiles.len();
        if TILEX == 0 {
            return;
        }
        let shift = TILEX.saturating_sub(1);
        let count = len.saturating_sub(TILEX).saturating_add(1);
        if shift >= len || count == 0 || count > len {
            return;
        }
        self.tiles.copy_within(0..count, shift);
    }

    /// Scrolls tiles diagonally: one position right and one row down.
    pub fn scroll_right_down(&mut self) {
        self.shift_light_sources(-1, -1);
        let len = self.tiles.len();
        let shift = TILEX + 1;
        if shift == 0 || len <= shift {
            return;
        }
        self.tiles.copy_within(shift..len, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mag_core::constants::{DANGER_GLYPH_MASK, DangerGlyph, MF_INDOORS};

    #[test]
    fn new_map_len() {
        let map = GameMap::new();
        assert_eq!(map.len(), TILEX * TILEY);
    }

    #[test]
    fn tile_index_in_bounds() {
        assert_eq!(GameMap::tile_index(0, 0), Some(0));
        assert_eq!(
            GameMap::tile_index(TILEX - 1, TILEY - 1),
            Some(TILEX * TILEY - 1)
        );
        assert_eq!(GameMap::tile_index(1, 0), Some(1));
        assert_eq!(GameMap::tile_index(0, 1), Some(TILEX));
    }

    #[test]
    fn tile_index_out_of_bounds() {
        assert_eq!(GameMap::tile_index(TILEX, 0), None);
        assert_eq!(GameMap::tile_index(0, TILEY), None);
        assert_eq!(GameMap::tile_index(100, 100), None);
    }

    #[test]
    fn tile_at_xy_initial_coords() {
        let map = GameMap::new();
        let tile = map.tile_at_xy(5, 3).unwrap();
        assert_eq!(tile.x, 5);
        assert_eq!(tile.y, 3);
    }

    #[test]
    fn tile_at_xy_out_of_bounds() {
        let map = GameMap::new();
        assert!(map.tile_at_xy(TILEX, 0).is_none());
    }

    #[test]
    fn set_origin_shifts_world_coords() {
        let mut map = GameMap::new();
        map.set_origin(100, 200);
        let tile = map.tile_at_xy(0, 0).unwrap();
        assert_eq!(tile.x, 100);
        assert_eq!(tile.y, 200);
        let tile2 = map.tile_at_xy(5, 3).unwrap();
        assert_eq!(tile2.x, 105);
        assert_eq!(tile2.y, 203);
    }

    #[test]
    fn apply_set_map_absolute() {
        let mut map = GameMap::new();
        map.apply_set_map(
            0,
            Some(10),
            Some(42),   // ba_sprite
            Some(0xFF), // flags1
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let tile = map.tile_at_index(10).unwrap();
        assert_eq!(tile.ba_sprite, 42);
        assert_eq!(tile.flags, 0xFF);
    }

    #[test]
    fn apply_set_map_delta() {
        let mut map = GameMap::new();
        // First: absolute at index 10
        map.apply_set_map(
            0,
            Some(10),
            Some(1),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        // Second: delta +5 --> index 15
        map.apply_set_map(
            5,
            None,
            Some(99),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let tile = map.tile_at_index(15).unwrap();
        assert_eq!(tile.ba_sprite, 99);
    }

    #[test]
    fn apply_set_map_preserves_and_decodes_danger_flags() {
        let mut map = GameMap::new();
        let flags2 = MF_INDOORS | DangerGlyph::Skull.bits();
        map.apply_set_map(
            0,
            Some(10),
            None,
            None,
            Some(flags2),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );

        let tile = map.tile_at_index(10).unwrap();
        assert_eq!(tile.danger_glyph(), DangerGlyph::Skull);
        assert_ne!(tile.flags2 & MF_INDOORS, 0);
        assert_eq!(tile.flags2 & DANGER_GLYPH_MASK, DangerGlyph::Skull.bits());
    }

    #[test]
    fn same_character_movement_start_is_flagged_for_cadence_correction() {
        let mut map = GameMap::new();
        map.apply_set_map(
            0,
            Some(10),
            None,
            None,
            None,
            None,
            None,
            Some(1000),
            Some(0),
            None,
            Some(7),
            Some(9),
            Some(1),
            None,
            None,
        );
        map.apply_set_map(
            0,
            Some(10),
            None,
            None,
            None,
            None,
            None,
            None,
            Some(48),
            None,
            None,
            None,
            None,
            None,
            None,
        );

        let tile = map.tile_at_index(10).unwrap();
        assert!(tile.movement_start_pending);
        assert_eq!(tile.movement_start_lead_ticks, 0);
    }

    #[test]
    fn reset_last_setmap_index_prevents_delta_from_crossing_packet_boundary() {
        let mut map = GameMap::new();
        map.apply_set_map(
            0,
            Some(10),
            Some(1),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        map.reset_last_setmap_index();
        map.apply_set_map(
            5,
            None,
            Some(99),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        );

        assert_eq!(map.tile_at_index(4).unwrap().ba_sprite, 99);
        assert_eq!(map.tile_at_index(15).unwrap().ba_sprite, 0);
    }

    #[test]
    fn apply_set_ambient8_writes_run() {
        let mut map = GameMap::new();
        map.apply_set_ambient8(3, &[20, 21]);
        assert_eq!(map.tile_at_index(3).unwrap().ambient, 20);
        assert_eq!(map.tile_at_index(4).unwrap().ambient, 21);
        assert_eq!(map.tile_at_index(3).unwrap().light, 0);
    }

    #[test]
    fn light_sources_follow_tile_content_on_scroll() {
        let mut map = GameMap::new();
        map.set_light_sources(&[LightSource {
            x: 10,
            y: 20,
            kind: LightSourceKind::Item,
            strength: 50,
        }]);
        // A marker tile under the source must stay under it after every scroll.
        let idx = GameMap::tile_index(10, 20).unwrap();
        map.tile_at_index_mut(idx).unwrap().ba_sprite = 777;
        type Scroll = fn(&mut GameMap);
        let scrolls: [Scroll; 8] = [
            GameMap::scroll_right,
            GameMap::scroll_left,
            GameMap::scroll_down,
            GameMap::scroll_up,
            GameMap::scroll_left_up,
            GameMap::scroll_left_down,
            GameMap::scroll_right_up,
            GameMap::scroll_right_down,
        ];
        for scroll in scrolls {
            scroll(&mut map);
            let s = map.light_sources()[0];
            let tile = map.tile_at_xy(s.x as usize, s.y as usize).unwrap();
            assert_eq!(tile.ba_sprite, 777);
        }
    }

    #[test]
    fn apply_set_light8_writes_run() {
        let mut map = GameMap::new();
        map.apply_set_light8(10, &[65, 30, 0]);
        assert_eq!(map.tile_at_index(9).unwrap().light, 0);
        assert_eq!(map.tile_at_index(10).unwrap().light, 65);
        assert_eq!(map.tile_at_index(11).unwrap().light, 30);
        assert_eq!(map.tile_at_index(12).unwrap().light, 0);
    }

    #[test]
    fn apply_set_light8_clips_at_map_end() {
        let mut map = GameMap::new();
        let last = (TILEX * TILEY - 1) as u16;
        map.apply_set_light8(last, &[40, 41, 42]);
        assert_eq!(map.tile_at_index(last as usize).unwrap().light, 40);
        map.apply_set_light8(last + 1, &[1]);
    }

    #[test]
    fn default_equals_new() {
        let d = GameMap::default();
        let n = GameMap::new();
        assert_eq!(d.len(), n.len());
    }
}
