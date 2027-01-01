use sdl2::{event::Event, video::Window};

/// Computes the largest integer zoom factor `>= 1` whose scaled logical frame
/// fits inside a `drawable_w × drawable_h` pixel surface.
///
/// # Arguments
///
/// * `drawable_w` - Drawable width in physical pixels.
/// * `drawable_h` - Drawable height in physical pixels.
/// * `logical_w` - Logical frame width.
/// * `logical_h` - Logical frame height.
///
/// # Returns
///
/// * An integer scale factor `>= 1`.
fn pixel_perfect_scale(drawable_w: f32, drawable_h: f32, logical_w: f32, logical_h: f32) -> u32 {
    if !drawable_w.is_finite()
        || !drawable_h.is_finite()
        || !logical_w.is_finite()
        || !logical_h.is_finite()
        || logical_w <= 0.0
        || logical_h <= 0.0
    {
        return 1;
    }
    (drawable_w / logical_w)
        .floor()
        .min((drawable_h / logical_h).floor())
        .max(1.0) as u32
}

/// Computes the window size that exactly contains the largest integer-scaled
/// logical viewport fitting inside the current drawable area.
///
/// # Arguments
///
/// * `window_size` - Current window size in OS window coordinates.
/// * `drawable_size` - Current renderer drawable size in physical pixels.
/// * `logical_size` - Game rendering size in logical pixels.
///
/// # Returns
///
/// * The smaller window size that removes unused letterbox space, or `None`
///   when any supplied dimension is zero.
pub fn fitted_pixel_perfect_window_size(
    window_size: (u32, u32),
    drawable_size: (u32, u32),
    logical_size: (u32, u32),
) -> Option<(u32, u32)> {
    let (window_width, window_height) = window_size;
    let (drawable_width, drawable_height) = drawable_size;
    let (logical_width, logical_height) = logical_size;
    if window_width == 0
        || window_height == 0
        || drawable_width == 0
        || drawable_height == 0
        || logical_width == 0
        || logical_height == 0
    {
        return None;
    }

    let integer_scale = pixel_perfect_scale(
        drawable_width as f32,
        drawable_height as f32,
        logical_width as f32,
        logical_height as f32,
    );
    let viewport_width = logical_width.saturating_mul(integer_scale);
    let viewport_height = logical_height.saturating_mul(integer_scale);
    let fitted_width = (u64::from(viewport_width) * u64::from(window_width)
        + u64::from(drawable_width) / 2)
        / u64::from(drawable_width);
    let fitted_height = (u64::from(viewport_height) * u64::from(window_height)
        + u64::from(drawable_height) / 2)
        / u64::from(drawable_height);

    Some((fitted_width as u32, fitted_height as u32))
}

/// Computes the viewport rectangle used to map logical coordinates
/// into the current drawable area.
///
/// When `pixel_perfect_scaling` is enabled, this emulates SDL integer scaling
/// by using an integer zoom factor and centering the result. Otherwise it uses
/// aspect-preserving continuous letterboxing. The same rect is used to blit the
/// rendered frame, so mouse mapping and presentation always agree.
///
/// # Arguments
/// * `window` - The SDL2 window to measure.
/// * `logical_width` - The width of the logical coordinate space.
/// * `logical_height` - The height of the logical coordinate space.
/// * `pixel_perfect_scaling` - Whether integer scaling is active.
///
/// # Returns
/// * `(view_x, view_y, view_w, view_h)` in drawable pixels.
pub fn logical_viewport(
    window: &Window,
    logical_width: f32,
    logical_height: f32,
    pixel_perfect_scaling: bool,
) -> (f32, f32, f32, f32) {
    let (drawable_w, drawable_h) = window.drawable_size();
    let ww = drawable_w as f32;
    let wh = drawable_h as f32;

    if ww <= 0.0 || wh <= 0.0 {
        return (0.0, 0.0, logical_width, logical_height);
    }

    if pixel_perfect_scaling {
        let scale = pixel_perfect_scale(ww, wh, logical_width, logical_height) as f32;
        let view_w = logical_width * scale;
        let view_h = logical_height * scale;
        let view_x = (ww - view_w) * 0.5;
        let view_y = (wh - view_h) * 0.5;
        return (view_x, view_y, view_w, view_h);
    }

    let target_aspect = logical_width / logical_height;
    let window_aspect = ww / wh;

    if window_aspect > target_aspect {
        let view_h = wh;
        let view_w = view_h * target_aspect;
        let view_x = (ww - view_w) * 0.5;
        (view_x, 0.0, view_w, view_h)
    } else {
        let view_w = ww;
        let view_h = view_w / target_aspect;
        let view_y = (wh - view_h) * 0.5;
        (0.0, view_y, view_w, view_h)
    }
}

