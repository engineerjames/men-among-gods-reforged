//! Horizontal slider widget for numeric values.

use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget};

/// Height of the slider track bar in pixels.
const TRACK_H: u32 = 4;
/// Width of the slider thumb handle in pixels.
const THUMB_W: u32 = 8;
/// Height of the slider thumb handle in pixels.
const THUMB_H: u32 = 14;
/// Horizontal offset from the left edge where the track begins (label area).
const TRACK_LEFT_INSET: i32 = 0;

/// A horizontal slider that maps a mouse click position to a floating-point
/// value between `min` and `max`.
///
/// The widget renders a label above the track, a horizontal bar, a
/// draggable thumb, and a percentage readout on the right.
pub struct Slider {
    bounds: Bounds,
    label: String,
    font: usize,
    value: f32,
    min: f32,
    max: f32,
    hovered: bool,
    /// Whether the left mouse button is currently held down over the track.
    dragging: bool,
    /// One-shot flag indicating the value changed since last read.
    changed: bool,
    /// Additive tint alpha applied on hover (0–255).
    hover_alpha: u8,
    /// Whether the slider is in active controller-adjust mode.
    active: bool,
    /// Whether the slider accepts user input. When disabled, the widget
    /// renders dimmed and ignores mouse/controller events.
    enabled: bool,
    /// When `true`, renders `value * 100` as the percentage readout instead of
    /// normalizing `(value - min) / (max - min)` into `0%..100%`.
    direct_percent: bool,
    /// Optional ascending list of values the slider is restricted to. Empty
    /// means the slider is continuous between `min` and `max`.
    snap_points: Vec<f32>,
}

impl Slider {
    /// Creates a new horizontal slider.
    ///
    /// # Arguments
    ///
    /// * `bounds` - Position and size of the entire widget area.
    /// * `label` - Text drawn to the left of the track.
    /// * `min` - Minimum value (left end of track).
    /// * `max` - Maximum value (right end of track).
    /// * `initial` - Starting value, clamped to `[min, max]`.
    /// * `font` - Bitmap font index (0–3).
    ///
    /// # Returns
    ///
    /// A new `Slider`.
    pub fn new(bounds: Bounds, label: &str, min: f32, max: f32, initial: f32, font: usize) -> Self {
        Self {
            bounds,
            label: label.to_owned(),
            font,
            value: initial.clamp(min, max),
            min,
            max,
            hovered: false,
            dragging: false,
            changed: false,
            hover_alpha: 48,
            active: false,
            enabled: true,
            direct_percent: false,
            snap_points: Vec::new(),
        }
    }

    /// Displays `value * 100%` directly (e.g. `50%..100%` for `min = 0.5, max = 1.0`)
    /// rather than mapping `[min, max]` to `0%..100%`.
    pub fn with_direct_percent(mut self) -> Self {
        self.direct_percent = true;
        self
    }

