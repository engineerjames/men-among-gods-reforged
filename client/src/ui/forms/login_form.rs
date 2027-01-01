//! Composite login form widget.
//!
//! Contains a server combo box, text inputs for username and password,
//! Login / Create-Account / Quit buttons, and optional status and error labels.  The owning scene reads pending [`LoginFormAction`]s via
//! [`LoginForm::take_login_actions`].

use std::time::Duration;

use sdl2::keyboard::Keycode;
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::checkbox::Checkbox;
use crate::ui::widgets::dropdown::Dropdown;
use crate::ui::widgets::text_input::TextInput;

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Panel dimensions.
const PANEL_W: u32 = 350;
const PANEL_H: u32 = 334 + REMEMBER_TOP_GAP as u32 + REMEMBER_H;

/// Height of the "Remember password" checkbox row.
const REMEMBER_H: u32 = 14;

/// Gap between the password field and the "Remember password" checkbox.
const REMEMBER_TOP_GAP: i32 = 4;

/// Label of the "Remember password" checkbox.
const REMEMBER_LABEL: &str = "Remember password";

/// Password-field hint shown when a remembered password will be used.
const SAVED_PASSWORD_HINT: &str = "(saved)";

/// Display size of the Discord invite QR code.
const QR_SIZE: u32 = 96;

/// Vertical space between the login buttons and Discord invite.
const DISCORD_TOP_GAP: i32 = 24;

/// Invitation shown immediately above the Discord QR code.
const DISCORD_LABEL: &str = "Join the conversation on Discord!";

/// Space between the Discord invitation label and QR code.
const DISCORD_LABEL_GAP: i32 = 4;

/// Discord invite shown below the QR code.
const DISCORD_INVITE: &str = "https://discord.gg/PdvduwGPnW";

/// Horizontal padding inside the panel.
const PAD_X: i32 = 20;

/// Full width of the server row and text input fields.
const INPUT_W: u32 = PANEL_W - (PAD_X as u32) * 2;

/// Wrap width of the error label, narrowed so text clears the pre-game
/// settings button drawn in the panel's lower-right corner.
const ERROR_W: u32 = INPUT_W - 20;

/// Height of each text input field.
const INPUT_H: u32 = 16;

/// Vertical gap between a label and the text input beneath it.
const LABEL_INPUT_GAP: i32 = 2;

/// Vertical gap between one field group (label+input) and the next.
const FIELD_GAP: i32 = 10;

/// Button height.
const BTN_H: u32 = 22;

/// Gap between buttons in the horizontal row.
const BTN_GAP: i32 = 6;

/// Bitmap font index used throughout the form.
const FONT: usize = 1;

/// Additional separation and bottom padding reserved when an error is shown.
const ERROR_PANEL_PADDING: u32 = 8;

/// Vertical space taken by the server label + combo box row.
const SERVER_ROW_H: u32 =
    font_cache::BITMAP_GLYPH_H + LABEL_INPUT_GAP as u32 + INPUT_H + FIELD_GAP as u32;

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// A side-effect produced by the login form for the owning scene to handle.
#[derive(Clone, Debug)]
pub enum LoginFormAction {
    /// User pressed Login (or hit Enter in one of the text fields).
    Login {
        /// Server IP / hostname entered by the user.
        ip: String,
        /// Account username.
        username: String,
        /// Account password (plain-text; the scene hashes before sending).
        password: String,
        /// Remembered password hash to send instead, when the password field
        /// is empty and one is saved for `username`.
        saved_hash: Option<String>,
        /// Whether to remember the password in the OS keyring on success.
        remember: bool,
    },
    /// User pressed the Create Account button.
    CreateAccount,
    /// User pressed the Reset Password button.
    ResetPassword,
    /// User pressed the Quit button.
    Quit,
    /// User activated the Discord invite QR code or link.
    OpenDiscord,
    /// Controller wants to open the on-screen keyboard for a text field.
    /// The `usize` is the text-field index (0 = username, 1 = password).
    OpenKeyboard(usize),
}

/// Cached OS keyring state for the last-checked account username.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownKeyringEntry {
    /// No keyring lookup has completed for this account yet, or the last
    /// lookup failed (e.g. access denied), so whether an entry exists is unknown.
    Unknown,
    /// Confirmed no password hash is stored in the OS keyring for this account.
    Absent,
    /// A password hash is stored in the OS keyring for this account.
    Present(String),
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// The login form panel containing all interactive elements.
pub struct LoginForm {
    bounds: Bounds,
    /// Server IP address / hostname selection.
    server_dropdown: Dropdown,
    /// Server host choices shown in the combo-box list.
    server_options: Vec<String>,
    /// Whether the server row is shown (only for `cargo run`).
    show_server: bool,
    /// Username input.
    username_input: TextInput,
    /// Password input (masked).
    password_input: TextInput,
    /// "Remember password" checkbox.
    remember_checkbox: Checkbox,
    /// Normalized username the OS keyring was last checked for.
    keyring_user: String,
    /// Cached OS keyring state for `keyring_user`.
    keyring_entry: KnownKeyringEntry,
    /// Login button.
    login_button: RectButton,
    /// Create-account button.
    create_button: RectButton,
    /// Reset-password button.
    reset_button: RectButton,
    /// Quit button.
    quit_button: RectButton,
    /// Clickable Discord invite text.
    discord_button: RectButton,
    /// Clickable bounds of the Discord QR code.
    discord_qr_bounds: Bounds,
    /// Lazily loaded QR-code texture.
    discord_qr_texture_id: Option<usize>,
    /// Whether loading the QR-code texture has already failed.
    discord_qr_load_failed: bool,
    /// Whether the mouse is over the QR code.
    discord_qr_hovered: bool,
    /// Index of the currently focused text field (0–1).
    focused_field: usize,
    /// Pending actions for the scene to drain.
    actions: Vec<LoginFormAction>,
    /// Whether to show the "Logging in..." status.
    show_submitting: bool,
    /// Optional error message text.
    error_text: Option<String>,
    /// Controller focus index into the focusable elements list, if any.
    /// Order: 0=server, 1=username, 2=password, 3=remember, 4=login,
    /// 5=create, 6=reset, 7=quit, 8=Discord.
    controller_focused: Option<usize>,
}