/// Converts a physical window coordinate pair to sub-pixel logical coordinates
/// using a precomputed HiDPI scale and viewport rectangle.
fn to_logical_coords_with(
    x: i32,
    y: i32,
    hidpi: (f32, f32),
    viewport: (f32, f32, f32, f32),
    logical_width: f32,
    logical_height: f32,
) -> (f32, f32) {
    let (scale_x, scale_y) = hidpi;
    let (view_x, view_y, view_w, view_h) = viewport;
    if view_w <= 0.0 || view_h <= 0.0 {
        return (x as f32, y as f32);
    }
    let x_draw = x as f32 * scale_x;
    let y_draw = y as f32 * scale_y;
    (
        (x_draw - view_x) * logical_width / view_w,
        (y_draw - view_y) * logical_height / view_h,
    )
}

/// Converts a relative (delta) motion from physical window points to logical
/// coordinates using a precomputed HiDPI scale and viewport rectangle.
fn to_logical_rel_with(
    dx: i32,
    dy: i32,
    hidpi: (f32, f32),
    viewport: (f32, f32, f32, f32),
    logical_width: f32,
    logical_height: f32,
) -> (i32, i32) {
    let (scale_x, scale_y) = hidpi;
    let (_, _, view_w, view_h) = viewport;
    if view_w <= 0.0 || view_h <= 0.0 {
        return (dx, dy);
    }
    let dx_draw = dx as f32 * scale_x;
    let dy_draw = dy as f32 * scale_y;
    (
        (dx_draw * logical_width / view_w).round() as i32,
        (dy_draw * logical_height / view_h).round() as i32,
    )
}

/// Returns the sub-pixel logical position of a positioned mouse event.
///
/// [`adjust_mouse_event_for_hidpi`] rounds event coordinates to whole logical
/// pixels; this keeps the fraction so a denser UI space can hit-test
/// precisely. Rounding the result reproduces the adjusted event's `x`/`y`.
///
/// # Arguments
/// * `event` - The original (unadjusted) SDL2 event.
/// * `window` - The SDL2 window for viewport calculation.
/// * `logical_width` - The width of the logical coordinate space (e.g. 960).
/// * `logical_height` - The height of the logical coordinate space (e.g. 540).
/// * `pixel_perfect_scaling` - Whether integer scaling is active.
///
/// # Returns
/// * `Some((x, y))` for mouse motion/button events, `None` otherwise.
pub fn logical_pointer_position(
    event: &Event,
    window: &Window,
    logical_width: f32,
    logical_height: f32,
    pixel_perfect_scaling: bool,
) -> Option<(f32, f32)> {
    match *event {
        Event::MouseMotion { x, y, .. }
        | Event::MouseButtonDown { x, y, .. }
        | Event::MouseButtonUp { x, y, .. } => {
            let hidpi = hidpi_scale(window);
            let viewport =
                logical_viewport(window, logical_width, logical_height, pixel_perfect_scaling);
            Some(to_logical_coords_with(
                x,
                y,
                hidpi,
                viewport,
                logical_width,
                logical_height,
            ))
        }
        _ => None,
    }
}

