//! A toggleable minimap viewport widget.

use std::ops::Range;

use chrono::{Local, Timelike};
use mag_core::constants::{INVIS, SPR_EMPTY};
use sdl2::pixels::Color;

use crate::types::map::CMapTile;
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Size (width and height) of the minimap viewport in pixels.
///
/// Change this single value to resize the expanded map display — all layout
/// math derives from it.
pub const MINIMAP_WIDGET_VIEW_SIZE: u32 = 128;

/// Full world-map dimension used to index the xmap buffer (1024×1024).
const WORLD_SIZE: usize = 1024;

/// Padding between the map pixel area and the outer panel border (pixels).
const PANEL_PADDING: u32 = 0;

/// Border thickness around the panel (pixels).
const PANEL_BORDER: u32 = 1;

/// Horizontal gap between the right edge of the map panel and the left edge
/// of the circle button (pixels).
const BUTTON_MAP_GAP: i32 = 4;

/// Width of each zoom control button in pixels.
const ZOOM_BUTTON_W: u32 = 16;

/// Height of each zoom control button in pixels.
const ZOOM_BUTTON_H: u32 = 16;

/// Horizontal gap between the zoom buttons.
const ZOOM_BUTTON_GAP: i32 = 4;

/// Vertical gap between the zoom buttons and the minimap panel.
const ZOOM_BUTTON_PANEL_GAP: i32 = 4;

/// Vertical inset that centers the zoom controls between the title bar and map.
const ZOOM_BUTTON_OFFSET_Y: i32 = ZOOM_BUTTON_PANEL_GAP / 2;

/// Height reserved for the zoom-control row above the map panel.
const ZOOM_ROW_H: i32 = ZOOM_BUTTON_H as i32 + ZOOM_BUTTON_PANEL_GAP;

/// Horizontal pixel offset applied to the minimap zoom button labels.
const ZOOM_LABEL_OFFSET_X: i32 = 1;

/// Vertical pixel offset applied to the minimap zoom button labels.
const ZOOM_LABEL_OFFSET_Y: i32 = 1;

/// Horizontal gap between the zoom-out button and the local clock display.
const CLOCK_GAP: i32 = 4;

/// Formats a local wall-clock time as either 12-hour (`"7:45 PM"`) or 24-hour (`"19:45"`).
///
/// # Arguments
///
/// * `hour24` - Hour of the day in `0..=23`.
/// * `minute` - Minute of the hour in `0..=59`.
/// * `use_24h` - `true` for 24-hour format, `false` for 12-hour AM/PM format.
///
/// # Returns
///
/// * Formatted clock text ready for rendering inside the minimap header row.
fn format_local_time(hour24: u32, minute: u32, use_24h: bool) -> String {
    if use_24h {
        format!("{hour24:02}:{minute:02}")
    } else {
        let (is_pm, hour12) = if hour24 == 0 {
            (false, 12)
        } else if hour24 < 12 {
            (false, hour24)
        } else if hour24 == 12 {
            (true, 12)
        } else {
            (true, hour24 - 12)
        };
        let suffix = if is_pm { "PM" } else { "AM" };
        format!("{hour12}:{minute:02} {suffix}")
    }
}

/// Returns the formatted current IRL local time for the minimap clock.
fn current_local_time_label(use_24h: bool) -> String {
    let now = Local::now();
    format_local_time(now.hour(), now.minute(), use_24h)
}

/// World-window sizes sampled into the fixed minimap viewport for each zoom level.
const ZOOM_SAMPLE_SIZES: [u32; 5] = [64, 96, 128, 160, 192];

/// Default zoom level preserving the current 128×128 sampling behavior.
const DEFAULT_ZOOM_LEVEL: usize = 2;

/// Background color for the panel area behind the minimap pixels.
const PANEL_BG: Color = Color::RGBA(10, 10, 30, 200);

/// Border color for the panel frame.
const PANEL_BORDER_COLOR: Color = Color::RGBA(120, 120, 140, 220);

/// RGBA color of the player-position marker.
const PLAYER_MARKER_RGBA: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];

/// Returns the color a view-grid tile contributes to the persistent world map.
///
/// Hidden (`INVIS`) tiles and tiles whose background is `SPR_EMPTY` are
/// skipped. The server sends `SPR_EMPTY` (an opaque, near-black sprite) for
/// off-world tiles and for the border bands of the view grid that it never
/// fills in, so painting it would draw a black frame around the view and wipe
/// explored cells as that frame scrolls across them. Sprites whose average
/// color is `(0, 0, 0)` (fully transparent) are skipped too. A visible item
/// overrides the background.
///
/// # Arguments
///
/// * `tile` - View-grid tile after `engine_tick` has resolved `obj1`.
/// * `avg_color` - Looks up the average color of a sprite ID.
///
/// # Returns
///
/// * `Some((r, g, b))` to paint, or `None` to leave the world-map cell as is.
pub fn tile_color(
    tile: &CMapTile,
    mut avg_color: impl FnMut(usize) -> (u8, u8, u8),
) -> Option<(u8, u8, u8)> {
    if tile.flags & INVIS != 0 || tile.ba_sprite == SPR_EMPTY as i16 {
        return None;
    }
    let mut sprite_color = |id: i32| {
        let (r, g, b) = avg_color(usize::try_from(id).ok().filter(|&id| id != 0)?);
        ((r | g | b) != 0).then_some((r, g, b))
    };
    sprite_color(tile.obj1).or_else(|| sprite_color(i32::from(tile.ba_sprite)))
}

