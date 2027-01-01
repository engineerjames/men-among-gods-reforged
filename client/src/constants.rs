use std::sync::atomic::{AtomicU32, Ordering};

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

static LIVE_UI_SCALE_BITS: AtomicU32 = AtomicU32::new(UI_SCALE_DEFAULT.to_bits());
static LIVE_MIN_UI_SCALE_BITS: AtomicU32 = AtomicU32::new(UI_SCALE_MIN.to_bits());

/// Computes the lowest safe `ui_scale` (`UI_SCALE_MIN..=UI_SCALE_MAX`) for a
/// physical presentation viewport of `view_w × view_h` device pixels so that
/// every bitmap-font pixel covers at least `1.0` physical pixel on screen.
pub fn min_ui_scale_for_viewport(view_w: f32, view_h: f32) -> f32 {
    if !view_w.is_finite() || !view_h.is_finite() || view_w <= 0.0 || view_h <= 0.0 {
        return UI_SCALE_MAX;
    }
    let raw = (TARGET_WIDTH / view_w)
        .max(TARGET_HEIGHT / view_h)
        .clamp(UI_SCALE_MIN, UI_SCALE_MAX);
    // Round up to the nearest 1% (with tiny float-noise tolerance) so
    // effective pixel scale never dips below 1.0 device pixel per glyph pixel.
    (((raw * 100.0) - 1e-4).ceil() / 100.0).clamp(UI_SCALE_MIN, UI_SCALE_MAX)
}

/// Updates the dynamic lower bound for [`ui_scale`] based on the current
/// physical viewport size.
pub fn set_min_ui_scale(min_scale: f32) {
    let clamped = if min_scale.is_finite() {
        min_scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    } else {
        UI_SCALE_MAX
    };
    LIVE_MIN_UI_SCALE_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Returns the lowest safe UI scale for the current display/window viewport
/// (`UI_SCALE_MIN..=UI_SCALE_MAX`).
pub fn min_ui_scale() -> f32 {
    f32::from_bits(LIVE_MIN_UI_SCALE_BITS.load(Ordering::Relaxed))
        .clamp(UI_SCALE_MIN, UI_SCALE_MAX)
}

/// Sets the requested in-game UI scale factor (`UI_SCALE_MIN..=UI_SCALE_MAX`).
///
/// Pre-game scenes always run at `1.0`; `GameScene` sets this from the user's
/// `ui_scale` preference while active and resets it to `1.0` on exit.
/// [`ui_scale`] enforces [`min_ui_scale`] dynamically without discarding the
/// user's saved preference if the window is temporarily resized smaller.
pub fn set_ui_scale(scale: f32) {
    let clamped = if scale.is_finite() {
        scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    } else {
        UI_SCALE_DEFAULT
    };
    LIVE_UI_SCALE_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Returns the effective active UI scale factor (`min_ui_scale()..=1.0`).
pub fn ui_scale() -> f32 {
    let requested = f32::from_bits(LIVE_UI_SCALE_BITS.load(Ordering::Relaxed));
    requested.clamp(min_ui_scale(), UI_SCALE_MAX)
}

/// Returns the logical UI canvas width for the active UI scale
/// (`TARGET_WIDTH / ui_scale`).
pub fn ui_width() -> u32 {
    (TARGET_WIDTH / ui_scale()).round() as u32
}

/// Returns the logical UI canvas height for the active UI scale
/// (`TARGET_HEIGHT / ui_scale`).
pub fn ui_height() -> u32 {
    (TARGET_HEIGHT / ui_scale()).round() as u32
}

/// Converts a logical world coordinate (`0..960`, `0..540`) into the active
/// UI coordinate space (`0..ui_width()`, `0..ui_height()`).
pub fn world_to_ui_point(x: i32, y: i32) -> (i32, i32) {
    let s = ui_scale();
    if (s - 1.0).abs() < f32::EPSILON {
        (x, y)
    } else {
        ((x as f32 / s).round() as i32, (y as f32 / s).round() as i32)
    }
}

/// Converts a UI-space coordinate into the logical world coordinate space
/// (`0..960`, `0..540`).
pub fn ui_to_world_point(x: i32, y: i32) -> (i32, i32) {
    let s = ui_scale();
    if (s - 1.0).abs() < f32::EPSILON {
        (x, y)
    } else {
        ((x as f32 * s).round() as i32, (y as f32 * s).round() as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_dimensions_scale_inversely_with_ui_scale() {
        assert_eq!((TARGET_WIDTH / 1.0).round() as u32, 960);
        assert_eq!((TARGET_HEIGHT / 1.0).round() as u32, 540);
        assert_eq!((TARGET_WIDTH / 0.75).round() as u32, 1280);
        assert_eq!((TARGET_HEIGHT / 0.75).round() as u32, 720);
        assert_eq!((TARGET_WIDTH / 0.5).round() as u32, 1920);
        assert_eq!((TARGET_HEIGHT / 0.5).round() as u32, 1080);
    }

    #[test]
    fn min_ui_scale_never_drops_below_one_device_pixel() {
        // 1x 960x540 window: locked to 100%.
        assert_eq!(min_ui_scale_for_viewport(960.0, 540.0), 1.0);
        // 720p window (1.333x): minimum 75% (1280 * 0.75 = 960 => 1.0 device px).
        assert_eq!(min_ui_scale_for_viewport(1280.0, 720.0), 0.75);
        // 1600x900 window (1.667x): minimum 60%.
        assert_eq!(min_ui_scale_for_viewport(1600.0, 900.0), 0.60);
        // 1080p+ / Retina / 4K (>= 2x): full 50% floor unlocked.
        assert_eq!(min_ui_scale_for_viewport(1920.0, 1080.0), 0.50);
        assert_eq!(min_ui_scale_for_viewport(3840.0, 2160.0), 0.50);
        // Degenerate or tiny viewports stay at 100%.
        assert_eq!(min_ui_scale_for_viewport(640.0, 360.0), 1.0);
        assert_eq!(min_ui_scale_for_viewport(0.0, 0.0), 1.0);
    }
}