impl LoginForm {
    /// Creates a new login form, centered on screen.
    ///
    /// # Arguments
    ///
    /// * `server_ip` - Initial server IP / hostname value.
    /// * `server_options` - Server IP / hostname choices for the combo box.
    /// * `show_server` - Whether the server combo box is shown.
    /// * `username` - Initial username value (e.g. from saved preferences).
    ///
    /// # Returns
    ///
    /// A fully-initialised `LoginForm`.
    pub fn new(
        server_ip: &str,
        server_options: &[String],
        show_server: bool,
        username: &str,
    ) -> Self {
        let panel_x = (crate::constants::logical_width() as i32 - PANEL_W as i32) / 2;
        let panel_y = (crate::constants::logical_height() as i32 - PANEL_H as i32) / 2;

        let bounds = Bounds::new(panel_x, panel_y, PANEL_W, PANEL_H);

        let border_normal = Color::RGBA(100, 100, 140, 200);
        let border_focused = Color::RGBA(180, 180, 255, 255);

        // -- Text inputs --
        let mut cursor_y = panel_y + 30; // room for title

        let server_options = normalized_server_options(server_ip, server_options);

        // Server combo box
        let server_input_y = cursor_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let server_dropdown = Dropdown::new(
            Bounds::new(panel_x + PAD_X, server_input_y, INPUT_W, INPUT_H),
            server_options.clone(),
            0,
            FONT,
        );

        let btn_bg = Background::SolidColor(Color::RGBA(50, 50, 80, 200));
        let btn_border = Border {
            color: Color::RGBA(120, 120, 180, 200),
            width: 1,
        };
        cursor_y = server_input_y + INPUT_H as i32 + FIELD_GAP;

        // Username
        let user_input_y = cursor_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let mut username_input = TextInput::new(
            Bounds::new(panel_x + PAD_X, user_input_y, INPUT_W, INPUT_H),
            "",
            FONT,
            64,
            false,
            border_normal,
            border_focused,
        );
        username_input.set_value(username);
        username_input.set_focused(true);
        cursor_y = user_input_y + INPUT_H as i32 + FIELD_GAP;

        // Password
        let pw_input_y = cursor_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let password_input = TextInput::new(
            Bounds::new(panel_x + PAD_X, pw_input_y, INPUT_W, INPUT_H),
            "",
            FONT,
            64,
            true,
            border_normal,
            border_focused,
        );
        cursor_y = pw_input_y + INPUT_H as i32 + REMEMBER_TOP_GAP;

        let remember_checkbox = Checkbox::new(
            Bounds::new(
                panel_x + PAD_X,
                cursor_y,
                font_cache::text_width(REMEMBER_LABEL) + 16,
                REMEMBER_H,
            ),
            REMEMBER_LABEL,
            FONT,
        );
        cursor_y += REMEMBER_H as i32 + FIELD_GAP + 2;

        // Buttons - laid out horizontally, evenly
        let total_btn_w = 4 * 75 + 3 * BTN_GAP as u32;
        let btn_start_x = panel_x + (PANEL_W as i32 - total_btn_w as i32) / 2;

        let login_button = RectButton::new(Bounds::new(btn_start_x, cursor_y, 75, BTN_H), btn_bg)
            .with_border(btn_border)
            .with_label("Login", FONT);

        let create_button = RectButton::new(
            Bounds::new(btn_start_x + 75 + BTN_GAP, cursor_y, 75, BTN_H),
            btn_bg,
        )
        .with_border(btn_border)
        .with_label("New Acct", FONT);

        let reset_button = RectButton::new(
            Bounds::new(btn_start_x + 150 + BTN_GAP * 2, cursor_y, 75, BTN_H),
            btn_bg,
        )
        .with_border(btn_border)
        .with_label("Reset Pass", FONT);

        let quit_button = RectButton::new(
            Bounds::new(btn_start_x + 225 + BTN_GAP * 3, cursor_y, 75, BTN_H),
            Background::SolidColor(Color::RGBA(120, 30, 30, 220)),
        )
        .with_border(Border {
            color: Color::RGBA(200, 80, 80, 220),
            width: 1,
        })
        .with_label("Quit", FONT);

        let qr_x = panel_x + (PANEL_W as i32 - QR_SIZE as i32) / 2;
        let qr_y = cursor_y
            + BTN_H as i32
            + DISCORD_TOP_GAP
            + font_cache::BITMAP_GLYPH_H as i32
            + DISCORD_LABEL_GAP;
        let discord_qr_bounds = Bounds::new(qr_x, qr_y, QR_SIZE, QR_SIZE);
        let discord_link_w = font_cache::text_width(DISCORD_INVITE);
        let discord_button = RectButton::new(
            Bounds::new(
                panel_x + (PANEL_W as i32 - discord_link_w as i32) / 2,
                qr_y + QR_SIZE as i32 + 4,
                discord_link_w,
                14,
            ),
            Background::None,
        )
        .with_label(DISCORD_INVITE, FONT);

        let mut form = Self {
            bounds,
            server_dropdown,
            server_options,
            show_server,
            username_input,
            password_input,
            remember_checkbox,
            keyring_user: String::new(),
            keyring_entry: KnownKeyringEntry::Unknown,
            login_button,
            create_button,
            reset_button,
            quit_button,
            discord_button,
            discord_qr_bounds,
            discord_qr_texture_id: None,
            discord_qr_load_failed: false,
            discord_qr_hovered: false,
            focused_field: 0,
            actions: Vec::new(),
            show_submitting: false,
            error_text: None,
            controller_focused: None,
        };
        form.resize_for_error();
        form.login_button.set_enabled(form.can_login());
        form
    }