/// Returns the viewport rows (or columns) that display one sampled world cell.
///
/// When zoomed out some world cells are skipped by the nearest-neighbour
/// sampling; those still get the single nearest viewport row so a marker on
/// them stays visible.
///
/// # Arguments
///
/// * `offset` - World-cell offset from the sampled window's origin.
/// * `sample` - World cells sampled along this axis.
/// * `view` - Viewport pixels along this axis.
///
/// # Returns
///
/// * Non-empty range of viewport indices, clamped to `0..view`.
fn view_span(offset: usize, sample: usize, view: usize) -> Range<usize> {
    let start = (offset * view).div_ceil(sample).min(view);
    let end = ((offset + 1) * view).div_ceil(sample).min(view);
    if start < end {
        start..end
    } else {
        let nearest = (offset * view / sample).min(view - 1);
        nearest..nearest + 1
    }
}

// ---------------------------------------------------------------------------
// MinimapWidget
// ---------------------------------------------------------------------------

/// A framed minimap viewport that can be toggled by the HUD button bar.
///
/// The heavy 1024×1024 xmap buffer lives on `GameScene`. Each frame the scene
/// calls [`MinimapWidget::update_viewport`] to push the 128×128 (or whatever
/// [`MINIMAP_WIDGET_VIEW_SIZE`] is set to) viewport pixels extracted from that
/// buffer. The widget then blits those pixels to the screen during
/// [`Widget::render`].
pub struct MinimapWidget {
    /// Button that reduces the sampled world area, magnifying the minimap.
    zoom_in_button: RectButton,
    /// Button that increases the sampled world area, zooming the minimap out.
    zoom_out_button: RectButton,
    /// Clickable clock showing the player's IRL local time (toggles 12h / 24h).
    clock_button: RectButton,
    /// Whether the minimap clock renders in 24-hour format (`false` = 12-hour AM/PM).
    use_24h_clock: bool,
    /// Drag-only title bar for the expanded minimap window.
    title_bar: TitleBar,
    /// Whether the expanded map panel is currently shown.
    visible: bool,
    /// Index into [`ZOOM_SAMPLE_SIZES`] selecting the current zoom level.
    zoom_level: usize,
    /// Pre-allocated pixel buffer for the viewport (VIEW_SIZE² × 4 bytes RGBA).
    viewport_pixels: Vec<u8>,
    /// True when `viewport_pixels` contains valid data ready to blit.
    viewport_dirty: bool,
    /// Top-left X of the map panel (centered below the button).
    panel_x: i32,
    /// Top-left Y of the map panel (anchored below button + gap).
    panel_y: i32,
    /// Total panel width including padding + border.
    panel_w: u32,
    /// Total panel height including padding + border.
    panel_h: u32,
    /// Stable top-left X of the expanded minimap window.
    window_x: i32,
    /// Stable top-left Y of the expanded minimap window.
    window_y: i32,
    /// Bounds enclosing the expanded window (for hit-testing).
    bounds_expanded: Bounds,
    /// Bounds occupied by the button anchor when the map is collapsed.
    bounds_collapsed: Bounds,
    /// World tile X of the most recent viewport center, captured by
    /// `update_viewport`.
    last_center_x: u16,
    /// World tile Y of the most recent viewport center.
    last_center_y: u16,
}

