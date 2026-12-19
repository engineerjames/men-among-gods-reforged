//! Popup window for server announcements and shutdown/restart countdowns.
//!
//! Opens centered on the viewport when the server sends an
//! [`AnnouncementKind`] packet so it grabs the player's attention. It is
//! non-modal: the player can drag it by the title bar or dismiss it with the
//! close (X) or **OK** button. Countdowns tick down live from the
//! `seconds_remaining` the server reported.

use std::time::{Duration, Instant};

use mag_core::server_commands::AnnouncementKind;
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use super::settings_panel::consume_mouse_events_in_bounds;
use crate::font_cache::{self, BITMAP_GLYPH_H, TextStyle};
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};

/// Window width in logical pixels.
const WINDOW_W: u32 = 340;
/// Inner padding between the window edge and its contents.
const PAD: i32 = 10;
/// Vertical distance between consecutive text lines.
const LINE_H: i32 = BITMAP_GLYPH_H as i32 + 2;
/// OK button size.
const BTN_W: u32 = 80;
/// OK button height.
const BTN_H: u32 = 20;
/// Bitmap font (yellow) for the message body.
const BODY_FONT: usize = 1;
/// Bitmap font (red) for the countdown line.
const COUNTDOWN_FONT: usize = 0;
/// Window background (more opaque than HUD panels so it stands out).
const BG_COLOR: Color = Color::RGBA(20, 10, 10, 235);
/// Window border (red accent for urgency).
const BORDER_COLOR: Color = Color::RGBA(220, 90, 70, 230);

/// Centered, movable, closeable announcement popup.
pub struct AnnouncementWindow {
    bounds: Bounds,
    title_bar: TitleBar,
    ok_button: RectButton,
    kind: AnnouncementKind,
    /// Pre-wrapped message lines.
    lines: Vec<String>,
    /// When the announced shutdown/restart happens, for live countdowns.
    deadline: Option<Instant>,
    /// Set once the player dismisses the window.
    closed: bool,
}

impl AnnouncementWindow {
    /// Creates a window centered on the viewport.
    ///
    /// # Arguments
    ///
    /// * `kind` - Purpose of the announcement (sets the title and countdown text).
    /// * `seconds_remaining` - Countdown in seconds (`0` = none).
    /// * `message` - Operator text; non-ASCII is replaced for the bitmap font.
    ///
    /// # Returns
    ///
    /// * A visible `AnnouncementWindow`.
    pub fn new(kind: AnnouncementKind, seconds_remaining: u32, message: &str) -> Self {
        let has_countdown = matches!(kind, AnnouncementKind::Shutdown | AnnouncementKind::Restart);
        let deadline = has_countdown
            .then(|| Instant::now() + Duration::from_secs(u64::from(seconds_remaining)));
        let text_w = WINDOW_W - 2 * PAD as u32;
        let ascii: String = message
            .chars()
            .map(|c| {
                if c.is_ascii() && !c.is_ascii_control() || c == '\n' {
                    c
                } else {
                    '?'
                }
            })
            .collect();
        let lines: Vec<String> = ascii
            .split('\n')
            .flat_map(|paragraph| {
                let wrapped = font_cache::wrap_lines_bitmap(paragraph, text_w);
                if wrapped.is_empty() {
                    vec![String::new()]
                } else {
                    wrapped
                }
            })
            .collect();

        let countdown_rows = if has_countdown { 2 } else { 0 };
        let body_h = (lines.len() as i32 + countdown_rows) * LINE_H;
        let height = (TITLE_BAR_H + PAD + body_h + PAD + BTN_H as i32 + PAD) as u32;
        let (x, y) = clamp_to_viewport(
            (crate::constants::TARGET_WIDTH_INT as i32 - WINDOW_W as i32) / 2,
            (crate::constants::TARGET_HEIGHT_INT as i32 - height as i32) / 2,
            WINDOW_W,
            height,
        );
        let ok_button = RectButton::new(
            Bounds::new(
                x + (WINDOW_W - BTN_W) as i32 / 2,
                y + height as i32 - PAD - BTN_H as i32,
                BTN_W,
                BTN_H,
            ),
            Background::SolidColor(Color::RGBA(50, 50, 80, 220)),
        )
        .with_border(Border {
            color: Color::RGBA(120, 120, 180, 220),
            width: 1,
        })
        .with_label("OK", BODY_FONT);

        Self {
            bounds: Bounds::new(x, y, WINDOW_W, height),
            title_bar: TitleBar::new(title(kind), x, y, WINDOW_W),
            ok_button,
            kind,
            lines,
            deadline,
            closed: false,
        }
    }