    /// Returns a reference to the current server-IP value.
    ///
    /// # Returns
    ///
    /// * Value returned by `server_ip`.
    pub fn server_ip(&self) -> &str {
        &self.server_options[self.server_dropdown.selected_index()]
    }

    /// Returns a reference to the current username value.
    ///
    /// # Returns
    ///
    /// * Value returned by `username`.
    pub fn username(&self) -> &str {
        self.username_input.value()
    }

    /// Returns a reference to the current password value.
    ///
    /// # Returns
    ///
    /// * Value returned by `password`.
    pub fn password(&self) -> &str {
        self.password_input.value()
    }

    /// Clears the password field (e.g. after a successful login so it is not
    /// kept for the session or sent for a different account).
    pub fn clear_password(&mut self) {
        self.password_input.clear();
    }

    /// Records the OS keyring lookup result for the current username.
    ///
    /// Ticks "Remember password" when a hash was found; otherwise leaves the
    /// checkbox as the player set it.
    ///
    /// # Arguments
    ///
    /// * `hash` - Hash loaded from the OS keyring, or `None` when confirmed absent.
    pub fn set_saved_password(&mut self, hash: Option<String>) {
        let entry = match hash {
            Some(hash) => KnownKeyringEntry::Present(hash),
            None => KnownKeyringEntry::Absent,
        };
        self.set_keyring_lookup(entry);
    }

    /// Records the OS keyring lookup result for the current username,
    /// preserving whether an absence was confirmed or caused by an error.
    ///
    /// Ticks "Remember password" when a hash was found; otherwise leaves the
    /// checkbox as the player set it.
    ///
    /// # Arguments
    ///
    /// * `entry` - Lookup state from the OS keyring.
    pub fn set_keyring_lookup(&mut self, entry: KnownKeyringEntry) {
        if matches!(entry, KnownKeyringEntry::Present(_)) {
            self.remember_checkbox.set_checked(true);
        }
        self.keyring_user = normalized_username(self.username());
        self.keyring_entry = entry;
    }

    /// Updates the cached OS keyring state for `username` without altering the
    /// "Remember password" checkbox (e.g. after a login thread persists or
    /// removes the credential).
    ///
    /// # Arguments
    ///
    /// * `username` - Account name whose keyring entry changed.
    /// * `entry` - Updated OS keyring state for `username`.
    pub fn record_keyring_entry(&mut self, username: &str, entry: KnownKeyringEntry) {
        self.keyring_user = normalized_username(username);
        self.keyring_entry = entry;
    }

    /// Returns the cached OS keyring state for `username`, or
    /// [`KnownKeyringEntry::Unknown`] if the keyring has not been checked for
    /// that account.
    ///
    /// # Arguments
    ///
    /// * `username` - Account name to look up in the cached keyring state.
    ///
    /// # Returns
    ///
    /// * Cached [`KnownKeyringEntry`] for `username`.
    pub fn known_keyring_entry(&self, username: &str) -> KnownKeyringEntry {
        let normalized = normalized_username(username);
        if normalized.is_empty() {
            return KnownKeyringEntry::Absent;
        }
        if normalized == self.keyring_user {
            self.keyring_entry.clone()
        } else {
            KnownKeyringEntry::Unknown
        }
    }

    /// Returns whether the OS keyring should be checked again: the player
    /// has left the username field after changing it to a different account.
    ///
    /// # Returns
    ///
    /// * `true` when [`Self::set_keyring_lookup`] should be called with a
    ///   fresh lookup for [`Self::username`].
    pub fn saved_password_stale(&self) -> bool {
        self.focused_field != 0 && normalized_username(self.username()) != self.keyring_user
    }

    /// Returns whether the OS keyring has not yet been checked for the
    /// currently entered username.
    ///
    /// Unlike [`Self::saved_password_stale`], this does not wait for the
    /// username field to lose focus, making it suitable when entering the
    /// login scene.
    ///
    /// # Returns
    ///
    /// * `true` when the keyring should be queried for [`Self::username`].
    pub fn needs_keyring_lookup(&self) -> bool {
        let current = normalized_username(self.username());
        !current.is_empty() && current != self.keyring_user
    }

