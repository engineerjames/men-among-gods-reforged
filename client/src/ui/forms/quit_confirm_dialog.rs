//! Modal quit/disconnect confirmation dialog.
//!
//! Asks the player to confirm leaving the game and warns that leaving
//! outside a tavern angers the gods. Offers **Quit**/**Disconnect** and
//! **Cancel** buttons.  The owning widget or scene reads
//! pending [`QuitConfirmDialogAction`]s via
//! [`QuitConfirmDialog::take_actions`].

use sdl2::keyboard::Keycode;
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Dialog width in pixels.
const DIALOG_W: u32 = 300;

/// Dialog height in pixels (includes title bar).
const DIALOG_H: u32 = 130 + TITLE_BAR_H as u32;

/// Warning shown for every exit kind.
const TAVERN_WARNING: &str = "Leave only from a tavern! If you leave anywhere else, the gods will punish you. This could result in your player's death!";

/// Horizontal padding inside the dialog.
const PAD_X: i32 = 20;

/// Button height in pixels.
const BTN_H: u32 = 22;

/// Gap between the two buttons in pixels.
const BTN_GAP: i32 = 8;

/// Bitmap font index used throughout the dialog.
const FONT: usize = 1;

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// A side-effect produced by the quit-confirmation dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuitConfirmDialogAction {
    /// User confirmed they want to quit.
    Confirm,
    /// User cancelled and does not want to quit.
    Cancel,
}

/// Which way of leaving the game the dialog is confirming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    /// Exit the application.
    Quit,
    /// Return to character selection.
    Disconnect,
}