/// Returns the ratio of drawable size to window size on each axis.
///
/// On Retina / HiDPI displays this is typically `(2.0, 2.0)`; on standard
/// displays it is `(1.0, 1.0)`.
///
/// # Arguments
/// * `window` - The SDL2 window to query.
///
/// # Returns
/// * `(scale_x, scale_y)`.
fn hidpi_scale(window: &Window) -> (f32, f32) {
    let (window_w, window_h) = window.size();
    let (drawable_w, drawable_h) = window.drawable_size();
    let scale_x = if window_w > 0 {
        drawable_w as f32 / window_w as f32
    } else {
        1.0
    };
    let scale_y = if window_h > 0 {
        drawable_h as f32 / window_h as f32
    } else {
        1.0
    };
    (scale_x, scale_y)
}

/// Re-maps mouse event coordinates from physical window space to the logical
/// coordinate space (`960×540`) used by the game renderer, and returns the
/// unrounded sub-pixel logical pointer position for positioned mouse events.
///
/// Computes the window's HiDPI scale and viewport rectangle once per mouse
/// event rather than re-querying SDL for each coordinate conversion.
///
/// # Arguments
/// * `event` - The original SDL2 event (consumed).
/// * `window` - The SDL2 window for viewport calculation.
/// * `logical_width` - The width of the logical coordinate space (e.g. 960).
/// * `logical_height` - The height of the logical coordinate space (e.g. 540).
/// * `pixel_perfect_scaling` - Whether integer scaling is active.
///
/// # Returns
/// * `(adjusted_event, pointer_logical)` where `pointer_logical` is `Some` for
///   mouse motion and button events and `None` for all other events.
pub fn adjust_mouse_event_for_hidpi_with_pointer(
    event: Event,
    window: &Window,
    logical_width: f32,
    logical_height: f32,
    pixel_perfect_scaling: bool,
) -> (Event, Option<(f32, f32)>) {
    match event {
        Event::MouseMotion {
            timestamp,
            window_id,
            which,
            mousestate,
            x,
            y,
            xrel,
            yrel,
        } => {
            let hidpi = hidpi_scale(window);
            let viewport =
                logical_viewport(window, logical_width, logical_height, pixel_perfect_scaling);
            let (fx, fy) =
                to_logical_coords_with(x, y, hidpi, viewport, logical_width, logical_height);
            let (xrel, yrel) =
                to_logical_rel_with(xrel, yrel, hidpi, viewport, logical_width, logical_height);
            (
                Event::MouseMotion {
                    timestamp,
                    window_id,
                    which,
                    mousestate,
                    x: fx.round() as i32,
                    y: fy.round() as i32,
                    xrel,
                    yrel,
                },
                Some((fx, fy)),
            )
        }
        Event::MouseButtonDown {
            timestamp,
            window_id,
            which,
            mouse_btn,
            clicks,
            x,
            y,
        } => {
            let hidpi = hidpi_scale(window);
            let viewport =
                logical_viewport(window, logical_width, logical_height, pixel_perfect_scaling);
            let (fx, fy) =
                to_logical_coords_with(x, y, hidpi, viewport, logical_width, logical_height);
            (
                Event::MouseButtonDown {
                    timestamp,
                    window_id,
                    which,
                    mouse_btn,
                    clicks,
                    x: fx.round() as i32,
                    y: fy.round() as i32,
                },
                Some((fx, fy)),
            )
        }
        Event::MouseButtonUp {
            timestamp,
            window_id,
            which,
            mouse_btn,
            clicks,
            x,
            y,
        } => {
            let hidpi = hidpi_scale(window);
            let viewport =
                logical_viewport(window, logical_width, logical_height, pixel_perfect_scaling);
            let (fx, fy) =
                to_logical_coords_with(x, y, hidpi, viewport, logical_width, logical_height);
            (
                Event::MouseButtonUp {
                    timestamp,
                    window_id,
                    which,
                    mouse_btn,
                    clicks,
                    x: fx.round() as i32,
                    y: fy.round() as i32,
                },
                Some((fx, fy)),
            )
        }
        other => (other, None),
    }
}

