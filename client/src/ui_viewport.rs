//! In-game HUD ("UI") coordinate space and UI-scale selection.
//!
//! The world always renders at the logical `960 × 540` resolution. The game
//! scene draws its HUD into a separate, larger logical space of
//! `(960 / scale) × (540 / scale)` UI pixels so panels can use more of a
//! high-resolution display. This module owns:
//!
//! * [`DisplayMetrics`] – the physical presentation viewport and render
//!   density, published by the main loop in [`crate::state::AppState`].
//! * [`allowed_ui_scales`] / [`snap_ui_scale`] – which UI scales render
//!   crisply (every UI pixel covers a whole number of frame pixels).
//! * [`UiViewport`] – an explicit `(scale, width, height)` value owned by the
//!   game scene, with world ↔ UI coordinate conversion.
//! * A thread-local *active* viewport ([`activate`]) that widgets read via
//!   [`ui_width`] / [`ui_height`] for clamping and centering. The game scene
//!   activates its viewport with an RAII guard for the duration of each
//!   callback; everywhere else (pre-game scenes, unit tests) it is
//!   [`UiViewport::NATIVE`], so state never leaks between scenes or tests.

use std::cell::Cell;
use std::marker::PhantomData;

use crate::constants::{
    TARGET_HEIGHT, TARGET_HEIGHT_INT, TARGET_WIDTH, TARGET_WIDTH_INT, UI_SCALE_DEFAULT,
    UI_SCALE_MAX, UI_SCALE_MIN,
};

/// Tolerance used when comparing scale factors.
const SCALE_EPSILON: f32 = 1e-4;

/// Physical presentation metrics of the current frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayMetrics {
    /// Presentation viewport width in device pixels.
    pub view_w: f32,
    /// Presentation viewport height in device pixels.
    pub view_h: f32,
    /// Whole device (frame) pixels per logical world pixel used when drawing
    /// the frame: the supersample factor of the frame target, or the integer
    /// part of the SDL logical scale in the fallback path.
    pub px_per_world: u32,
}

impl DisplayMetrics {
    /// Metrics of an unscaled `960 × 540` window.
    pub const NATIVE: Self = Self {
        view_w: TARGET_WIDTH,
        view_h: TARGET_HEIGHT,
        px_per_world: 1,
    };

    /// Builds metrics from a presentation viewport and render density.
    ///
    /// # Arguments
    ///
    /// * `view_w` - Viewport width in device pixels.
    /// * `view_h` - Viewport height in device pixels.
    /// * `px_per_world` - Device pixels per world pixel (clamped to `>= 1`).
    ///
    /// # Returns
    ///
    /// * The metrics value.
    pub fn new(view_w: f32, view_h: f32, px_per_world: u32) -> Self {
        Self {
            view_w,
            view_h,
            px_per_world: px_per_world.max(1),
        }
    }

    /// Derives metrics for a presentation viewport the way the main loop
    /// renders it.
    ///
    /// # Arguments
    ///
    /// * `view_w` - Viewport width in device pixels.
    /// * `view_h` - Viewport height in device pixels.
    /// * `max_render_scale` - Maximum frame-target supersample factor, or `0`
    ///   when the renderer falls back to SDL logical-size scaling.
    ///
    /// # Returns
    ///
    /// * Metrics whose `px_per_world` is the frame-target scale, or the whole
    ///   part of the viewport/world ratio in the fallback path.
    pub fn for_viewport(view_w: f32, view_h: f32, max_render_scale: u32) -> Self {
        let px_per_world = if max_render_scale > 0 {
            crate::frame_target::render_scale(view_w, TARGET_WIDTH, max_render_scale)
        } else if view_w.is_finite() && view_w > 0.0 {
            (view_w / TARGET_WIDTH + 1e-3)
                .floor()
                .clamp(1.0, crate::frame_target::MAX_RENDER_SCALE as f32) as u32
        } else {
            1
        };
        Self::new(view_w, view_h, px_per_world)
    }

    /// Returns the crisp UI scales available on this display.
    ///
    /// # Returns
    ///
    /// * Ascending list of scales; always ends with `1.0`.
    pub fn allowed_ui_scales(&self) -> Vec<f32> {
        allowed_ui_scales(*self)
    }

