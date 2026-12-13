//! Composite character-selection form widget.
//!
//! Displays a scrollable list of the player's characters and action buttons
//! for creating a new character, continuing into the game, deleting a
//! character, or logging out.  The owning scene reads pending
//! [`CharacterSelectionFormAction`]s via
//! [`CharacterSelectionForm::take_actions`].

use std::time::Duration;

use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use crate::constants::{TARGET_HEIGHT_INT, TARGET_WIDTH_INT};
use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::scrollable_list::{ListItem, ScrollableList};

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Panel dimensions.
const PANEL_W: u32 = 360;
const PANEL_H: u32 = 464;

/// Horizontal padding inside the panel.
const PAD_X: i32 = 20;

/// Height of the scrollable character list (3 rows × 68 px).
const LIST_H: u32 = 204;

/// Width of action buttons.
const BTN_W: u32 = PANEL_W - (PAD_X as u32) * 2;

/// Button height.
const BTN_H: u32 = 22;

/// Gap between buttons.
const BTN_GAP: i32 = 6;

/// Extra gap before the destructive delete action.
const DELETE_BTN_GAP: i32 = 12;

/// Label of the create-character button.
const CREATE_BTN_LABEL: &str = "Create New Character";

/// Width of the create-character button (label plus 6px padding each side).
const CREATE_BTN_W: u32 =
    CREATE_BTN_LABEL.len() as u32 * font_cache::BITMAP_GLYPH_ADVANCE + 12;

/// Height of the create-character button.
const CREATE_BTN_H: u32 = 15;

/// Returns the top-left of the create button for a given "Characters" label row.
///
/// The button is right-aligned with the character list and vertically
/// centered on the label text.
///
/// # Arguments
///
/// * `panel_x` - Left edge of the panel.
/// * `label_y` - Top of the "Characters" label text.
///
/// # Returns
///
/// * `(x, y)` of the button's top-left corner.
fn create_button_pos(panel_x: i32, label_y: i32) -> (i32, i32) {
    (
        panel_x + PANEL_W as i32 - PAD_X - CREATE_BTN_W as i32,
        label_y + (font_cache::BITMAP_GLYPH_H as i32 - CREATE_BTN_H as i32) / 2,
    )
}