impl MinimapWidget {
    /// Create a new minimap widget.
    ///
    /// # Arguments
    ///
    /// * `button_cx` - X center of the toggle button in logical pixels.
    /// * `button_cy` - Y center of the toggle button in logical pixels.
    /// * `button_radius` - Radius of the toggle button in pixels.
    ///
    /// # Returns
    ///
    /// A new `MinimapWidget` with the viewport hidden.
    pub fn new(button_cx: i32, button_cy: i32, button_radius: u32) -> Self {
        let view = MINIMAP_WIDGET_VIEW_SIZE;
        let panel_w = view + 2 * (PANEL_PADDING + PANEL_BORDER);
        let panel_h = panel_w; // square

        let bounds_collapsed = Bounds::new(
            button_cx - button_radius as i32,
            button_cy - button_radius as i32,
            button_radius * 2,
            button_radius * 2,
        );
        let (window_x, window_y) = Self::default_expanded_position(
            button_cx,
            button_cy,
            button_radius,
            crate::ui_viewport::ui_width(),
        );

        let mut widget = Self {
            zoom_in_button: Self::make_zoom_button("+"),
            zoom_out_button: Self::make_zoom_button("-"),
            clock_button: Self::make_clock_button(panel_w),
            use_24h_clock: false,
            title_bar: TitleBar::new_drag_only("Minimap", window_x, window_y, panel_w),
            visible: false,
            zoom_level: DEFAULT_ZOOM_LEVEL,
            viewport_pixels: vec![0u8; (view as usize) * (view as usize) * 4],
            viewport_dirty: false,
            panel_x: 0,
            panel_y: 0,
            panel_w,
            panel_h,
            window_x,
            window_y,
            bounds_expanded: bounds_collapsed,
            bounds_collapsed,
            last_center_x: 0,
            last_center_y: 0,
        };
        widget.recompute_layout();
        widget
    }

    /// Returns the default top-left corner of the expanded minimap window:
    /// just left of the collapsed button, with the map panel top aligned to
    /// the button's top edge.
    ///
    /// # Arguments
    ///
    /// * `button_cx` - X center of the toggle button.
    /// * `button_cy` - Y center of the toggle button.
    /// * `button_radius` - Radius of the toggle button.
    /// * `ui_w` - Width of the UI viewport the window is clamped into.
    ///
    /// # Returns
    ///
    /// * `(x, y)` of the expanded window's title bar.
    pub fn default_expanded_position(
        button_cx: i32,
        button_cy: i32,
        button_radius: u32,
        ui_w: u32,
    ) -> (i32, i32) {
        let panel_w = MINIMAP_WIDGET_VIEW_SIZE + 2 * (PANEL_PADDING + PANEL_BORDER);
        let panel_x = (button_cx - button_radius as i32 - BUTTON_MAP_GAP - panel_w as i32)
            .clamp(0, (ui_w as i32 - panel_w as i32).max(0));
        let panel_y = button_cy - button_radius as i32;
        (panel_x, panel_y - ZOOM_ROW_H - TITLE_BAR_H)
    }

    /// Returns the size of the expanded minimap window (title bar, zoom row
    /// and map panel).
    ///
    /// # Returns
    ///
    /// * `(width, height)` in UI pixels.
    pub fn expanded_size(&self) -> (u32, u32) {
        (self.panel_w, self.expanded_window_height())
    }