/// Re-maps mouse event coordinates from physical window space to the logical
/// coordinate space (`960×540`) used by the game renderer.
///
/// # Arguments
/// * `event` - The original SDL2 mouse event (consumed).
/// * `window` - The SDL2 window for viewport calculation.
/// * `logical_width` - The width of the logical coordinate space (e.g. 960).
/// * `logical_height` - The height of the logical coordinate space (e.g. 540).
/// * `pixel_perfect_scaling` - Whether integer scaling is active.
///
/// # Returns
/// * A new `Event` with coordinates in logical space.
pub fn adjust_mouse_event_for_hidpi(
    event: Event,
    window: &Window,
    logical_width: f32,
    logical_height: f32,
    pixel_perfect_scaling: bool,
) -> Event {
    adjust_mouse_event_for_hidpi_with_pointer(
        event,
        window,
        logical_width,
        logical_height,
        pixel_perfect_scaling,
    )
    .0
}

#[cfg(test)]
mod tests {
    use super::{
        fitted_pixel_perfect_window_size, pixel_perfect_scale, to_logical_coords_with,
        to_logical_rel_with,
    };

    #[test]
    fn fitted_size_removes_standard_dpi_letterboxing() {
        assert_eq!(
            fitted_pixel_perfect_window_size((2_500, 1_440), (2_500, 1_440), (960, 540)),
            Some((1_920, 1_080))
        );
    }

    #[test]
    fn fitted_size_accounts_for_retina_drawable_pixels() {
        assert_eq!(
            fitted_pixel_perfect_window_size((1_500, 900), (3_000, 1_800), (960, 540)),
            Some((1_440, 810))
        );
    }

    #[test]
    fn fitted_size_accounts_for_fractional_dpi_scaling() {
        assert_eq!(
            fitted_pixel_perfect_window_size((1_600, 900), (2_400, 1_350), (960, 540)),
            Some((1_280, 720))
        );
    }

    #[test]
    fn fitted_size_rejects_zero_dimensions() {
        assert_eq!(
            fitted_pixel_perfect_window_size((0, 540), (0, 540), (960, 540)),
            None
        );
    }

    #[test]
    fn pixel_perfect_scale_matches_floor_min_clamped_to_one() {
        assert_eq!(pixel_perfect_scale(960.0, 540.0, 960.0, 540.0), 1);
        assert_eq!(pixel_perfect_scale(640.0, 360.0, 960.0, 540.0), 1);
        assert_eq!(pixel_perfect_scale(2560.0, 1440.0, 960.0, 540.0), 2);
        assert_eq!(pixel_perfect_scale(3840.0, 2160.0, 960.0, 540.0), 4);
        assert_eq!(pixel_perfect_scale(3840.0, 1080.0, 960.0, 540.0), 2);
    }

    #[test]
    fn to_logical_coords_and_rel_use_precomputed_hidpi_and_viewport() {
        // 1920x1080 drawable (2x Retina on 960x540 OS window) with letterbox.
        let hidpi = (2.0, 2.0);
        let viewport = (100.0, 0.0, 1920.0, 1080.0);
        let (lx, ly) = to_logical_coords_with(51, 270, hidpi, viewport, 960.0, 540.0);
        assert!((lx - 1.0).abs() < 1e-4);
        assert!((ly - 270.0).abs() < 1e-4);

        let (rdx, rdy) = to_logical_rel_with(10, -5, hidpi, viewport, 960.0, 540.0);
        assert_eq!((rdx, rdy), (10, -5));
    }
}