/// Bitmap font index.
const FONT: usize = 1;

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// A side-effect produced by the character selection form.
#[derive(Clone, Debug)]
pub enum CharacterSelectionFormAction {
    /// User wants to create a new character.
    CreateNew,
    /// User wants to play (enter the game with) the selected character.
    Play {
        /// Selected character ID.
        character_id: u64,
    },
    /// User wants to delete the selected character.
    DeleteCharacter {
        /// Character ID to delete.
        character_id: u64,
        /// Character name (for the confirmation dialog).
        character_name: String,
    },
    /// User wants to log out.
    LogOut,
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// The character selection form panel.
pub struct CharacterSelectionForm {
    bounds: Bounds,
    /// Scrollable character list.
    character_list: ScrollableList,
    /// "Play" button (enters the game with the selected character).
    play_button: RectButton,
    /// "Create New Character" button beside the "Characters" label.
    create_button: RectButton,
    /// "Log out" button.
    logout_button: RectButton,
    /// "Delete character" button.
    delete_button: RectButton,
    /// Pending actions for the scene to drain.
    actions: Vec<CharacterSelectionFormAction>,
    /// Optional error message.
    error_text: Option<String>,
    /// Status text (e.g. "Loading characters...").
    status_text: Option<String>,
    /// Username for display.
    username: Option<String>,
    /// Cached character names keyed by ID (for delete dialog).
    character_names: Vec<(u64, String)>,
    /// Controller focus index, if any.
    /// Slots 0..N = list rows, N..N+4 = play/logout/delete/create. Create
    /// sits above the list, so wrapping from delete to it follows screen order.
    controller_focused: Option<usize>,
}

impl Default for CharacterSelectionForm {
    fn default() -> Self {
        Self::new()
    }
}

impl CharacterSelectionForm {
    /// Creates a new character selection form centered on screen.
    ///
    /// # Returns
    ///
    /// A fully-initialised `CharacterSelectionForm`.
    pub fn new() -> Self {
        let panel_x = (TARGET_WIDTH_INT as i32 - PANEL_W as i32) / 2;
        let panel_y = (TARGET_HEIGHT_INT as i32 - PANEL_H as i32) / 2;

        let bounds = Bounds::new(panel_x, panel_y, PANEL_W, PANEL_H);

        let list_w = PANEL_W - (PAD_X as u32) * 2;

        // List starts after title + username + spacing
        let list_y = panel_y + 50;
        let character_list =
            ScrollableList::new(Bounds::new(panel_x + PAD_X, list_y, list_w, LIST_H));

        let btn_bg = Background::SolidColor(Color::RGBA(50, 50, 80, 200));
        let btn_border = Border {
            color: Color::RGBA(120, 120, 180, 200),
            width: 1,
        };
        let delete_bg = Background::SolidColor(Color::RGBA(80, 30, 30, 200));
        let delete_border = Border {
            color: Color::RGBA(200, 80, 80, 200),
            width: 1,
        };

        let play_bg = Background::SolidColor(Color::RGBA(30, 100, 40, 220));
        let play_border = Border {
            color: Color::RGBA(80, 200, 90, 220),
            width: 1,
        };

        let mut btn_y = list_y + LIST_H as i32 + 12;

        let play_button =
            RectButton::new(Bounds::new(panel_x + PAD_X, btn_y, BTN_W, BTN_H), play_bg)
                .with_border(play_border)
                .with_label("Play", FONT);
        btn_y += BTN_H as i32 + BTN_GAP;

        let (create_x, create_y) =
            create_button_pos(panel_x, list_y - font_cache::BITMAP_GLYPH_H as i32 - 4);
        let create_button = RectButton::new(
            Bounds::new(create_x, create_y, CREATE_BTN_W, CREATE_BTN_H),
            btn_bg,
        )
        .with_border(btn_border)
        .with_label(CREATE_BTN_LABEL, FONT);
        // The create button's old slot between Play and Log out is left empty.
        btn_y += BTN_H as i32 + BTN_GAP;

        let logout_button =
            RectButton::new(Bounds::new(panel_x + PAD_X, btn_y, BTN_W, BTN_H), btn_bg)
                .with_border(btn_border)
                .with_label("Log out", FONT);
        btn_y += BTN_H as i32 + DELETE_BTN_GAP;

        let delete_button =
            RectButton::new(Bounds::new(panel_x + PAD_X, btn_y, BTN_W, BTN_H), delete_bg)
                .with_border(delete_border)
                .with_label("Delete character", FONT);

        Self {
            bounds,
            character_list,
            create_button,
            play_button,
            logout_button,
            delete_button,
            actions: Vec::new(),
            error_text: None,
            status_text: None,
            username: None,
            character_names: Vec::new(),
            controller_focused: None,
        }
    }

    /// Sets the list of characters to display.
    ///
    /// # Arguments
    ///
    /// * `items` - Character list items.
    /// * `names` - Parallel list of `(id, name)` pairs for the delete dialog.
    pub fn set_characters(&mut self, items: Vec<ListItem>, names: Vec<(u64, String)>) {
        self.character_list.set_items(items);
        self.character_names = names;
    }

    /// Returns the currently selected character ID, if any.
    ///
    /// # Returns
    ///
    /// * `Some` value when `selected_character_id` produces one, otherwise `None`.
    pub fn selected_character_id(&self) -> Option<u64> {
        self.character_list.selected_id()
    }

    /// Sets the selected character by ID.
    ///
    /// # Arguments
    ///
    /// * `id` - Character ID to select, or `None` to clear.
    pub fn set_selected(&mut self, id: Option<u64>) {
        self.character_list.set_selected(id);
    }