    /// Returns the remembered hash to log in with: only when the password
    /// field is empty and the hash belongs to the entered username.
    ///
    /// # Returns
    ///
    /// * `Some(hash)` when the remembered password applies, otherwise `None`.
    pub fn saved_hash(&self) -> Option<String> {
        if !self.password().is_empty() || normalized_username(self.username()) != self.keyring_user
        {
            return None;
        }
        match &self.keyring_entry {
            KnownKeyringEntry::Present(hash) => Some(hash.clone()),
            KnownKeyringEntry::Absent | KnownKeyringEntry::Unknown => None,
        }
    }

    /// Returns whether the "Remember password" checkbox is ticked.
    ///
    /// # Returns
    ///
    /// * `true` when the password should be remembered on successful login.
    pub fn remember_password(&self) -> bool {
        self.remember_checkbox.is_checked()
    }

    /// Sets the "Logging in..." status indicator.
    ///
    /// # Arguments
    ///
    /// * `submitting` - `true` to show, `false` to hide.
    pub fn set_submitting(&mut self, submitting: bool) {
        self.show_submitting = submitting;
        if submitting {
            self.error_text = None;
            self.resize_for_error();
        }
    }

    /// Sets or clears the error message.
    ///
    /// # Arguments
    ///
    /// * `msg` - Error text, or `None` to clear.
    pub fn set_error(&mut self, msg: Option<String>) {
        self.error_text = msg;
        self.resize_for_error();
    }

    /// Resizes and recenters the panel to contain the current wrapped error.
    fn resize_for_error(&mut self) {
        let error_height = self
            .error_text
            .as_deref()
            .map(|error| font_cache::measure_wrapped_bitmap(error, ERROR_W).1)
            .unwrap_or(0);
        let hidden_server_h = if self.show_server { 0 } else { SERVER_ROW_H };
        self.bounds.height = PANEL_H - hidden_server_h
            + if error_height > 0 {
                error_height + ERROR_PANEL_PADDING
            } else {
                0
            };
        self.bounds.y =
            (crate::constants::logical_height() as i32 - self.bounds.height as i32) / 2;
    }

    /// Drains pending [`LoginFormAction`]s.
    ///
    /// # Returns
    ///
    /// A vector of actions produced since the last call.
    pub fn take_login_actions(&mut self) -> Vec<LoginFormAction> {
        std::mem::take(&mut self.actions)
    }

    /// Named clickable regions for the UI automation driver.
    ///
    /// # Returns
    ///
    /// * `(name, bounds)` pairs for every interactive element of the form.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        vec![
            ("server", *self.server_dropdown.bounds()),
            ("username", *self.username_input.bounds()),
            ("password", *self.password_input.bounds()),
            ("remember_password", *self.remember_checkbox.bounds()),
            ("login", *self.login_button.bounds()),
            ("new_account", *self.create_button.bounds()),
            ("reset_password", *self.reset_button.bounds()),
            ("quit", *self.quit_button.bounds()),
        ]
    }

    /// Returns whether a username and either a password or a remembered
    /// password for it are available.
    fn can_login(&self) -> bool {
        !self.username_input.value().trim().is_empty()
            && (!self.password_input.value().is_empty() || self.saved_hash().is_some())
    }

    /// Pushes a Login action with the current field values, unless the
    /// username or password is still empty.
    fn push_login_action(&mut self) {
        if !self.can_login() {
            return;
        }
        self.actions.push(LoginFormAction::Login {
            ip: self.server_ip().to_owned(),
            username: self.username_input.value().to_owned(),
            password: self.password_input.value().to_owned(),
            saved_hash: self.saved_hash(),
            remember: self.remember_password(),
        });
    }

    /// Advances the selected server option, wrapping at the end.
    fn cycle_server_option(&mut self) {
        let next = (self.server_dropdown.selected_index() + 1) % self.server_options.len();
        self.server_dropdown.set_selected(next);
    }

    /// Advances keyboard focus to the next text field (Tab cycling).
    fn cycle_focus_forward(&mut self) {
        self.focused_field = (self.focused_field + 1) % 2;
        self.apply_focus();
    }

    /// Moves keyboard focus to the previous text field (Shift+Tab).
    fn cycle_focus_backward(&mut self) {
        self.focused_field = if self.focused_field == 0 {
            1
        } else {
            self.focused_field - 1
        };
        self.apply_focus();
    }

    /// Synchronises `set_focused` on both text inputs based on
    /// `self.focused_field`.
    fn apply_focus(&mut self) {
        self.username_input.set_focused(self.focused_field == 0);
        self.password_input.set_focused(self.focused_field == 1);
    }

    /// Returns the text field index (0-1) that contains the given point, if any.
    fn field_index_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.username_input.bounds().contains_point(x, y) {
            Some(0)
        } else if self.password_input.bounds().contains_point(x, y) {
            Some(1)
        } else {
            None
        }
    }

    /// Total number of controller-focusable elements.
    /// 0=IP, 1=username, 2=password, 3=remember, 4=login, 5=create, 6=reset,
    /// 7=quit, 8=Discord.
    const FOCUSABLE_COUNT: usize = 9;

    /// Moves controller focus one step forward or backward, skipping the
    /// hidden server row.
    ///
    /// # Arguments
    ///
    /// * `forward` - `true` for next, `false` for previous.
    fn step_controller_focus(&mut self, forward: bool) {
        let n = Self::FOCUSABLE_COUNT;
        let step = |i: usize| {
            if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            }
        };
        let mut next = match self.controller_focused {
            None if forward => 0,
            None => n - 1,
            Some(i) => step(i),
        };
        if next == 0 && !self.show_server {
            next = step(next);
        }
        self.controller_focused = Some(next);
        self.apply_controller_focus();
    }

    /// Applies the controller focus highlight to the appropriate child widget.
    fn apply_controller_focus(&mut self) {
        let focused = self.controller_focused;
        self.server_dropdown.set_hovered(focused == Some(0));
        self.username_input.set_hovered(focused == Some(1));
        self.password_input.set_hovered(focused == Some(2));
        self.remember_checkbox.set_hovered(focused == Some(3));
        self.login_button.set_hovered(focused == Some(4));
        self.create_button.set_hovered(focused == Some(5));
        self.reset_button.set_hovered(focused == Some(6));
        self.quit_button.set_hovered(focused == Some(7));
        self.discord_button.set_hovered(focused == Some(8));
    }

    /// Injects a character into the currently focused text field.
    ///
    /// # Arguments
    ///
    /// * `ch` - The character to inject.
    pub fn inject_char(&mut self, ch: char) {
        match self.focused_field {
            0 => self.username_input.inject_char(ch),
            1 => self.password_input.inject_char(ch),
            _ => {}
        }
    }

    /// Injects a backspace into the currently focused text field.
    pub fn inject_backspace(&mut self) {
        match self.focused_field {
            0 => self.username_input.inject_backspace(),
            1 => self.password_input.inject_backspace(),
            _ => {}
        }
    }

    /// Sets the focused text field by index and opens it for editing.
    ///
    /// # Arguments
    ///
    /// * `field_index` - Text field index (0 = username, 1 = password).
    pub fn set_text_focus(&mut self, field_index: usize) {
        if field_index < 2 {
            self.focused_field = field_index;
            self.apply_focus();
        }
    }
}