    /// Returns `true` while the user is actively dragging the thumb with the mouse.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Returns the current slider value.
    ///
    /// # Returns
    ///
    /// * Value returned by `value`.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Restricts the slider to a set of discrete values.
    ///
    /// Points are clamped to `[min, max]`, sorted and de-duplicated. The
    /// current value snaps to the nearest point without marking the slider
    /// changed. Passing the points already in use is a no-op.
    ///
    /// # Arguments
    ///
    /// * `points` - Allowed values; an empty slice makes the slider continuous.
    pub fn set_snap_points(&mut self, points: &[f32]) {
        let mut pts: Vec<f32> = points
            .iter()
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(self.min, self.max))
            .collect();
        pts.sort_by(f32::total_cmp);
        pts.dedup_by(|a, b| (*a - *b).abs() <= f32::EPSILON);
        if pts == self.snap_points {
            return;
        }
        self.snap_points = pts;
        self.value = self.snap(self.value);
    }

    /// Returns the snap points currently in use (empty when continuous).
    ///
    /// # Returns
    ///
    /// * Ascending list of allowed values.
    pub fn snap_points(&self) -> &[f32] {
        &self.snap_points
    }

    /// Clamps `value` to `[min, max]` and snaps it to the nearest snap point.
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate value.
    ///
    /// # Returns
    ///
    /// * The clamped value, or the nearest snap point (ties go to the larger).
    fn snap(&self, value: f32) -> f32 {
        let v = value.clamp(self.min, self.max);
        self.snap_points
            .iter()
            .copied()
            .reduce(|best, p| {
                if (p - v).abs() <= (best - v).abs() {
                    p
                } else {
                    best
                }
            })
            .unwrap_or(v)
    }

    /// Sets the slider value without triggering the changed flag.
    ///
    /// Use this when syncing from external state (e.g. loading a profile).
    ///
    /// # Arguments
    ///
    /// * `value` - New value, clamped to `[min, max]` and snapped to the
    ///   nearest snap point when any are set.
    pub fn set_value(&mut self, value: f32) {
        self.value = self.snap(value);
    }

    /// Returns `true` once if the value changed since the last call.
    ///
    /// Clears the flag on read.
    ///
    /// # Returns
    ///
    /// * `true` when `was_changed` succeeds or the condition is met, otherwise `false`.
    pub fn was_changed(&mut self) -> bool {
        let c = self.changed;
        self.changed = false;
        c
    }

    /// Programmatically sets the hover highlight state.
    ///
    /// Used by controller navigation to visually indicate focus.
    ///
    /// # Arguments
    ///
    /// * `hovered` - `true` to show the hover highlight, `false` to hide it.
    pub fn set_hovered(&mut self, hovered: bool) {
        self.hovered = hovered;
    }

    /// Adjusts the slider value by `delta`, clamping to `[min, max]`.
    ///
    /// With snap points set, moves to the next snap point in the direction of
    /// `delta` instead. Sets the changed flag if the value actually moved.
    ///
    /// # Arguments
    ///
    /// * `delta` - Amount to add (positive = increase, negative = decrease).
    pub fn adjust_by(&mut self, delta: f32) {
        let new_val = if self.snap_points.is_empty() {
            (self.value + delta).clamp(self.min, self.max)
        } else if delta > 0.0 {
            self.snap_points
                .iter()
                .copied()
                .find(|&p| p > self.value + f32::EPSILON)
                .unwrap_or(self.value)
        } else if delta < 0.0 {
            self.snap_points
                .iter()
                .rev()
                .copied()
                .find(|&p| p < self.value - f32::EPSILON)
                .unwrap_or(self.value)
        } else {
            self.value
        };
        if (new_val - self.value).abs() > f32::EPSILON {
            self.value = new_val;
            self.changed = true;
        }
    }

    /// Sets whether the slider is in active controller-adjust mode.
    ///
    /// When active, a gold border is drawn to indicate the slider is
    /// being adjusted via controller input.
    ///
    /// # Arguments
    ///
    /// * `active` - `true` to show active highlight, `false` to clear it.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// Enables or disables user interaction.
    ///
    /// A disabled slider renders dimmed and does not react to mouse or
    /// controller input. Existing value is preserved.
    ///
    /// # Arguments
    ///
    /// * `enabled` - `true` to accept input, `false` to disable.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.hovered = false;
            self.dragging = false;
            self.active = false;
        }
    }

    /// Returns whether the slider currently accepts user input.
    ///
    /// # Returns
    ///
    /// * `true` if the slider is enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns the track region (the clickable bar area), expressed as
    /// `(x_start, x_end, y_center)` in absolute coordinates.
    fn track_geometry(&self) -> (i32, i32, i32) {
        // Label area is the left portion; track starts after it.
        let label_width = font_cache::text_width(&self.label) as i32 + 6;
        let value_text_w = font_cache::text_width("100%") as i32 + 4;
        let track_x_start = self.bounds.x + TRACK_LEFT_INSET + label_width;
        let track_x_end = self.bounds.x + self.bounds.width as i32 - value_text_w;
        let track_y_center = self.bounds.y + self.bounds.height as i32 / 2;
        (track_x_start, track_x_end, track_y_center)
    }

    /// Returns the clickable track area (excluding the label and value text).
    ///
    /// Clicking its left edge selects the minimum value and its right edge
    /// the maximum, which automation scripts use to pick extreme values.
    ///
    /// # Returns
    ///
    /// * Bounds spanning the track horizontally and the slider vertically.
    pub fn track_bounds(&self) -> Bounds {
        let (x_start, x_end, _) = self.track_geometry();
        Bounds::new(
            x_start,
            self.bounds.y,
            (x_end - x_start).max(1) as u32,
            self.bounds.height,
        )
    }

    /// Converts an absolute X coordinate to a slider value.
    fn x_to_value(&self, x: i32) -> f32 {
        let (x_start, x_end, _) = self.track_geometry();
        let track_w = (x_end - x_start).max(1) as f32;
        let t = ((x - x_start) as f32 / track_w).clamp(0.0, 1.0);
        self.snap(self.min + t * (self.max - self.min))
    }
}