    /// Resolves a requested UI scale to the effective scale on this display.
    ///
    /// # Arguments
    ///
    /// * `requested` - The user's saved UI-scale preference.
    ///
    /// # Returns
    ///
    /// * The nearest crisp scale (see [`snap_ui_scale`]).
    pub fn effective_ui_scale(&self, requested: f32) -> f32 {
        snap_ui_scale(requested, &self.allowed_ui_scales())
    }
}

impl Default for DisplayMetrics {
    fn default() -> Self {
        Self::NATIVE
    }
}

/// Computes the lowest safe UI scale for a `view_w × view_h` viewport so that
/// every bitmap-font pixel covers at least one device pixel.
///
/// # Arguments
///
/// * `view_w` - Viewport width in device pixels.
/// * `view_h` - Viewport height in device pixels.
///
/// # Returns
///
/// * A scale in `UI_SCALE_MIN..=UI_SCALE_MAX`, rounded up to the nearest 1%.
pub fn min_ui_scale_for_viewport(view_w: f32, view_h: f32) -> f32 {
    if !view_w.is_finite() || !view_h.is_finite() || view_w <= 0.0 || view_h <= 0.0 {
        return UI_SCALE_MAX;
    }
    let raw = (TARGET_WIDTH / view_w)
        .max(TARGET_HEIGHT / view_h)
        .clamp(UI_SCALE_MIN, UI_SCALE_MAX);
    (((raw * 100.0) - 1e-4).ceil() / 100.0).clamp(UI_SCALE_MIN, UI_SCALE_MAX)
}

/// Lists the UI scales that render crisply on the given display.
///
/// A scale `s` is crisp when each UI pixel maps to a whole number of frame
/// pixels (`s * px_per_world` is an integer) and the UI canvas size
/// `960 / s × 540 / s` is a whole number of UI pixels. Scales are also
/// limited to [`min_ui_scale_for_viewport`] so text stays legible after the
/// frame is presented.
///
/// # Arguments
///
/// * `metrics` - Current display metrics.
///
/// # Returns
///
/// * Ascending list of allowed scales; always contains `1.0`.
pub fn allowed_ui_scales(metrics: DisplayMetrics) -> Vec<f32> {
    let k = metrics.px_per_world.max(1);
    let min = min_ui_scale_for_viewport(metrics.view_w, metrics.view_h);
    let mut out: Vec<f32> = (1..=k)
        .filter(|&n| {
            (TARGET_WIDTH_INT * k).is_multiple_of(n) && (TARGET_HEIGHT_INT * k).is_multiple_of(n)
        })
        .map(|n| n as f32 / k as f32)
        .filter(|&s| s >= UI_SCALE_MIN - SCALE_EPSILON && s >= min - SCALE_EPSILON)
        .collect();
    if out
        .last()
        .is_none_or(|&s| (s - UI_SCALE_MAX).abs() > SCALE_EPSILON)
    {
        out.push(UI_SCALE_MAX);
    }
    out
}

/// Snaps a requested UI scale to the nearest allowed scale.
///
/// Ties resolve to the larger scale (bigger UI). The user's saved preference
/// is kept unchanged so it is restored when a larger display is available.
///
/// # Arguments
///
/// * `requested` - Requested scale; non-finite values use the default.
/// * `allowed` - Allowed scales (see [`allowed_ui_scales`]).
///
/// # Returns
///
/// * The effective scale; `1.0` when `allowed` is empty.
pub fn snap_ui_scale(requested: f32, allowed: &[f32]) -> f32 {
    let requested = if requested.is_finite() {
        requested
    } else {
        UI_SCALE_DEFAULT
    };
    let mut best: Option<f32> = None;
    for &s in allowed {
        let better = best.is_none_or(|b| {
            let (ds, db) = ((s - requested).abs(), (b - requested).abs());
            ds < db - SCALE_EPSILON || ((ds - db).abs() <= SCALE_EPSILON && s > b)
        });
        if better {
            best = Some(s);
        }
    }
    best.unwrap_or(UI_SCALE_MAX)
}