    /// Removes a character from the list by ID.
    ///
    /// # Arguments
    ///
    /// * `id` - Character ID to remove.
    pub fn remove_character(&mut self, id: u64) {
        self.character_list.remove_item(id);
        self.character_names.retain(|(cid, _)| *cid != id);
    }

    /// Returns `true` if the character list is empty.
    ///
    /// # Returns
    ///
    /// * `true` when `is_empty` succeeds or the condition is met, otherwise `false`.
    pub fn is_empty(&self) -> bool {
        self.character_list.is_empty()
    }

    /// Sets the username to display.
    ///
    /// # Arguments
    ///
    /// * `username` - The username, or `None` to clear.
    pub fn set_username(&mut self, username: Option<String>) {
        self.username = username;
    }

    /// Sets or clears the status text.
    ///
    /// # Arguments
    ///
    /// * `text` - Status message, or `None` to clear.
    pub fn set_status(&mut self, text: Option<String>) {
        self.status_text = text;
    }

    /// Sets or clears the error message.
    ///
    /// # Arguments
    ///
    /// * `msg` - Error text, or `None` to clear.
    pub fn set_error(&mut self, msg: Option<String>) {
        self.error_text = msg;
        let extra = self.error_extra_height();
        self.bounds.height = PANEL_H + extra;
        self.bounds.y = (TARGET_HEIGHT_INT as i32 - self.bounds.height as i32) / 2;
    }

    /// Height of the wrapped error beyond the single line the layout already reserves.
    fn error_extra_height(&self) -> u32 {
        self.error_text
            .as_deref()
            .map(|e| font_cache::measure_wrapped_bitmap(e, BTN_W).1)
            .unwrap_or(0)
            .saturating_sub(font_cache::BITMAP_GLYPH_H)
    }

    /// Drains pending [`CharacterSelectionFormAction`]s.
    ///
    /// # Returns
    ///
    /// A vector of actions produced since the last call.
    pub fn take_actions(&mut self) -> Vec<CharacterSelectionFormAction> {
        std::mem::take(&mut self.actions)
    }

    /// Named clickable regions for the UI automation driver.
    ///
    /// `row0`..`row2` address the currently visible character rows.
    ///
    /// # Returns
    ///
    /// * `(name, bounds)` pairs for every interactive element of the form.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        const ROW_NAMES: [&str; 3] = ["row0", "row1", "row2"];
        let mut targets = vec![
            ("create", *self.create_button.bounds()),
            ("play", *self.play_button.bounds()),
            ("logout", *self.logout_button.bounds()),
            ("delete", *self.delete_button.bounds()),
        ];
        for (row, name) in ROW_NAMES.iter().enumerate() {
            if let Some(bounds) = self.character_list.row_bounds(row) {
                targets.push((name, bounds));
            }
        }
        targets
    }

    /// Looks up a character name by ID from the cached names.
    fn character_name_for_id(&self, id: u64) -> Option<&str> {
        self.character_names
            .iter()
            .find(|(cid, _)| *cid == id)
            .map(|(_, name)| name.as_str())
    }

    /// Number of buttons below the list.
    const BUTTON_COUNT: usize = 4;

    /// Total number of controller-focusable elements (list rows + buttons).
    fn focusable_count(&self) -> usize {
        self.character_list.item_count() + Self::BUTTON_COUNT
    }

    /// Applies controller focus highlights to the appropriate child widgets.
    fn apply_controller_focus(&mut self) {
        let focused = self.controller_focused;
        let list_len = self.character_list.item_count();

        // List cursor.
        if let Some(i) = focused {
            if i < list_len {
                self.character_list.set_controller_cursor(Some(i));
            } else {
                self.character_list.set_controller_cursor(None);
            }
        } else {
            self.character_list.set_controller_cursor(None);
        }

        // Buttons.
        self.play_button.set_hovered(focused == Some(list_len));
        self.logout_button
            .set_hovered(focused == Some(list_len + 1));
        self.delete_button
            .set_hovered(focused == Some(list_len + 2));
        self.create_button
            .set_hovered(focused == Some(list_len + 3));
    }
}