impl Widget for Slider {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        self.bounds.x = x;
        self.bounds.y = y;
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.enabled {
            return EventResponse::Ignored;
        }
        match event {
            UiEvent::MouseMove { x, y } => {
                self.hovered = self.bounds.contains_point(*x, *y);
                if self.dragging {
                    let new_val = self.x_to_value(*x);
                    if (new_val - self.value).abs() > f32::EPSILON {
                        self.value = new_val;
                        self.changed = true;
                    }
                    return EventResponse::Consumed;
                }
                EventResponse::Ignored
            }
            UiEvent::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            } => {
                if self.bounds.contains_point(*x, *y) {
                    self.dragging = true;
                    let new_val = self.x_to_value(*x);
                    if (new_val - self.value).abs() > f32::EPSILON {
                        self.value = new_val;
                        self.changed = true;
                    }
                    EventResponse::Consumed
                } else {
                    EventResponse::Ignored
                }
            }
            UiEvent::MouseClick {
                x,
                y,
                button: MouseButton::Left,
                ..
            } => {
                self.dragging = false;
                if self.bounds.contains_point(*x, *y) {
                    let new_val = self.x_to_value(*x);
                    if (new_val - self.value).abs() > f32::EPSILON {
                        self.value = new_val;
                        self.changed = true;
                    }
                    EventResponse::Consumed
                } else {
                    EventResponse::Ignored
                }
            }
            _ => EventResponse::Ignored,
        }
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        let (track_x_start, track_x_end, track_y_center) = self.track_geometry();
        let track_w = (track_x_end - track_x_start).max(1) as u32;

        let dim = !self.enabled;

        // Label text (left side)
        let label_y =
            self.bounds.y + (self.bounds.height as i32 - font_cache::BITMAP_GLYPH_H as i32) / 2;
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            self.font,
            &self.label,
            self.bounds.x,
            label_y,
            if dim {
                font_cache::TextStyle::faded(120)
            } else {
                font_cache::TextStyle::PLAIN
            },
        )?;

        // Track bar (centered vertically)
        let track_rect = sdl2::rect::Rect::new(
            track_x_start,
            track_y_center - (TRACK_H as i32 / 2),
            track_w,
            TRACK_H,
        );
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(if dim {
            Color::RGBA(70, 70, 80, 120)
        } else {
            Color::RGBA(100, 100, 120, 200)
        });
        ctx.canvas.fill_rect(track_rect)?;

        // Thumb handle
        let t = if (self.max - self.min).abs() > f32::EPSILON {
            (self.value - self.min) / (self.max - self.min)
        } else {
            1.0
        };
        let thumb_x = track_x_start + (t * (track_w.saturating_sub(THUMB_W)) as f32).round() as i32;
        let thumb_y = track_y_center - (THUMB_H as i32 / 2);
        let thumb_rect = sdl2::rect::Rect::new(thumb_x, thumb_y, THUMB_W, THUMB_H);

        ctx.canvas.set_draw_color(if dim {
            Color::RGBA(130, 135, 145, 120)
        } else {
            Color::RGBA(200, 210, 230, 240)
        });
        ctx.canvas.fill_rect(thumb_rect)?;
        ctx.canvas.set_draw_color(if dim {
            Color::RGBA(100, 100, 110, 120)
        } else {
            Color::RGBA(140, 140, 160, 240)
        });
        ctx.canvas.draw_rect(thumb_rect)?;

        // Value text (right side, as percentage)
        let pct = if self.direct_percent {
            (self.value * 100.0).round() as i32
        } else {
            ((self.value - self.min) / (self.max - self.min) * 100.0).round() as i32
        };
        let value_text = format!("{}%", pct);
        let value_x = track_x_end + 4;
        let value_y = label_y;
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            self.font,
            &value_text,
            value_x,
            value_y,
            if dim {
                font_cache::TextStyle::faded(120)
            } else {
                font_cache::TextStyle::PLAIN
            },
        )?;

        // Hover highlight
        if self.hovered {
            let full_rect = sdl2::rect::Rect::new(
                self.bounds.x,
                self.bounds.y,
                self.bounds.width,
                self.bounds.height,
            );
            ctx.canvas.set_blend_mode(BlendMode::ADD);
            ctx.canvas
                .set_draw_color(Color::RGBA(255, 255, 255, self.hover_alpha));
            ctx.canvas.fill_rect(full_rect)?;
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
        }

        // Active adjust mode: draw gold border to indicate controller is adjusting.
        if self.active {
            let full_rect = sdl2::rect::Rect::new(
                self.bounds.x,
                self.bounds.y,
                self.bounds.width,
                self.bounds.height,
            );
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
            ctx.canvas.set_draw_color(Color::RGBA(255, 200, 50, 220));
            ctx.canvas.draw_rect(full_rect)?;
            if full_rect.width() > 2 && full_rect.height() > 2 {
                let inner = sdl2::rect::Rect::new(
                    full_rect.x() + 1,
                    full_rect.y() + 1,
                    full_rect.width() - 2,
                    full_rect.height() - 2,
                );
                ctx.canvas.draw_rect(inner)?;
            }
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::KeyModifiers;

    #[test]
    fn initial_value_clamped() {
        let s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 1.5, 0);
        assert!((s.value() - 1.0).abs() < f32::EPSILON);

        let s2 = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, -0.5, 0);
        assert!((s2.value() - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn set_value_clamps() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.5, 0);
        s.set_value(2.0);
        assert!((s.value() - 1.0).abs() < f32::EPSILON);
        s.set_value(-1.0);
        assert!((s.value() - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn set_value_does_not_trigger_changed() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.5, 0);
        s.set_value(0.8);
        assert!(!s.was_changed());
    }

    #[test]
    fn click_outside_ignored() {
        let mut s = Slider::new(Bounds::new(10, 10, 200, 16), "Vol", 0.0, 1.0, 0.5, 0);
        let resp = s.handle_event(&UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
        assert!(!s.was_changed());
    }

    #[test]
    fn click_inside_changes_value() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.0, 0);
        let resp = s.handle_event(&UiEvent::MouseClick {
            x: 100,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);
        assert!(s.was_changed());
        // Value should be somewhere between 0 and 1 based on click position.
        assert!(s.value() > 0.0);
        assert!(s.value() <= 1.0);
    }

    #[test]
    fn was_changed_clears_on_read() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.0, 0);
        s.handle_event(&UiEvent::MouseClick {
            x: 100,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert!(s.was_changed());
        assert!(!s.was_changed());
    }

    #[test]
    fn disabled_slider_ignores_input() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.0, 0);
        s.set_enabled(false);
        assert!(!s.is_enabled());
        let resp = s.handle_event(&UiEvent::MouseClick {
            x: 100,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
        assert!(!s.was_changed());
        assert!((s.value()).abs() < f32::EPSILON);
    }

    #[test]
    fn re_enabled_slider_accepts_input_again() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "Vol", 0.0, 1.0, 0.0, 0);
        s.set_enabled(false);
        s.set_enabled(true);
        assert!(s.is_enabled());
        let resp = s.handle_event(&UiEvent::MouseClick {
            x: 100,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);
        assert!(s.was_changed());
    }

    #[test]
    fn snap_points_restrict_value_and_clicks() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "UI", 0.5, 1.0, 0.8, 0);
        s.set_snap_points(&[1.0, 0.5, 0.75]);
        assert_eq!(s.snap_points(), &[0.5, 0.75, 1.0]);
        assert_eq!(s.value(), 0.75);
        assert!(!s.was_changed());

        s.set_value(0.6);
        assert_eq!(s.value(), 0.5);

        let (x_start, _, _) = s.track_geometry();
        s.handle_event(&UiEvent::MouseClick {
            x: x_start + 1,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(s.value(), 0.5);
        s.handle_event(&UiEvent::MouseClick {
            x: 199,
            y: 8,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(s.value(), 1.0);
        assert!(s.was_changed());
    }

    #[test]
    fn adjust_by_steps_between_snap_points() {
        let mut s = Slider::new(Bounds::new(0, 0, 200, 16), "UI", 0.5, 1.0, 1.0, 0);
        s.set_snap_points(&[0.5, 2.0 / 3.0, 1.0]);
        s.adjust_by(-0.05);
        assert!((s.value() - 2.0 / 3.0).abs() < 1e-6);
        assert!(s.was_changed());
        s.adjust_by(-0.05);
        assert_eq!(s.value(), 0.5);
        s.adjust_by(-0.05);
        assert_eq!(s.value(), 0.5);
        assert!(s.was_changed());
        assert!(!s.was_changed());
        s.adjust_by(0.05);
        assert!((s.value() - 2.0 / 3.0).abs() < 1e-6);
    }
}