impl ExitKind {
    /// Returns `(title, confirm_label, question)` for this exit kind.
    fn texts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Quit => ("Quit?", "Quit", "Are you sure you want to quit?"),
            Self::Disconnect => (
                "Disconnect?",
                "Disconnect",
                "Are you sure you want to disconnect?",
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// Modal dialog that asks the user to confirm quitting the application.
pub struct QuitConfirmDialog {
    bounds: Bounds,
    /// Whether the dialog is currently visible.
    visible: bool,
    /// Non-movable title bar (close button only).
    title_bar: TitleBar,
    /// Confirm-quit button (red styling).
    confirm_button: RectButton,
    /// Cancel button (neutral styling).
    cancel_button: RectButton,
    /// Pending actions for the owner to drain.
    actions: Vec<QuitConfirmDialogAction>,
    /// Controller focus index: 0=confirm, 1=cancel.
    controller_focused: Option<usize>,
    /// Exit kind currently being confirmed.
    kind: ExitKind,
}

impl Default for QuitConfirmDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl QuitConfirmDialog {
    /// Creates a new, initially hidden quit-confirmation dialog centerd on
    /// screen.
    ///
    /// # Returns
    ///
    /// A fully-initialised `QuitConfirmDialog`.
    pub fn new() -> Self {
        let panel_x = (crate::constants::TARGET_WIDTH_INT - DIALOG_W) as i32 / 2;
        let panel_y = (crate::constants::TARGET_HEIGHT_INT - DIALOG_H) as i32 / 2;
        let bounds = Bounds::new(panel_x, panel_y, DIALOG_W, DIALOG_H);

        let confirm_bg = Background::SolidColor(Color::RGBA(80, 30, 30, 220));
        let confirm_border = Border {
            color: Color::RGBA(200, 80, 80, 220),
            width: 1,
        };

        let cancel_bg = Background::SolidColor(Color::RGBA(50, 50, 80, 200));
        let cancel_border = Border {
            color: Color::RGBA(120, 120, 180, 200),
            width: 1,
        };

        let btn_w = 120u32;
        let total_btn_w = btn_w * 2 + BTN_GAP as u32;
        let btn_x = panel_x + (DIALOG_W as i32 - total_btn_w as i32) / 2;
        let btn_y = panel_y + DIALOG_H as i32 - BTN_H as i32 - 14;

        let confirm_button = RectButton::new(Bounds::new(btn_x, btn_y, btn_w, BTN_H), confirm_bg)
            .with_border(confirm_border)
            .with_label("Quit", FONT);

        let cancel_button = RectButton::new(
            Bounds::new(btn_x + btn_w as i32 + BTN_GAP, btn_y, btn_w, BTN_H),
            cancel_bg,
        )
        .with_border(cancel_border)
        .with_label("Cancel", FONT);

        Self {
            bounds,
            visible: false,
            title_bar: TitleBar::new_static("Quit?", panel_x, panel_y, DIALOG_W),
            confirm_button,
            cancel_button,
            actions: Vec::new(),
            controller_focused: None,
            kind: ExitKind::Quit,
        }
    }

    /// Shows the dialog for the given exit kind.
    ///
    /// # Arguments
    ///
    /// * `kind` - Whether the player is quitting or disconnecting.
    pub fn show(&mut self, kind: ExitKind) {
        let (title, confirm_label, _) = kind.texts();
        self.kind = kind;
        self.title_bar = TitleBar::new_static(title, self.bounds.x, self.bounds.y, DIALOG_W);
        self.confirm_button.set_label(confirm_label);
        self.visible = true;
    }

    /// Returns the exit kind the dialog was last shown for.
    ///
    /// # Returns
    ///
    /// * The current [`ExitKind`].
    pub fn kind(&self) -> ExitKind {
        self.kind
    }

    /// Centers the dialog on the given parent bounds.
    ///
    /// # Arguments
    ///
    /// * `parent_bounds` - Bounds of the parent panel to center over.
    pub fn center_on(&mut self, parent_bounds: &Bounds) {
        let x = parent_bounds.x + (parent_bounds.width as i32 - self.bounds.width as i32) / 2;
        let y = parent_bounds.y + (parent_bounds.height as i32 - self.bounds.height as i32) / 2;
        let (cx, cy) = clamp_to_viewport(x, y, self.bounds.width, self.bounds.height);
        self.set_position(cx, cy);
    }

    /// Hides the dialog and clears any pending actions.
    pub fn hide(&mut self) {
        self.visible = false;
        self.actions.clear();
    }

    /// Returns `true` if the dialog is currently visible.
    ///
    /// # Returns
    ///
    /// * `true` when `is_visible` succeeds or the condition is met, otherwise `false`.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Drains pending [`QuitConfirmDialogAction`]s.
    ///
    /// # Returns
    ///
    /// A vector of actions produced since the last call.
    pub fn take_actions(&mut self) -> Vec<QuitConfirmDialogAction> {
        std::mem::take(&mut self.actions)
    }

    /// Total number of controller-focusable elements.
    const FOCUSABLE_COUNT: usize = 2;

    /// Applies controller focus highlights to the two buttons.
    fn apply_controller_focus(&mut self) {
        let focused = self.controller_focused;
        self.confirm_button.set_hovered(focused == Some(0));
        self.cancel_button.set_hovered(focused == Some(1));
    }
}

impl Widget for QuitConfirmDialog {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        let dx = x - self.bounds.x;
        let dy = y - self.bounds.y;
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);

        let confirm_bounds = self.confirm_button.bounds();
        self.confirm_button
            .set_position(confirm_bounds.x + dx, confirm_bounds.y + dy);

        let cancel_bounds = self.cancel_button.bounds();
        self.cancel_button
            .set_position(cancel_bounds.x + dx, cancel_bounds.y + dy);
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        // ── Controller navigation ────────────────────────────────────
        match event {
            UiEvent::NavNext => {
                self.controller_focused = Some(match self.controller_focused {
                    None => 0,
                    Some(i) => (i + 1) % Self::FOCUSABLE_COUNT,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                self.controller_focused = Some(match self.controller_focused {
                    None => Self::FOCUSABLE_COUNT - 1,
                    Some(0) => Self::FOCUSABLE_COUNT - 1,
                    Some(i) => i - 1,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                match self.controller_focused {
                    Some(0) => self.actions.push(QuitConfirmDialogAction::Confirm),
                    Some(1) => self.actions.push(QuitConfirmDialogAction::Cancel),
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                self.actions.push(QuitConfirmDialogAction::Cancel);
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        // Title bar close button acts as Cancel.
        let (tb_resp, _) = self.title_bar.handle_event(event);
        if self.title_bar.was_close_requested() {
            self.actions.push(QuitConfirmDialogAction::Cancel);
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Escape cancels the dialog.
        if let UiEvent::KeyDown { keycode, .. } = event {
            match *keycode {
                Keycode::Escape => {
                    self.actions.push(QuitConfirmDialogAction::Cancel);
                    return EventResponse::Consumed;
                }
                Keycode::Return | Keycode::KpEnter => {
                    self.actions.push(QuitConfirmDialogAction::Confirm);
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        if self.confirm_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(QuitConfirmDialogAction::Confirm);
            return EventResponse::Consumed;
        }

        if self.cancel_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(QuitConfirmDialogAction::Cancel);
            return EventResponse::Consumed;
        }

        // Consume all events while visible (modal behaviour).
        EventResponse::Consumed
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        // Dim overlay covering the whole viewport.
        let (w, h) = ctx.canvas.output_size()?;
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(Color::RGBA(0, 0, 0, 160));
        ctx.canvas.fill_rect(sdl2::rect::Rect::new(0, 0, w, h))?;

        // Dialog background.
        let dialog_rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_draw_color(Color::RGBA(20, 15, 25, 245));
        ctx.canvas.fill_rect(dialog_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(180, 80, 80, 220));
        ctx.canvas.draw_rect(dialog_rect)?;

        // Title bar.
        self.title_bar.render(ctx)?;

        // Confirmation message.
        let text_y = self.bounds.y + TITLE_BAR_H + 12;
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            self.kind.texts().2,
            self.bounds.x + PAD_X,
            text_y,
            font_cache::TextStyle::PLAIN,
        )?;
        font_cache::draw_wrapped_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            TAVERN_WARNING,
            self.bounds.x + PAD_X,
            text_y + 2 * font_cache::BITMAP_GLYPH_H as i32,
            DIALOG_W - 2 * PAD_X as u32,
            font_cache::TextStyle::PLAIN,
        )?;

        // Buttons.
        self.confirm_button.render(ctx)?;
        self.cancel_button.render(ctx)?;

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dialog() -> QuitConfirmDialog {
        QuitConfirmDialog::new()
    }

    #[test]
    fn initially_hidden() {
        let dialog = make_dialog();
        assert!(!dialog.is_visible());
    }

    #[test]
    fn show_makes_visible() {
        let mut dialog = make_dialog();
        dialog.show(ExitKind::Disconnect);
        assert!(dialog.is_visible());
        assert_eq!(dialog.kind(), ExitKind::Disconnect);
    }

    #[test]
    fn hide_makes_invisible() {
        let mut dialog = make_dialog();
        dialog.show(ExitKind::Quit);
        dialog.hide();
        assert!(!dialog.is_visible());
    }

    #[test]
    fn escape_key_pushes_cancel() {
        use crate::ui::KeyModifiers;
        let mut dialog = make_dialog();
        dialog.show(ExitKind::Quit);
        let resp = dialog.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Escape,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);
        let actions = dialog.take_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0], QuitConfirmDialogAction::Cancel);
    }

    #[test]
    fn enter_key_pushes_confirm() {
        use crate::ui::KeyModifiers;
        let mut dialog = make_dialog();
        dialog.show(ExitKind::Quit);
        let resp = dialog.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);
        let actions = dialog.take_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0], QuitConfirmDialogAction::Confirm);
    }

    #[test]
    fn hidden_dialog_ignores_key() {
        use crate::ui::KeyModifiers;
        let mut dialog = make_dialog();
        let resp = dialog.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
    }

    #[test]
    fn take_actions_drains_buffer() {
        use crate::ui::KeyModifiers;
        let mut dialog = make_dialog();
        dialog.show(ExitKind::Quit);
        dialog.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Escape,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(dialog.take_actions().len(), 1);
        // Second drain must be empty.
        assert!(dialog.take_actions().is_empty());
    }
}