    /// Toggle the map viewport open or closed.
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        self.zoom_in_button.set_hovered(false);
        self.zoom_out_button.set_hovered(false);
        self.clock_button.set_hovered(false);
    }

    /// Named automation targets for the visible minimap window.
    ///
    /// # Returns
    ///
    /// * `minimap_zoom_in`, `minimap_zoom_out`, and `minimap_clock` bounds; empty while hidden.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        if !self.visible {
            return Vec::new();
        }
        vec![
            ("minimap_zoom_in", *self.zoom_in_button.bounds()),
            ("minimap_zoom_out", *self.zoom_out_button.bounds()),
            ("minimap_clock", *self.clock_button.bounds()),
        ]
    }

    /// Returns whether the map viewport is currently visible.
    ///
    /// # Returns
    ///
    /// * `true` when `is_visible` succeeds or the condition is met, otherwise `false`.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Returns the stable top-left position of the expanded minimap window.
    ///
    /// # Returns
    ///
    /// The expanded window position in logical viewport pixels.
    pub fn expanded_position(&self) -> (i32, i32) {
        (self.window_x, self.window_y)
    }

    /// Updates the collapsed minimap button anchor (e.g. after a UI scale
    /// change) and re-clamps the expanded window to the live UI viewport.
    pub fn set_button_center(&mut self, button_cx: i32, button_cy: i32, button_radius: u32) {
        self.bounds_collapsed = Bounds::new(
            button_cx - button_radius as i32,
            button_cy - button_radius as i32,
            button_radius * 2,
            button_radius * 2,
        );
        self.set_expanded_position(self.window_x, self.window_y);
    }

    /// Moves the expanded minimap window and clamps its complete footprint.
    ///
    /// # Arguments
    ///
    /// * `x` - Requested left edge.
    /// * `y` - Requested top edge.
    pub fn set_expanded_position(&mut self, x: i32, y: i32) {
        let (x, y) = clamp_to_viewport(x, y, self.panel_w, self.expanded_window_height());
        self.window_x = x;
        self.window_y = y;
        self.recompute_layout();
    }

    /// Returns the complete height of the movable expanded window.
    fn expanded_window_height(&self) -> u32 {
        TITLE_BAR_H as u32 + ZOOM_ROW_H as u32 + self.panel_h
    }

    /// Returns the world-window size currently sampled into the viewport.
    fn current_sample_size(&self) -> usize {
        ZOOM_SAMPLE_SIZES[self.zoom_level] as usize
    }

    /// Creates a small labeled button used for minimap zoom controls.
    fn make_zoom_button(label: &str) -> RectButton {
        // TODO: Clean this up...
        if label == "+" {
            RectButton::new(
                Bounds::new(0, 0, ZOOM_BUTTON_W, ZOOM_BUTTON_H),
                Background::SolidColor(Color::RGBA(20, 20, 40, 200)),
            )
            .with_border(Border {
                color: Color::RGBA(120, 120, 140, 220),
                width: 1,
            })
            .with_label(label, 1)
            .with_label_offset(0, ZOOM_LABEL_OFFSET_Y)
        } else {
            RectButton::new(
                Bounds::new(0, 0, ZOOM_BUTTON_W, ZOOM_BUTTON_H),
                Background::SolidColor(Color::RGBA(20, 20, 40, 200)),
            )
            .with_border(Border {
                color: Color::RGBA(120, 120, 140, 220),
                width: 1,
            })
            .with_label(label, 1)
            .with_label_offset(ZOOM_LABEL_OFFSET_X, ZOOM_LABEL_OFFSET_Y)
        }
    }

    /// Creates the clickable clock display filling the remaining width to the right of `+` and `-`.
    fn make_clock_button(panel_w: u32) -> RectButton {
        let clock_w =
            panel_w.saturating_sub(ZOOM_BUTTON_W * 2 + ZOOM_BUTTON_GAP as u32 + CLOCK_GAP as u32);
        RectButton::new(
            Bounds::new(0, 0, clock_w, ZOOM_BUTTON_H),
            Background::SolidColor(Color::RGBA(20, 20, 40, 200)),
        )
        .with_border(Border {
            color: Color::RGBA(120, 120, 140, 220),
            width: 1,
        })
        .with_label("", 1)
    }

    /// Recomputes the minimap panel, zoom-button, clock, and window hit-test bounds.
    fn recompute_layout(&mut self) {
        self.title_bar
            .set_bar_bounds(self.window_x, self.window_y, self.panel_w);
        let zoom_y = self.window_y + TITLE_BAR_H + ZOOM_BUTTON_OFFSET_Y;
        let zoom_in_x = self.window_x;
        let zoom_out_x = zoom_in_x + ZOOM_BUTTON_W as i32 + ZOOM_BUTTON_GAP;
        let clock_x = zoom_out_x + ZOOM_BUTTON_W as i32 + CLOCK_GAP;

        self.zoom_in_button.set_position(zoom_in_x, zoom_y);
        self.zoom_out_button.set_position(zoom_out_x, zoom_y);
        self.clock_button.set_position(clock_x, zoom_y);

        self.panel_x = self.window_x;
        self.panel_y = self.window_y + TITLE_BAR_H + ZOOM_ROW_H;

        self.bounds_expanded = Bounds::new(
            self.window_x,
            self.window_y,
            self.panel_w,
            self.expanded_window_height(),
        );
    }

    /// Advances to the next zoomed-in sampling window, clamped at the closest level.
    fn zoom_in(&mut self) {
        if self.zoom_level > 0 {
            self.zoom_level -= 1;
        }
    }

    /// Advances to the next zoomed-out sampling window, clamped at the widest level.
    fn zoom_out(&mut self) {
        if self.zoom_level + 1 < ZOOM_SAMPLE_SIZES.len() {
            self.zoom_level += 1;
        }
    }

    /// Extract the viewport from the full-world xmap buffer and store it for
    /// the next render pass.
    ///
    /// This samples a square world window centered on the player position,
    /// clamped to world bounds, rescales it into the fixed
    /// [`MINIMAP_WIDGET_VIEW_SIZE`]² output buffer, and overlays the player
    /// marker.
    ///
    /// # Arguments
    ///
    /// * `xmap` - The 1024×1024×4 RGBA world buffer.
    /// * `center_x` - Player X in world-map coordinates.
    /// * `center_y` - Player Y in world-map coordinates.
    pub fn update_viewport(&mut self, xmap: &[u8], center_x: u16, center_y: u16) {
        self.last_center_x = center_x;
        self.last_center_y = center_y;
        // Always update the pixel buffer even when hidden, so the minimap
        // displays current data immediately when opened.
        let view = MINIMAP_WIDGET_VIEW_SIZE as usize;
        let sample = self.current_sample_size();
        let half = sample as i32 / 2;
        let mapx = (i32::from(center_x) - half).clamp(0, WORLD_SIZE as i32 - sample as i32);
        let mapy = (i32::from(center_y) - half).clamp(0, WORLD_SIZE as i32 - sample as i32);

        // C call convention: dd_show_map(xmap, mapy, mapx).
        // xo = mapy (column offset in global Y), yo = mapx (row offset in global X).
        let xo = mapy as usize;
        let yo = mapx as usize;

        for row in 0..view {
            let src_row = yo + ((row * sample) / view).min(sample.saturating_sub(1));
            for col in 0..view {
                let src_col = xo + ((col * sample) / view).min(sample.saturating_sub(1));
                if src_row >= WORLD_SIZE || src_col >= WORLD_SIZE {
                    continue;
                }
                let src = (src_row * WORLD_SIZE + src_col) * 4;
                let dst = (row * view + col) * 4;
                self.viewport_pixels[dst] = xmap[src];
                self.viewport_pixels[dst + 1] = xmap[src + 1];
                self.viewport_pixels[dst + 2] = xmap[src + 2];
                self.viewport_pixels[dst + 3] = xmap[src + 3];
            }
        }

        // The marker is drawn on the sampled viewport rather than baked into
        // the world buffer, so it never leaves stale dots behind (e.g. after a
        // teleport) and survives zoomed-out sampling.
        let marker_x = usize::from(center_x).wrapping_sub(mapx as usize);
        let marker_y = usize::from(center_y).wrapping_sub(mapy as usize);
        if marker_x < sample && marker_y < sample {
            for row in view_span(marker_x, sample, view) {
                for col in view_span(marker_y, sample, view) {
                    let dst = (row * view + col) * 4;
                    self.viewport_pixels[dst..dst + 4].copy_from_slice(&PLAYER_MARKER_RGBA);
                }
            }
        }

        self.viewport_dirty = true;
    }
}