impl Widget for CharacterSelectionForm {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, _x: i32, _y: i32) {
        // Fixed layout — repositioning not supported.
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        // ── Controller navigation ────────────────────────────────────────
        let fc = self.focusable_count();
        match event {
            UiEvent::NavNext if fc > 0 => {
                self.controller_focused = Some(match self.controller_focused {
                    None => 0,
                    Some(i) => (i + 1) % fc,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev if fc > 0 => {
                self.controller_focused = Some(match self.controller_focused {
                    None => fc - 1,
                    Some(0) => fc - 1,
                    Some(i) => i - 1,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                let list_len = self.character_list.item_count();
                match self.controller_focused {
                    Some(i) if i < list_len => {
                        self.character_list.confirm_controller_cursor();
                    }
                    Some(i) if i == list_len => {
                        if let Some(id) = self.character_list.selected_id() {
                            self.actions
                                .push(CharacterSelectionFormAction::Play { character_id: id });
                        }
                    }
                    Some(i) if i == list_len + 1 => {
                        self.actions.push(CharacterSelectionFormAction::LogOut);
                    }
                    Some(i) if i == list_len + 2 => {
                        if let Some(id) = self.character_list.selected_id() {
                            let name = self.character_name_for_id(id).unwrap_or("").to_owned();
                            self.actions
                                .push(CharacterSelectionFormAction::DeleteCharacter {
                                    character_id: id,
                                    character_name: name,
                                });
                        }
                    }
                    Some(i) if i == list_len + 3 => {
                        self.actions.push(CharacterSelectionFormAction::CreateNew);
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        // Forward to character list.
        if self.character_list.handle_event(event) == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Forward to buttons.
        if self.create_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(CharacterSelectionFormAction::CreateNew);
            return EventResponse::Consumed;
        }
        if self.play_button.handle_event(event) == EventResponse::Consumed {
            if let Some(id) = self.character_list.selected_id() {
                self.actions
                    .push(CharacterSelectionFormAction::Play { character_id: id });
            }
            return EventResponse::Consumed;
        }
        if self.logout_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(CharacterSelectionFormAction::LogOut);
            return EventResponse::Consumed;
        }
        if self.delete_button.handle_event(event) == EventResponse::Consumed {
            if let Some(id) = self.character_list.selected_id() {
                let name = self.character_name_for_id(id).unwrap_or("").to_owned();
                self.actions
                    .push(CharacterSelectionFormAction::DeleteCharacter {
                        character_id: id,
                        character_name: name,
                    });
            }
            return EventResponse::Consumed;
        }

        // Consume if inside panel.
        if let UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. } = event
            && self.bounds.contains_point(*x, *y)
        {
            return EventResponse::Consumed;
        }

        EventResponse::Ignored
    }

    fn update(&mut self, dt: Duration) {
        self.character_list.update(dt);
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        // Panel background.
        let panel_rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(Color::RGBA(15, 15, 30, 210));
        ctx.canvas.fill_rect(panel_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(100, 100, 160, 200));
        ctx.canvas.draw_rect(panel_rect)?;

        // Title.
        let title = "Character Selection";
        let title_cx = self.bounds.x + self.bounds.width as i32 / 2;
        let title_y = self.bounds.y + 10;
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            title,
            title_cx,
            title_y,
            font_cache::TextStyle::centered(),
        )?;

        let mut cursor_y = title_y + font_cache::BITMAP_GLYPH_H as i32 + 6;

        // Username label.
        if let Some(ref username) = self.username {
            let label = format!("Logged in as: {username}");
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                &label,
                self.bounds.x + PAD_X,
                cursor_y,
                font_cache::TextStyle::PLAIN,
            )?;
            cursor_y += font_cache::BITMAP_GLYPH_H as i32 + 4;
        }

        // Error.
        if let Some(ref err) = self.error_text {
            let lines = font_cache::draw_wrapped_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                err,
                self.bounds.x + PAD_X,
                cursor_y,
                BTN_W,
                font_cache::TextStyle::tinted(Color::RGB(255, 80, 80)),
            )?;
            cursor_y += (lines.max(1) * font_cache::BITMAP_GLYPH_H) as i32 + 4;
        }

        // Status. Always reserve the line so layout doesn't jump when the
        // status text appears or disappears.
        if let Some(ref status) = self.status_text {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                status,
                self.bounds.x + PAD_X,
                cursor_y,
                font_cache::TextStyle::tinted(Color::RGB(180, 180, 255)),
            )?;
        }
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + 4;

        // "Characters" label.
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Characters",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        let (create_x, create_y) = create_button_pos(self.bounds.x, cursor_y);
        self.create_button.set_position(create_x, create_y);
        self.create_button.render(ctx)?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + 4;

        // Character list.
        self.character_list
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.character_list.render(ctx)?;
        cursor_y += LIST_H as i32 + 12;

        // Buttons.
        self.play_button
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.play_button.render(ctx)?;
        // Skip the slot the create button used to occupy.
        cursor_y += (BTN_H as i32 + BTN_GAP) * 2;

        self.logout_button
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.logout_button.render(ctx)?;
        cursor_y += BTN_H as i32 + DELETE_BTN_GAP;

        self.delete_button
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.delete_button.render(ctx)?;

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn make_form() -> CharacterSelectionForm {
        CharacterSelectionForm::new()
    }

    fn sample_items() -> (Vec<ListItem>, Vec<(u64, String)>) {
        let items = vec![
            ListItem {
                id: 1,
                label: "Hero (Mercenary)".into(),
                sprite_id: Some(5072),
                rank_index: None,
            },
            ListItem {
                id: 2,
                label: "Mage (Harakim)".into(),
                sprite_id: Some(4048),
                rank_index: None,
            },
        ];
        let names = vec![(1, "Hero".into()), (2, "Mage".into())];
        (items, names)
    }

    #[test]
    fn controller_focus_wraps_from_delete_to_create_then_first_row() {
        let mut form = make_form();
        let (items, names) = sample_items();
        form.set_characters(items, names);

        // 6 presses: row 0, row 1, play, logout, delete, then create.
        for _ in 0..6 {
            form.handle_event(&UiEvent::NavNext);
        }
        assert_eq!(form.controller_focused, Some(5));
        assert!(form.create_button.is_hovered());
        form.handle_event(&UiEvent::NavConfirm);
        assert!(matches!(
            form.take_actions().as_slice(),
            [CharacterSelectionFormAction::CreateNew]
        ));

        form.handle_event(&UiEvent::NavNext);
        assert_eq!(form.controller_focused, Some(0));
    }

    #[test]
    fn initially_empty() {
        let form = make_form();
        assert!(form.is_empty());
        assert!(form.selected_character_id().is_none());
    }

    #[test]
    fn set_characters_populates_list() {
        let mut form = make_form();
        let (items, names) = sample_items();
        form.set_characters(items, names);
        assert!(!form.is_empty());
    }

    #[test]
    fn remove_character_works() {
        let mut form = make_form();
        let (items, names) = sample_items();
        form.set_characters(items, names);
        form.remove_character(1);
        assert_eq!(form.character_names.len(), 1);
    }

    #[test]
    fn set_error_and_status() {
        let mut form = make_form();
        form.set_error(Some("fail".into()));
        assert!(form.error_text.is_some());
        form.set_status(Some("loading".into()));
        assert!(form.status_text.is_some());
        form.set_error(None);
        assert!(form.error_text.is_none());
    }
}