impl Widget for LoginForm {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, _x: i32, _y: i32) {
        // Fixed layout — repositioning not supported.
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        // ── Controller navigation ────────────────────────────────────────
        match event {
            UiEvent::NavNext => {
                self.step_controller_focus(true);
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                self.step_controller_focus(false);
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                match self.controller_focused {
                    Some(0) => self.cycle_server_option(),
                    Some(i @ 1..=2) => {
                        // Text input — tell scene to open on-screen keyboard.
                        self.focused_field = i - 1;
                        self.apply_focus();
                        self.actions.push(LoginFormAction::OpenKeyboard(i - 1));
                    }
                    Some(3) => {
                        let checked = !self.remember_checkbox.is_checked();
                        self.remember_checkbox.set_checked(checked);
                    }
                    Some(4) => self.push_login_action(),
                    Some(5) => self.actions.push(LoginFormAction::CreateAccount),
                    Some(6) => self.actions.push(LoginFormAction::ResetPassword),
                    Some(7) => self.actions.push(LoginFormAction::Quit),
                    Some(8) => self.actions.push(LoginFormAction::OpenDiscord),
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            // Mouse movement clears controller focus.
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if let UiEvent::MouseMove { x, y } = event {
            self.discord_qr_hovered = self.discord_qr_bounds.contains_point(*x, *y);
        }

        if let UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            ..
        } = event
            && self.discord_qr_bounds.contains_point(*x, *y)
        {
            self.actions.push(LoginFormAction::OpenDiscord);
            return EventResponse::Consumed;
        }

        // Expanded combo box gets first chance at clicks so its option list
        // overlays the rest of the form cleanly.
        if self.show_server && self.server_dropdown.is_expanded() {
            let response = self.server_dropdown.handle_event(event);
            if response == EventResponse::Consumed || !self.server_dropdown.is_expanded() {
                return EventResponse::Consumed;
            }
        }

        // ── Tab / Enter key handling ──────────────────────────────────────
        if let UiEvent::KeyDown {
            keycode, modifiers, ..
        } = event
        {
            match *keycode {
                Keycode::Tab => {
                    if modifiers.shift {
                        self.cycle_focus_backward();
                    } else {
                        self.cycle_focus_forward();
                    }
                    return EventResponse::Consumed;
                }
                Keycode::Return | Keycode::KpEnter => {
                    self.push_login_action();
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        // ── Mouse click: detect which field was clicked for focus ─────────
        if let UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            ..
        } = event
            && let Some(idx) = self.field_index_at(*x, *y)
        {
            self.focused_field = idx;
            self.apply_focus();
        }

        // ── Forward to interactive children ──────────────────────────────
        // Buttons first (highest priority for clicks).
        let login_resp = self.login_button.handle_event(event);
        if login_resp == EventResponse::Consumed {
            self.push_login_action();
            return EventResponse::Consumed;
        }

        let create_resp = self.create_button.handle_event(event);
        if create_resp == EventResponse::Consumed {
            self.actions.push(LoginFormAction::CreateAccount);
            return EventResponse::Consumed;
        }

        let reset_resp = self.reset_button.handle_event(event);
        if reset_resp == EventResponse::Consumed {
            self.actions.push(LoginFormAction::ResetPassword);
            return EventResponse::Consumed;
        }

        let quit_resp = self.quit_button.handle_event(event);
        if quit_resp == EventResponse::Consumed {
            self.actions.push(LoginFormAction::Quit);
            return EventResponse::Consumed;
        }

        let discord_resp = self.discord_button.handle_event(event);
        if discord_resp == EventResponse::Consumed {
            self.actions.push(LoginFormAction::OpenDiscord);
            return EventResponse::Consumed;
        }

        if self.show_server && self.server_dropdown.handle_event(event) == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        if self.remember_checkbox.handle_event(event) == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Text inputs
        self.username_input.handle_event(event);
        self.password_input.handle_event(event);

        // Consume the event if it landed inside the panel so it does not
        // propagate to the background.
        if let UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. } = event
            && self.bounds.contains_point(*x, *y)
        {
            return EventResponse::Consumed;
        }

        // Text and key events are consumed when any field is focused.
        match event {
            UiEvent::TextInput { .. } | UiEvent::KeyDown { .. } => EventResponse::Consumed,
            _ => EventResponse::Ignored,
        }
    }

    fn update(&mut self, dt: Duration) {
        self.username_input.update(dt);
        self.password_input.update(dt);
        let hint = if self.saved_hash().is_some() {
            SAVED_PASSWORD_HINT
        } else {
            ""
        };
        self.password_input.set_placeholder(hint);
        self.login_button.set_enabled(self.can_login());
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        // ── Panel background ─────────────────────────────────────────────
        let panel_rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(Color::RGBA(15, 15, 30, 210));
        ctx.canvas.fill_rect(panel_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(100, 100, 160, 200));
        ctx.canvas.draw_rect(panel_rect)?;

        // ── Title ───────────────────────────────────────────────────────
        let title = "Men Among Gods - Reforged";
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

        let mut cursor_y = title_y + font_cache::BITMAP_GLYPH_H as i32 + 8;

        // ── Server field ─────────────────────────────────────────────────
        if self.show_server {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                "Server Address",
                self.bounds.x + PAD_X,
                cursor_y,
                font_cache::TextStyle::PLAIN,
            )?;
            cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
            self.server_dropdown
                .set_position(self.bounds.x + PAD_X, cursor_y);
            cursor_y += INPUT_H as i32 + FIELD_GAP;
        }

        // ── Username field ───────────────────────────────────────────────
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Username",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        self.username_input
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.username_input.render(ctx)?;
        cursor_y += INPUT_H as i32 + FIELD_GAP;

        // ── Password field ───────────────────────────────────────────────
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Password",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        self.password_input
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.password_input.render(ctx)?;
        cursor_y += INPUT_H as i32 + REMEMBER_TOP_GAP;

        self.remember_checkbox
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.remember_checkbox.render(ctx)?;
        cursor_y += REMEMBER_H as i32 + FIELD_GAP + 2;

        // ── Buttons ──────────────────────────────────────────────────────
        let total_btn_w: i32 = 4 * 75 + 3 * BTN_GAP;
        let btn_x = self.bounds.x + (self.bounds.width as i32 - total_btn_w) / 2;
        self.login_button.set_position(btn_x, cursor_y);
        self.create_button
            .set_position(btn_x + 75 + BTN_GAP, cursor_y);
        self.reset_button
            .set_position(btn_x + 150 + BTN_GAP * 2, cursor_y);
        self.quit_button
            .set_position(btn_x + 225 + BTN_GAP * 3, cursor_y);

        self.login_button.render(ctx)?;
        self.create_button.render(ctx)?;
        self.reset_button.render(ctx)?;
        self.quit_button.render(ctx)?;
        cursor_y += BTN_H as i32 + DISCORD_TOP_GAP;

        // ── Discord invite ──────────────────────────────────────────────
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            DISCORD_LABEL,
            self.bounds.x + self.bounds.width as i32 / 2,
            cursor_y,
            font_cache::TextStyle::centered(),
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + DISCORD_LABEL_GAP;

        let qr_x = self.bounds.x + (self.bounds.width as i32 - QR_SIZE as i32) / 2;
        self.discord_qr_bounds.x = qr_x;
        self.discord_qr_bounds.y = cursor_y;
        if self.discord_qr_texture_id.is_none() && !self.discord_qr_load_failed {
            let path = crate::filepaths::get_asset_directory()
                .join("gfx")
                .join("qr-code.png");
            match ctx.gfx.load_texture_from_path(&path) {
                Ok(texture_id) => self.discord_qr_texture_id = Some(texture_id),
                Err(error) => {
                    log::warn!("Failed to load Discord QR code {}: {error}", path.display());
                    self.discord_qr_load_failed = true;
                }
            }
        }
        if let Some(texture_id) = self.discord_qr_texture_id {
            let texture = ctx.gfx.get_texture(texture_id);
            ctx.canvas.copy(
                texture,
                None,
                Some(sdl2::rect::Rect::new(qr_x, cursor_y, QR_SIZE, QR_SIZE)),
            )?;
        }
        if self.discord_qr_hovered || self.controller_focused == Some(8) {
            ctx.canvas.set_draw_color(Color::RGB(180, 180, 255));
            ctx.canvas.draw_rect(sdl2::rect::Rect::new(
                qr_x - 1,
                cursor_y - 1,
                QR_SIZE + 2,
                QR_SIZE + 2,
            ))?;
        }
        cursor_y += QR_SIZE as i32 + 4;

        let link_w = font_cache::text_width(DISCORD_INVITE);
        self.discord_button.set_position(
            self.bounds.x + (self.bounds.width as i32 - link_w as i32) / 2,
            cursor_y,
        );
        self.discord_button.render(ctx)?;
        cursor_y += 18;

        // ── Status / error labels ────────────────────────────────────────
        if self.show_submitting {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                "Logging in...",
                self.bounds.x + PAD_X,
                cursor_y,
                font_cache::TextStyle::tinted(Color::RGB(180, 180, 255)),
            )?;
        }

        if let Some(ref err) = self.error_text {
            font_cache::draw_wrapped_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                err,
                self.bounds.x + PAD_X,
                cursor_y,
                ERROR_W,
                font_cache::TextStyle::tinted(Color::RGB(255, 80, 80)),
            )?;
        }