impl Widget for MinimapWidget {
    /// Returns the bounding rectangle — expanded when the map is visible,
    /// or the button anchor bounds when hidden.
    fn bounds(&self) -> &Bounds {
        if self.visible {
            &self.bounds_expanded
        } else {
            &self.bounds_collapsed
        }
    }

    fn set_position(&mut self, x: i32, y: i32) {
        self.bounds_collapsed.x = x;
        self.bounds_collapsed.y = y;
        self.recompute_layout();
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if self.visible && self.title_bar.is_dragging() {
            let (response, drag_position) = self.title_bar.handle_event(event);
            if let Some((x, y)) = drag_position {
                self.set_expanded_position(x, y);
            }
            if response == EventResponse::Consumed {
                return EventResponse::Consumed;
            }
        }

        if let UiEvent::MouseMove { .. } = event {
            if self.visible {
                self.zoom_in_button.handle_event(event);
                self.zoom_out_button.handle_event(event);
                self.clock_button.handle_event(event);
            }
        }

        if let UiEvent::MouseClick { .. } = event {
            if self.visible {
                if self.zoom_in_button.handle_event(event) == EventResponse::Consumed {
                    self.zoom_in();
                    return EventResponse::Consumed;
                }
                if self.zoom_out_button.handle_event(event) == EventResponse::Consumed {
                    self.zoom_out();
                    return EventResponse::Consumed;
                }
                if self.clock_button.handle_event(event) == EventResponse::Consumed {
                    self.use_24h_clock = !self.use_24h_clock;
                    return EventResponse::Consumed;
                }
            }
        }

        if self.visible {
            let (response, drag_position) = self.title_bar.handle_event(event);
            if let Some((x, y)) = drag_position {
                self.set_expanded_position(x, y);
                return EventResponse::Consumed;
            }
            if response == EventResponse::Consumed {
                return EventResponse::Consumed;
            }

            if matches!(
                event,
                UiEvent::MouseDown { .. } | UiEvent::MouseClick { .. }
            ) {
                let (x, y) = match event {
                    UiEvent::MouseDown { x, y, .. } | UiEvent::MouseClick { x, y, .. } => (*x, *y),
                    _ => unreachable!(),
                };
                if self.bounds_expanded.contains_point(x, y) {
                    return EventResponse::Consumed;
                }
            }
        }

        EventResponse::Ignored
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        self.title_bar.render(ctx)?;

        let view = MINIMAP_WIDGET_VIEW_SIZE;
        let inset = PANEL_PADDING + PANEL_BORDER;

        // Panel background.
        ctx.canvas.set_draw_color(PANEL_BG);
        ctx.canvas.fill_rect(sdl2::rect::Rect::new(
            self.panel_x,
            self.panel_y,
            self.panel_w,
            self.panel_h,
        ))?;

        // Panel border.
        ctx.canvas.set_draw_color(PANEL_BORDER_COLOR);
        ctx.canvas.draw_rect(sdl2::rect::Rect::new(
            self.panel_x,
            self.panel_y,
            self.panel_w,
            self.panel_h,
        ))?;

        // Blit the minimap viewport pixels.
        if self.viewport_dirty {
            let map_x = self.panel_x + inset as i32;
            let map_y = self.panel_y + inset as i32;

            // Ensure we are in normal alpha-blend mode; prior render passes
            // (e.g. spell effects) may have left the canvas in Add or None.
            ctx.canvas.set_blend_mode(sdl2::render::BlendMode::BLEND);

            ctx.gfx.ensure_minimap_texture();
            if let Some(tex) = ctx.gfx.minimap_texture.as_mut() {
                let pitch = view as usize * 4;
                tex.update(None, &self.viewport_pixels, pitch)
                    .map_err(|e| e.to_string())?;
                ctx.canvas.copy(
                    tex,
                    None,
                    Some(sdl2::rect::Rect::new(map_x, map_y, view, view)),
                )?;
            }
        }

        self.zoom_in_button.render(ctx)?;
        self.zoom_out_button.render(ctx)?;
        self.clock_button
            .set_label(&current_local_time_label(self.use_24h_clock));
        self.clock_button.render(ctx)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::widget::MouseButton;

    fn click_in_bounds(bounds: Bounds) -> UiEvent {
        UiEvent::MouseClick {
            x: bounds.x + bounds.width as i32 / 2,
            y: bounds.y + bounds.height as i32 / 2,
            button: MouseButton::Left,
            modifiers: Default::default(),
        }
    }

    fn fill_gradient_region(
        xmap: &mut [u8],
        row_start: usize,
        row_end: usize,
        col_start: usize,
        col_end: usize,
    ) {
        for row in row_start..row_end {
            for col in col_start..col_end {
                let idx = (row * WORLD_SIZE + col) * 4;
                xmap[idx] = col as u8;
                xmap[idx + 1] = row as u8;
                xmap[idx + 2] = 0;
                xmap[idx + 3] = 255;
            }
        }
    }

    #[test]
    fn toggle_changes_visibility() {
        let mut w = MinimapWidget::new(100, 30, 14);
        assert!(!w.is_visible());
        w.toggle();
        assert!(w.is_visible());
        w.toggle();
        assert!(!w.is_visible());
    }

    #[test]
    fn bounds_differ_when_expanded() {
        let w_collapsed = MinimapWidget::new(100, 30, 14);
        let collapsed = *w_collapsed.bounds();

        let mut w_expanded = MinimapWidget::new(100, 30, 14);
        w_expanded.toggle();
        let expanded = *w_expanded.bounds();

        // Expanded bounds must be taller (includes the map panel).
        assert!(expanded.height > collapsed.height);
    }

    #[test]
    fn expanded_bounds_include_zoom_buttons() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();
        let expanded = *w.bounds();
        let zoom_in = *w.zoom_in_button.bounds();
        let zoom_out = *w.zoom_out_button.bounds();

        assert!(expanded.contains_point(
            zoom_in.x + zoom_in.width as i32 / 2,
            zoom_in.y + zoom_in.height as i32 / 2,
        ));
        assert!(expanded.contains_point(
            zoom_out.x + zoom_out.width as i32 / 2,
            zoom_out.y + zoom_out.height as i32 / 2,
        ));
    }

