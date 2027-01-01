// Logical world render resolution (16:9).
pub const TARGET_WIDTH: f32 = 960.0;
pub const TARGET_HEIGHT: f32 = 540.0;

pub const TARGET_WIDTH_INT: u32 = TARGET_WIDTH as u32;
pub const TARGET_HEIGHT_INT: u32 = TARGET_HEIGHT as u32;

/// Minimum supported in-game HUD scale (`0.5` = 2× higher UI logical
/// resolution, `1920 × 1080`).
pub const UI_SCALE_MIN: f32 = 0.5;
/// Maximum supported in-game HUD scale (`1.0` = native `960 × 540` UI).
pub const UI_SCALE_MAX: f32 = 1.0;
/// Default in-game HUD scale (`1.0` = native `960 × 540` UI).
pub const UI_SCALE_DEFAULT: f32 = 1.0;
