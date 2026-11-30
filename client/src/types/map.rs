/// Number of fixed-point units per logical screen pixel used by the sub-tile
/// movement offsets (`obj_xoff_sub` / `obj_yoff_sub`).
///
/// Movement interpolation is computed in this finer unit and only rounded once,
/// to whole *device* pixels, when the final screen position of a sprite is
/// derived. Rounding each character's offset independently would make two
/// characters that are a constant sub-pixel distance apart alternate between
/// two pixel positions every frame.
///
/// `840 = lcm(1..=8)`, so one device pixel is a whole number of units at every
/// supported render scale.
pub const SUBPIXEL_UNIT: i32 = 840;

use mag_core::constants::DangerGlyph;

/// A single tile in the visible map grid, matching the original C `cmap`
/// struct (64 bytes).
///
/// Stores world coordinates, sprite IDs for background / item / character
/// layers, animation state, lighting, and rendering offsets.
// cmap from original C headers
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CMapTile {
    pub x: u16,
    pub y: u16,
    pub ba_sprite: i16,
    pub light: u8,
    /// Daylight-only light reaching the tile (`SV_SETAMBIENT8`).
    pub ambient: u8,
    pub flags: u32,
    pub flags2: u32,

    pub ch_sprite: u16,
    pub ch_status: u8,
    pub ch_stat_off: u8,
    pub ch_speed: u8,
    pub ch_aspeed: u8,
    pub ch_nr: u16,
    pub ch_id: u16,
    pub ch_proz: u8,
    pub it_sprite: u16,
    pub it_status: u8,
    pub back: i32,
    pub obj1: i32,
    pub obj2: i32,

    /// Horizontal sub-tile movement offset in [`SUBPIXEL_UNIT`] units.
    pub obj_xoff_sub: i32,
    /// Vertical sub-tile movement offset in [`SUBPIXEL_UNIT`] units.
    pub obj_yoff_sub: i32,
    pub ovl_xoff: i32,
    pub ovl_yoff: i32,

    pub idle_ani: i32,
    /// Whether the next movement render must capture cadence time from before
    /// the current movement action began.
    pub movement_start_pending: bool,
    /// Number of cadence ticks inferred before the current movement began.
    pub movement_start_lead_ticks: u8,
}

impl CMapTile {
    /// Returns the danger glyph encoded in this tile's map flags.
    ///
    /// # Returns
    ///
    /// The decoded danger classification, or [`DangerGlyph::None`] when the
    /// tile carries no recognized danger value.
    pub fn danger_glyph(&self) -> DangerGlyph {
        DangerGlyph::from_flags2(self.flags2)
    }
}