    #[test]
    fn expanded_bounds_exclude_button_anchor() {
        let mut w = MinimapWidget::new(930, 266, 14);
        w.set_expanded_position(0, 0);
        w.toggle();

        let button = w.bounds_collapsed;
        let expanded = *w.bounds();
        assert!(!expanded.contains_point(
            button.x + button.width as i32 / 2,
            button.y + button.height as i32 / 2,
        ));
    }

    #[test]
    fn update_viewport_updates_even_when_hidden() {
        let mut w = MinimapWidget::new(100, 30, 14);
        let xmap = vec![0u8; WORLD_SIZE * WORLD_SIZE * 4];
        w.update_viewport(&xmap, 512, 512);
        assert!(w.viewport_dirty);
    }

    #[test]
    fn update_viewport_sets_dirty_when_visible() {
        let mut w = MinimapWidget::new(100, 30, 14);
        w.toggle();
        let xmap = vec![42u8; WORLD_SIZE * WORLD_SIZE * 4];
        w.update_viewport(&xmap, 512, 512);
        assert!(w.viewport_dirty);
        // Spot-check that pixels were copied.
        assert_eq!(w.viewport_pixels[0], 42);
    }

    #[test]
    fn tile_color_skips_spr_empty_and_hidden_tiles() {
        let avg = |id: usize| {
            if id == SPR_EMPTY as usize {
                (0, 1, 2)
            } else {
                (10, 20, 30)
            }
        };

        // Border-band / off-world tile as sent by the server: SPR_EMPTY, not INVIS.
        let band = CMapTile {
            ba_sprite: SPR_EMPTY as i16,
            ..CMapTile::default()
        };
        assert_eq!(tile_color(&band, avg), None);

        let hidden = CMapTile {
            ba_sprite: 5,
            flags: INVIS,
            ..CMapTile::default()
        };
        assert_eq!(tile_color(&hidden, avg), None);

        assert_eq!(tile_color(&CMapTile::default(), avg), None);
    }