    /// Returns whether the player dismissed the window.
    ///
    /// # Returns
    ///
    /// * `true` after the close or OK button was clicked.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Bounds of the OK button, exposed as the `announcement_ok` automation target.
    ///
    /// # Returns
    ///
    /// * The OK button's bounds in logical coordinates.
    pub fn ok_button_bounds(&self) -> Bounds {
        *self.ok_button.bounds()
    }

    /// Countdown line such as `Restarting in 4:59`, or `None` without a countdown.
    ///
    /// # Arguments
    ///
    /// * `now` - Current time.
    ///
    /// # Returns
    ///
    /// * The text to draw under the message, if any.
    fn countdown_text(&self, now: Instant) -> Option<String> {
        let remaining = self.deadline?.saturating_duration_since(now);
        let verb = if self.kind == AnnouncementKind::Restart {
            "Restarting"
        } else {
            "Shutting down"
        };
        let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
        Some(if secs == 0 {
            format!("{verb} now...")
        } else if secs >= 3600 {
            format!(
                "{verb} in {}:{:02}:{:02}",
                secs / 3600,
                secs % 3600 / 60,
                secs % 60
            )
        } else {
            format!("{verb} in {}:{:02}", secs / 60, secs % 60)
        })
    }
}

/// Window title for an announcement kind.
fn title(kind: AnnouncementKind) -> &'static str {
    match kind {
        AnnouncementKind::Notice => "Announcement",
        AnnouncementKind::Shutdown => "Server Shutdown",
        AnnouncementKind::Restart => "Server Restart",
        AnnouncementKind::Cancelled => "Shutdown Cancelled",
    }
}

impl Widget for AnnouncementWindow {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        let (x, y) = clamp_to_viewport(x, y, self.bounds.width, self.bounds.height);
        let (dx, dy) = (x - self.bounds.x, y - self.bounds.y);
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);
        let btn = *self.ok_button.bounds();
        self.ok_button.set_position(btn.x + dx, btn.y + dy);
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        let (response, drag) = self.title_bar.handle_event(event);
        if let Some((x, y)) = drag {
            self.set_position(x, y);
        }
        if self.title_bar.was_close_requested()
            || self.ok_button.handle_event(event) == EventResponse::Consumed
        {
            self.closed = true;
            return EventResponse::Consumed;
        }
        if response == EventResponse::Consumed {
            return EventResponse::Consumed;
        }
        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        let rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(BG_COLOR);
        ctx.canvas.fill_rect(rect)?;
        ctx.canvas.set_draw_color(BORDER_COLOR);
        ctx.canvas.draw_rect(rect)?;
        self.title_bar.render(ctx)?;

        let mut y = self.bounds.y + TITLE_BAR_H + PAD;
        for line in &self.lines {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                BODY_FONT,
                line,
                self.bounds.x + PAD,
                y,
                TextStyle::PLAIN,
            )?;
            y += LINE_H;
        }
        if let Some(text) = self.countdown_text(Instant::now()) {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                COUNTDOWN_FONT,
                &text,
                self.bounds.x + self.bounds.width as i32 / 2,
                y + LINE_H,
                TextStyle::centered(),
            )?;
        }
        self.ok_button.render(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::KeyModifiers;
    use crate::ui::widget::MouseButton;

    #[test]
    fn opens_centered_and_counts_down() {
        let window = AnnouncementWindow::new(AnnouncementKind::Restart, 90, "Patch day");
        let b = *window.bounds();
        assert_eq!(
            b.x + b.width as i32 / 2,
            crate::constants::TARGET_WIDTH_INT as i32 / 2
        );
        let start = window.deadline.unwrap() - Duration::from_secs(90);
        assert_eq!(window.countdown_text(start).unwrap(), "Restarting in 1:30");
        assert_eq!(
            window
                .countdown_text(start + Duration::from_secs(91))
                .unwrap(),
            "Restarting now..."
        );
        let notice = AnnouncementWindow::new(AnnouncementKind::Notice, 0, "hi");
        assert_eq!(notice.countdown_text(Instant::now()), None);
    }

    #[test]
    fn ok_button_closes_window() {
        let mut window = AnnouncementWindow::new(AnnouncementKind::Notice, 0, "a\nb caf\u{e9}");
        assert_eq!(window.lines, vec!["a", "b caf?"]);
        let btn = *window.ok_button.bounds();
        let response = window.handle_event(&UiEvent::MouseClick {
            x: btn.x + 1,
            y: btn.y + 1,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(response, EventResponse::Consumed);
        assert!(window.is_closed());
    }
}