/// An explicit HUD coordinate space: `scale` world pixels per UI pixel and
/// the resulting `width × height` UI canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiViewport {
    scale: f32,
    width: u32,
    height: u32,
}

impl UiViewport {
    /// The native `960 × 540` UI (scale `1.0`).
    pub const NATIVE: Self = Self {
        scale: 1.0,
        width: TARGET_WIDTH_INT,
        height: TARGET_HEIGHT_INT,
    };

    /// Builds a viewport for a UI scale.
    ///
    /// # Arguments
    ///
    /// * `scale` - UI scale, clamped to `UI_SCALE_MIN..=UI_SCALE_MAX`;
    ///   non-finite values use the default.
    ///
    /// # Returns
    ///
    /// * The viewport with its rounded UI canvas size.
    pub fn from_scale(scale: f32) -> Self {
        let scale = if scale.is_finite() {
            scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
        } else {
            UI_SCALE_DEFAULT
        };
        Self {
            scale,
            width: (TARGET_WIDTH / scale).round() as u32,
            height: (TARGET_HEIGHT / scale).round() as u32,
        }
    }

    /// Returns the UI scale (world pixels per UI pixel).
    ///
    /// # Returns
    ///
    /// * The scale factor.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Returns the UI canvas width in UI pixels.
    ///
    /// # Returns
    ///
    /// * The width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the UI canvas height in UI pixels.
    ///
    /// # Returns
    ///
    /// * The height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the UI canvas size.
    ///
    /// # Returns
    ///
    /// * `(width, height)` in UI pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Converts a (sub-pixel) logical world position to the UI pixel that
    /// contains it.
    ///
    /// # Arguments
    ///
    /// * `x` - World X in `0.0..960.0`.
    /// * `y` - World Y in `0.0..540.0`.
    ///
    /// # Returns
    ///
    /// * `(ui_x, ui_y)` in UI pixels.
    pub fn world_to_ui(&self, x: f32, y: f32) -> (i32, i32) {
        (
            (x / self.scale + SCALE_EPSILON * 10.0).floor() as i32,
            (y / self.scale + SCALE_EPSILON * 10.0).floor() as i32,
        )
    }

    /// Converts a UI pixel to its logical world position.
    ///
    /// Inverse of [`UiViewport::world_to_ui`]: feeding the result back
    /// yields the same UI pixel.
    ///
    /// # Arguments
    ///
    /// * `x` - UI X.
    /// * `y` - UI Y.
    ///
    /// # Returns
    ///
    /// * `(world_x, world_y)` as sub-pixel world coordinates.
    pub fn ui_to_world(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 * self.scale, y as f32 * self.scale)
    }

    /// Returns the maximum logical world-space pointer position that maps to
    /// the bottom-right UI pixel `(width - 1, height - 1)` while keeping the
    /// integer world coordinate within `0..TARGET_WIDTH_INT` ×
    /// `0..TARGET_HEIGHT_INT`.
    ///
    /// # Returns
    ///
    /// * `(max_x, max_y)` in logical world pixels.
    pub fn max_world_pointer(&self) -> (f32, f32) {
        self.ui_to_world(self.width as i32 - 1, self.height as i32 - 1)
    }
}

impl Default for UiViewport {
    fn default() -> Self {
        Self::NATIVE
    }
}

thread_local! {
    static ACTIVE: Cell<UiViewport> = const { Cell::new(UiViewport::NATIVE) };
}

/// Returns the viewport active on this thread.
///
/// # Returns
///
/// * The viewport set by the innermost [`activate`] guard, or
///   [`UiViewport::NATIVE`].
pub fn active() -> UiViewport {
    ACTIVE.with(Cell::get)
}

/// Returns the active UI canvas width.
///
/// # Returns
///
/// * Width in UI pixels.
pub fn ui_width() -> u32 {
    active().width
}

/// Returns the active UI canvas height.
///
/// # Returns
///
/// * Height in UI pixels.
pub fn ui_height() -> u32 {
    active().height
}

/// Replaces the active viewport inside an existing [`activate`] scope.
///
/// # Arguments
///
/// * `viewport` - New active viewport; the enclosing guard still restores
///   the previous value when dropped.
pub fn set_active(viewport: UiViewport) {
    ACTIVE.with(|c| c.set(viewport));
}