    #[test]
    fn tile_color_prefers_opaque_item_over_background() {
        let tile = CMapTile {
            ba_sprite: 5,
            obj1: 7,
            ..CMapTile::default()
        };
        let avg = |id: usize| if id == 7 { (1, 2, 3) } else { (10, 20, 30) };
        assert_eq!(tile_color(&tile, avg), Some((1, 2, 3)));

        let transparent_item = |id: usize| if id == 7 { (0, 0, 0) } else { (10, 20, 30) };
        assert_eq!(tile_color(&tile, transparent_item), Some((10, 20, 30)));
    }

    #[test]
    fn player_marker_visible_at_every_zoom_level() {
        let xmap = vec![0u8; WORLD_SIZE * WORLD_SIZE * 4];
        for zoom in 0..ZOOM_SAMPLE_SIZES.len() {
            // Several offsets so zoomed-out sampling skips some of them.
            for (cx, cy) in [(512, 512), (513, 514), (514, 515), (1, 1022)] {
                let mut w = MinimapWidget::new(100, 30, 14);
                w.zoom_level = zoom;
                w.update_viewport(&xmap, cx, cy);
                let white = w
                    .viewport_pixels
                    .chunks_exact(4)
                    .filter(|p| *p == PLAYER_MARKER_RGBA)
                    .count();
                assert!(white > 0, "no marker at zoom {zoom} for ({cx}, {cy})");
                assert!(white <= 4, "marker too large at zoom {zoom}");
            }
        }
    }