        if self.show_server {
            self.server_dropdown.render(ctx)?;
        }

        Ok(())
    }
}

/// Normalizes a username the way the API and keyring key it.
fn normalized_username(username: &str) -> String {
    username.trim().to_lowercase()
}

/// Builds the combo-box option list with the current server value first.
fn normalized_server_options(server_ip: &str, server_options: &[String]) -> Vec<String> {
    let mut options = Vec::new();
    let current = server_ip.trim();
    if !current.is_empty() {
        options.push(current.to_owned());
    }
    for option in server_options {
        let trimmed = option.trim();
        if !trimmed.is_empty() && !options.iter().any(|existing| existing == trimmed) {
            options.push(trimmed.to_owned());
        }
    }
    if options.is_empty() {
        options.push("127.0.0.1".to_owned());
    }
    options
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::KeyModifiers;

    fn make_form() -> LoginForm {
        LoginForm::new(
            "127.0.0.1",
            &["127.0.0.1".to_owned(), "menamonggods.ddns.net".to_owned()],
            true,
            "testuser",
        )
    }

    #[test]
    fn initial_values() {
        let form = make_form();
        assert_eq!(form.server_ip(), "127.0.0.1");
        assert_eq!(form.username(), "testuser");
        assert_eq!(form.password(), "");
    }

    #[test]
    fn tab_cycles_focus_forward() {
        let mut form = make_form();
        assert_eq!(form.focused_field, 0);
        form.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Tab,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(form.focused_field, 1);
        form.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Tab,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(form.focused_field, 0);
    }

    #[test]
    fn shift_tab_cycles_focus_backward() {
        let mut form = make_form();
        form.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Tab,
            modifiers: KeyModifiers {
                shift: true,
                ..Default::default()
            },
        });
        assert_eq!(form.focused_field, 1);
    }

    #[test]
    fn enter_pushes_login_action_only_with_username_and_password() {
        let mut form = make_form();
        let enter = UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        };
        form.handle_event(&enter);
        assert!(form.take_login_actions().is_empty());

        form.set_text_focus(1);
        form.inject_char('x');
        form.handle_event(&enter);
        let actions = form.take_login_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            LoginFormAction::Login { ip, username, .. } => {
                assert_eq!(ip, "127.0.0.1");
                assert_eq!(username, "testuser");
            }
            other => panic!("Expected Login, got {:?}", other),
        }
    }

    #[test]
    fn clicking_discord_qr_pushes_open_action() {
        let mut form = make_form();
        let qr = form.discord_qr_bounds;
        form.handle_event(&UiEvent::MouseClick {
            x: qr.x + 2,
            y: qr.y + 2,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });

        assert!(matches!(
            form.take_login_actions().as_slice(),
            [LoginFormAction::OpenDiscord]
        ));
    }

    #[test]
    fn saved_password_used_only_for_matching_username_and_empty_field() {
        let mut form = make_form();
        let enter = UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        };
        form.set_saved_password(Some("hash".to_owned()));
        assert!(form.remember_password());

        form.handle_event(&enter);
        assert!(matches!(
            form.take_login_actions().as_slice(),
            [LoginFormAction::Login { saved_hash: Some(h), remember: true, .. }] if h == "hash"
        ));

        // A typed password overrides the remembered one.
        form.set_text_focus(1);
        form.inject_char('x');
        assert_eq!(form.saved_hash(), None);
        form.inject_backspace();
        assert_eq!(form.saved_hash().as_deref(), Some("hash"));

        // Remembered hash never applies to a different account.
        form.set_text_focus(0);
        form.inject_char('2');
        assert_eq!(form.saved_hash(), None);
        form.handle_event(&enter);
        assert!(form.take_login_actions().is_empty());
    }

    #[test]
    fn keyring_rechecked_after_leaving_changed_username() {
        let mut form = make_form();
        form.set_saved_password(Some("hash_a".to_owned()));

        // Not while the player is still typing the username.
        form.set_text_focus(0);
        form.inject_char('2');
        assert!(!form.saved_password_stale());

        form.set_text_focus(1);
        assert!(form.saved_password_stale());
        // Second account has no entry; the checkbox keeps the player's choice.
        form.set_saved_password(None);
        assert!(!form.saved_password_stale());
        assert!(form.remember_password());
        assert_eq!(form.saved_hash(), None);

        // Switching back looks the first account up again.
        form.set_text_focus(0);
        form.inject_backspace();
        form.set_text_focus(1);
        assert!(form.saved_password_stale());
        form.set_saved_password(Some("hash_a".to_owned()));
        assert_eq!(form.saved_hash().as_deref(), Some("hash_a"));
    }

    #[test]
    fn keyring_cache_tracks_known_state_and_skips_redundant_lookup() {
        let mut form = make_form();
        assert!(form.needs_keyring_lookup());
        assert_eq!(
            form.known_keyring_entry("testuser"),
            KnownKeyringEntry::Unknown
        );
        assert_eq!(form.known_keyring_entry("   "), KnownKeyringEntry::Absent);

        // Recording a lookup for the current user satisfies scene-entry checks.
        form.set_keyring_lookup(KnownKeyringEntry::Present("hash_a".to_owned()));
        assert!(!form.needs_keyring_lookup());
        assert_eq!(
            form.known_keyring_entry(" TESTUSER "),
            KnownKeyringEntry::Present("hash_a".to_owned())
        );
        assert_eq!(
            form.known_keyring_entry("other"),
            KnownKeyringEntry::Unknown
        );

        // Recording a post-login removal updates cached state without touching checkbox.
        form.record_keyring_entry("testuser", KnownKeyringEntry::Absent);
        assert!(!form.needs_keyring_lookup());
        assert_eq!(
            form.known_keyring_entry("testuser"),
            KnownKeyringEntry::Absent
        );
        assert_eq!(form.saved_hash(), None);
        assert!(form.remember_password());

        // An unreadable keyring records the user as checked (no prompt loop)
        // while keeping the known entry Unknown so an uncheck can still delete.
        form.set_keyring_lookup(KnownKeyringEntry::Unknown);
        assert!(!form.needs_keyring_lookup());
        assert!(!form.saved_password_stale());
        assert_eq!(
            form.known_keyring_entry("testuser"),
            KnownKeyringEntry::Unknown
        );

        // Editing the username marks a lookup needed again on scene entry.
        form.set_text_focus(0);
        form.inject_char('2');
        assert!(form.needs_keyring_lookup());
    }

    #[test]
    fn controller_can_toggle_remember_password() {
        let mut form = make_form();
        form.controller_focused = Some(3);
        form.handle_event(&UiEvent::NavConfirm);
        assert!(form.remember_password());
    }

    #[test]
    fn controller_can_activate_discord_invite() {
        let mut form = make_form();
        form.controller_focused = Some(8);
        form.handle_event(&UiEvent::NavConfirm);

        assert!(matches!(
            form.take_login_actions().as_slice(),
            [LoginFormAction::OpenDiscord]
        ));
    }

    #[test]
    fn set_error_shown_and_cleared() {
        let mut form = make_form();
        let normal_y = form.bounds.y;
        form.set_error(Some("bad password".to_owned()));
        assert!(form.error_text.is_some());
        assert_eq!(
            form.bounds.height,
            PANEL_H + font_cache::BITMAP_GLYPH_H + ERROR_PANEL_PADDING
        );
        assert!(form.bounds.y < normal_y);

        form.set_error(None);
        assert!(form.error_text.is_none());
        assert_eq!(form.bounds.height, PANEL_H);
        assert_eq!(form.bounds.y, normal_y);
    }

    #[test]
    fn wrapped_error_expands_panel_for_every_line() {
        let mut form = make_form();
        let error = "This deliberately long login error wraps across multiple lines so the panel must reserve all of the rendered text height.";
        let expected_error_height = font_cache::measure_wrapped_bitmap(error, INPUT_W).1;
        assert!(expected_error_height > font_cache::BITMAP_GLYPH_H);

        form.set_error(Some(error.to_owned()));

        assert_eq!(
            form.bounds.height,
            PANEL_H + expected_error_height + ERROR_PANEL_PADDING
        );
        assert_eq!(
            form.bounds.y,
            (crate::constants::TARGET_HEIGHT_INT as i32 - form.bounds.height as i32) / 2
        );
    }

    #[test]
    fn set_submitting_clears_error() {
        let mut form = make_form();
        form.set_error(Some("oops".to_owned()));
        form.set_submitting(true);
        assert!(form.show_submitting);
        assert!(form.error_text.is_none());
    }

    #[test]
    fn server_combo_selection_updates_selected_server() {
        let mut form = make_form();
        let dropdown_bounds = *form.server_dropdown.bounds();
        form.handle_event(&UiEvent::MouseClick {
            x: dropdown_bounds.x + 2,
            y: dropdown_bounds.y + 2,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert!(form.server_dropdown.is_expanded());

        form.handle_event(&UiEvent::MouseClick {
            x: dropdown_bounds.x + 4,
            y: dropdown_bounds.y + dropdown_bounds.height as i32 + 16 + 2,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });

        assert_eq!(form.server_ip(), "menamonggods.ddns.net");
        assert!(!form.server_dropdown.is_expanded());
    }

    #[test]
    fn controller_confirm_cycles_server_selection() {
        let mut form = make_form();
        form.controller_focused = Some(0);

        form.handle_event(&UiEvent::NavConfirm);

        assert_eq!(form.server_ip(), "menamonggods.ddns.net");
    }

    #[test]
    fn hidden_server_row_shrinks_panel_and_is_skipped_by_controller() {
        let mut form = LoginForm::new("menamonggods.ddns.net", &[], false, "");
        assert_eq!(form.bounds.height, PANEL_H - SERVER_ROW_H);

        form.handle_event(&UiEvent::NavNext);
        assert_eq!(form.controller_focused, Some(1));
        form.handle_event(&UiEvent::NavPrev);
        assert_eq!(
            form.controller_focused,
            Some(LoginForm::FOCUSABLE_COUNT - 1)
        );
        assert_eq!(form.server_ip(), "menamonggods.ddns.net");
    }

    #[test]
    fn normalized_server_options_keeps_current_value_first() {
        let options = normalized_server_options(
            "custom.example.net",
            &["127.0.0.1".to_owned(), "custom.example.net".to_owned()],
        );

        assert_eq!(options[0], "custom.example.net");
        assert_eq!(options[1], "127.0.0.1");
        assert_eq!(options.len(), 2);
    }
}