/// Restores the previously active viewport when dropped.
#[must_use = "the viewport is only active while the guard is alive"]
pub struct ActiveViewportGuard {
    previous: UiViewport,
    _not_send: PhantomData<*const ()>,
}

impl Drop for ActiveViewportGuard {
    fn drop(&mut self) {
        set_active(self.previous);
    }
}

/// Makes `viewport` the active viewport for this thread until the returned
/// guard is dropped.
///
/// # Arguments
///
/// * `viewport` - Viewport to activate.
///
/// # Returns
///
/// * A guard that restores the previous viewport on drop.
pub fn activate(viewport: UiViewport) -> ActiveViewportGuard {
    let previous = active();
    set_active(viewport);
    ActiveViewportGuard {
        previous,
        _not_send: PhantomData,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(view_w: f32, k: u32) -> DisplayMetrics {
        DisplayMetrics::new(view_w, view_w * 9.0 / 16.0, k)
    }

    #[test]
    fn for_viewport_uses_frame_scale_or_whole_fallback_ratio() {
        assert_eq!(
            DisplayMetrics::for_viewport(1920.0, 1080.0, 4).px_per_world,
            2
        );
        // Frame targets round up (1.33x -> 2x supersample).
        assert_eq!(
            DisplayMetrics::for_viewport(1280.0, 720.0, 4).px_per_world,
            2
        );
        assert_eq!(
            DisplayMetrics::for_viewport(3840.0, 2160.0, 2).px_per_world,
            2
        );
        // Fallback (no render targets) uses the whole part of the ratio.
        assert_eq!(
            DisplayMetrics::for_viewport(1280.0, 720.0, 0).px_per_world,
            1
        );
        assert_eq!(
            DisplayMetrics::for_viewport(1920.0, 1080.0, 0).px_per_world,
            2
        );
        assert_eq!(DisplayMetrics::for_viewport(0.0, 0.0, 0).px_per_world, 1);
    }

    #[test]
    fn min_ui_scale_never_drops_below_one_device_pixel() {
        assert_eq!(min_ui_scale_for_viewport(960.0, 540.0), 1.0);
        assert_eq!(min_ui_scale_for_viewport(1280.0, 720.0), 0.75);
        assert_eq!(min_ui_scale_for_viewport(1600.0, 900.0), 0.60);
        assert_eq!(min_ui_scale_for_viewport(1920.0, 1080.0), 0.50);
        assert_eq!(min_ui_scale_for_viewport(3840.0, 2160.0), 0.50);
        assert_eq!(min_ui_scale_for_viewport(640.0, 360.0), 1.0);
        assert_eq!(min_ui_scale_for_viewport(0.0, 0.0), 1.0);
        assert_eq!(min_ui_scale_for_viewport(f32::NAN, 540.0), 1.0);
    }

    #[test]
    fn native_window_only_allows_full_scale() {
        assert_eq!(allowed_ui_scales(metrics(960.0, 1)), vec![1.0]);
    }

    #[test]
    fn allowed_scales_are_whole_frame_pixels() {
        // 1080p at 2x supersample: 1 or 2 frame px per UI px.
        assert_eq!(allowed_ui_scales(metrics(1920.0, 2)), vec![0.5, 1.0]);
        // 1280x720 at 2x: 50% would be sub-pixel on screen.
        assert_eq!(allowed_ui_scales(metrics(1280.0, 2)), vec![1.0]);
        // 4K-ish at 4x: quarter steps.
        assert_eq!(allowed_ui_scales(metrics(3840.0, 4)), vec![0.5, 0.75, 1.0]);
        // 3x: 0.5 is not a multiple of 1/3.
        let three = allowed_ui_scales(metrics(2880.0, 3));
        assert_eq!(three.len(), 2);
        assert!((three[0] - 2.0 / 3.0).abs() < 1e-6);
        // Every allowed scale gives an integer UI canvas and integer device ratio.
        for k in 1..=8 {
            for s in allowed_ui_scales(metrics(960.0 * k as f32, k)) {
                let vp = UiViewport::from_scale(s);
                assert!(
                    ((960.0 / s) - vp.width() as f32).abs() < 1e-3,
                    "k={k} s={s}"
                );
                assert!(
                    ((540.0 / s) - vp.height() as f32).abs() < 1e-3,
                    "k={k} s={s}"
                );
                assert!(((s * k as f32) - (s * k as f32).round()).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn snap_picks_nearest_with_ties_to_larger() {
        let allowed = [0.5, 0.75, 1.0];
        assert_eq!(snap_ui_scale(0.55, &allowed), 0.5);
        assert_eq!(snap_ui_scale(0.625, &allowed), 0.75);
        assert_eq!(snap_ui_scale(0.9, &allowed), 1.0);
        assert_eq!(snap_ui_scale(0.75, &[0.5, 1.0]), 1.0);
        assert_eq!(snap_ui_scale(0.7, &[0.5, 1.0]), 0.5);
        assert_eq!(snap_ui_scale(f32::NAN, &allowed), 1.0);
        assert_eq!(snap_ui_scale(0.5, &[]), 1.0);
    }

    #[test]
    fn effective_scale_falls_back_when_window_shrinks() {
        let big = metrics(1920.0, 2);
        let small = metrics(960.0, 1);
        assert_eq!(big.effective_ui_scale(0.5), 0.5);
        assert_eq!(small.effective_ui_scale(0.5), 1.0);
    }

    #[test]
    fn viewport_size_scales_inversely() {
        assert_eq!(UiViewport::from_scale(1.0).size(), (960, 540));
        assert_eq!(UiViewport::from_scale(0.75).size(), (1280, 720));
        assert_eq!(UiViewport::from_scale(0.5).size(), (1920, 1080));
        assert_eq!(UiViewport::from_scale(0.1).size(), (1920, 1080));
        assert_eq!(UiViewport::from_scale(f32::NAN), UiViewport::NATIVE);
    }

    #[test]
    fn world_ui_roundtrip_hits_every_ui_pixel() {
        for s in [0.5, 2.0 / 3.0, 0.75, 0.8, 1.0] {
            let vp = UiViewport::from_scale(s);
            for x in 0..vp.width() as i32 {
                let (wx, wy) = vp.ui_to_world(x, x / 2);
                assert_eq!(vp.world_to_ui(wx, wy), (x, x / 2), "scale {s}");
            }
        }
    }

    #[test]
    fn max_world_pointer_reaches_bottom_right_ui_pixel_within_world_bounds() {
        for s in [0.5, 2.0 / 3.0, 0.75, 0.8, 1.0] {
            let vp = UiViewport::from_scale(s);
            let (max_x, max_y) = vp.max_world_pointer();
            assert_eq!(
                vp.world_to_ui(max_x, max_y),
                (vp.width() as i32 - 1, vp.height() as i32 - 1),
                "scale {s}"
            );
            assert_eq!(max_x as i32, TARGET_WIDTH_INT as i32 - 1, "scale {s}");
            assert_eq!(max_y as i32, TARGET_HEIGHT_INT as i32 - 1, "scale {s}");
        }
    }

    #[test]
    fn world_to_ui_uses_sub_pixel_precision() {
        let vp = UiViewport::from_scale(0.5);
        assert_eq!(vp.world_to_ui(100.0, 50.0), (200, 100));
        assert_eq!(vp.world_to_ui(100.5, 50.5), (201, 101));
        assert_eq!(vp.world_to_ui(100.49, 50.2), (200, 100));
    }

    #[test]
    fn activate_guard_scopes_and_restores() {
        assert_eq!(active(), UiViewport::NATIVE);
        {
            let _outer = activate(UiViewport::from_scale(0.5));
            assert_eq!((ui_width(), ui_height()), (1920, 1080));
            {
                let _inner = activate(UiViewport::from_scale(0.75));
                assert_eq!(ui_width(), 1280);
                set_active(UiViewport::from_scale(1.0));
                assert_eq!(ui_width(), 960);
            }
            assert_eq!(ui_width(), 1920);
        }
        assert_eq!(active(), UiViewport::NATIVE);
    }
}