    #[test]
    fn click_outside_is_ignored() {
        let mut w = MinimapWidget::new(200, 30, 14);
        let click = UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: Default::default(),
        };
        assert_eq!(w.handle_event(&click), EventResponse::Ignored);
    }

    #[test]
    fn zoom_buttons_are_ignored_when_hidden() {
        let mut w = MinimapWidget::new(200, 30, 14);
        let click = click_in_bounds(*w.zoom_in_button.bounds());

        assert_eq!(w.handle_event(&click), EventResponse::Ignored);
        assert_eq!(w.current_sample_size(), 128);
    }

    #[test]
    fn zoom_buttons_change_sample_size_when_visible() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();

        let zoom_in = click_in_bounds(*w.zoom_in_button.bounds());
        let zoom_out = click_in_bounds(*w.zoom_out_button.bounds());

        assert_eq!(w.current_sample_size(), 128);
        assert_eq!(w.handle_event(&zoom_in), EventResponse::Consumed);
        assert_eq!(w.current_sample_size(), 96);
        assert_eq!(w.handle_event(&zoom_out), EventResponse::Consumed);
        assert_eq!(w.current_sample_size(), 128);
    }

    #[test]
    fn zoom_level_clamps_at_limits() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();

        let zoom_in = click_in_bounds(*w.zoom_in_button.bounds());
        let zoom_out = click_in_bounds(*w.zoom_out_button.bounds());

        for _ in 0..10 {
            assert_eq!(w.handle_event(&zoom_in), EventResponse::Consumed);
        }
        assert_eq!(w.current_sample_size(), 64);

        for _ in 0..10 {
            assert_eq!(w.handle_event(&zoom_out), EventResponse::Consumed);
        }
        assert_eq!(w.current_sample_size(), 192);
    }

    #[test]
    fn zoom_level_persists_across_toggle() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();
        let zoom_in = click_in_bounds(*w.zoom_in_button.bounds());

        assert_eq!(w.handle_event(&zoom_in), EventResponse::Consumed);
        assert_eq!(w.current_sample_size(), 96);

        w.toggle();
        w.toggle();

        assert_eq!(w.current_sample_size(), 96);
    }

    #[test]
    fn click_on_panel_is_consumed_when_visible() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();
        let click = UiEvent::MouseClick {
            x: w.panel_x + 10,
            y: w.panel_y + 10,
            button: MouseButton::Left,
            modifiers: Default::default(),
        };
        assert_eq!(w.handle_event(&click), EventResponse::Consumed);
    }

    #[test]
    fn dragging_expanded_window_does_not_move_toggle_button() {
        let mut w = MinimapWidget::new(930, 266, 14);
        w.toggle();
        let button_before = w.bounds_collapsed;
        let (window_x, window_y) = w.expanded_position();

        assert_eq!(
            w.handle_event(&UiEvent::MouseDown {
                x: window_x + 20,
                y: window_y + 5,
                button: MouseButton::Left,
                modifiers: Default::default(),
            }),
            EventResponse::Consumed
        );
        assert_eq!(
            w.handle_event(&UiEvent::MouseMove { x: 120, y: 90 }),
            EventResponse::Consumed
        );
        assert_ne!(w.expanded_position(), (window_x, window_y));
        assert_eq!(w.bounds_collapsed, button_before);
        assert_eq!(w.panel_x, w.window_x);
        assert_eq!(w.panel_y, w.window_y + TITLE_BAR_H + ZOOM_ROW_H);

        assert_eq!(
            w.handle_event(&UiEvent::MouseClick {
                x: 120,
                y: 90,
                button: MouseButton::Left,
                modifiers: Default::default(),
            }),
            EventResponse::Consumed
        );
        assert!(!w.title_bar.is_dragging());
    }

    #[test]
    fn expanded_position_clamps_complete_window_to_viewport() {
        let mut w = MinimapWidget::new(930, 266, 14);
        w.set_expanded_position(i32::MAX, i32::MAX);

        assert_eq!(
            w.expanded_position(),
            (
                crate::constants::TARGET_WIDTH_INT as i32 - w.panel_w as i32,
                crate::constants::TARGET_HEIGHT_INT as i32 - w.expanded_window_height() as i32,
            )
        );
    }

    #[test]
    fn zoomed_in_viewport_duplicates_source_pixels() {
        let mut w = MinimapWidget::new(100, 30, 14);
        w.toggle();
        let zoom_in = click_in_bounds(*w.zoom_in_button.bounds());
        let zoom_in_again = click_in_bounds(*w.zoom_in_button.bounds());
        assert_eq!(w.handle_event(&zoom_in), EventResponse::Consumed);
        assert_eq!(w.handle_event(&zoom_in_again), EventResponse::Consumed);
        assert_eq!(w.current_sample_size(), 64);

        let mut xmap = vec![0u8; WORLD_SIZE * WORLD_SIZE * 4];
        fill_gradient_region(&mut xmap, 96, 160, 160, 224);

        w.update_viewport(&xmap, 128, 192);

        assert_eq!(w.viewport_pixels[0], 160);
        assert_eq!(w.viewport_pixels[1], 96);
        assert_eq!(w.viewport_pixels[4], 160);
        assert_eq!(w.viewport_pixels[5], 96);
    }

    #[test]
    fn zoomed_out_viewport_clamps_to_world_edges() {
        let mut w = MinimapWidget::new(100, 30, 14);
        w.toggle();
        let zoom_out = click_in_bounds(*w.zoom_out_button.bounds());
        let zoom_out_again = click_in_bounds(*w.zoom_out_button.bounds());
        assert_eq!(w.handle_event(&zoom_out), EventResponse::Consumed);
        assert_eq!(w.handle_event(&zoom_out_again), EventResponse::Consumed);
        assert_eq!(w.current_sample_size(), 192);

        let mut xmap = vec![0u8; WORLD_SIZE * WORLD_SIZE * 4];
        fill_gradient_region(&mut xmap, 0, 192, 0, 192);

        w.update_viewport(&xmap, 10, 20);

        assert_eq!(w.viewport_pixels[0], 0);
        assert_eq!(w.viewport_pixels[1], 0);

        let last =
            ((MINIMAP_WIDGET_VIEW_SIZE as usize * MINIMAP_WIDGET_VIEW_SIZE as usize) - 1) * 4;
        assert_eq!(w.viewport_pixels[last], 190);
        assert_eq!(w.viewport_pixels[last + 1], 190);
    }

    #[test]
    fn format_local_time_supports_12h_and_24h() {
        assert_eq!(format_local_time(0, 5, false), "12:05 AM");
        assert_eq!(format_local_time(9, 30, false), "9:30 AM");
        assert_eq!(format_local_time(12, 0, false), "12:00 PM");
        assert_eq!(format_local_time(19, 45, false), "7:45 PM");
        assert_eq!(format_local_time(0, 5, true), "00:05");
        assert_eq!(format_local_time(19, 45, true), "19:45");
    }

    #[test]
    fn clock_button_sits_right_of_zoom_buttons_and_toggles_format() {
        let mut w = MinimapWidget::new(200, 30, 14);
        w.toggle();

        let expanded = *w.bounds();
        let zoom_out = *w.zoom_out_button.bounds();
        let clock = *w.clock_button.bounds();

        assert!(clock.x >= zoom_out.x + zoom_out.width as i32);
        assert_eq!(clock.y, zoom_out.y);
        assert_eq!(
            clock.x + clock.width as i32,
            expanded.x + expanded.width as i32
        );
        assert!(!w.use_24h_clock);

        let click = click_in_bounds(clock);
        assert_eq!(w.handle_event(&click), EventResponse::Consumed);
        assert!(w.use_24h_clock);

        assert_eq!(w.handle_event(&click), EventResponse::Consumed);
        assert!(!w.use_24h_clock);
    }
}
