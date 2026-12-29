use std::{
    sync::mpsc::{self, TryRecvError},
    time::Duration,
};

use crate::{
    account_api, cert_trust,
    motd_feed::MotdFeed,
    preferences,
    scenes::scene::{Scene, SceneType},
    state::AppState,
    ui::{
        self, RenderContext,
        controller_nav::ControllerNavState,
        forms::{
            cert_dialog::{CertDialog, CertDialogAction},
            login_form::{KnownKeyringEntry, LoginForm, LoginFormAction},
            motd_panel::MotdPanel,
        },
        keymodifiers::KeyModifiers,
        widget::{UiEvent, Widget},
        widgets::on_screen_keyboard::{OnScreenKeyboard, OnScreenKeyboardAction},
    },
};
use sdl2::{controller::Button as Btn, event::Event, keyboard::Mod, render::Canvas, video::Window};

/// Payload returned by the background login thread on success.
struct LoginSuccess {
    /// Authenticated API JWT.
    token: String,
    /// Updated OS keyring state for the account when a write or delete
    /// succeeded, so `LoginForm` stays in sync without re-reading the keyring.
    keyring_update: Option<(String, KnownKeyringEntry)>,
}

/// OS keyring mutation needed after a successful login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyringSyncAction {
    /// The OS keyring already matches the desired state; skip accessing it.
    Noop,
    /// Store the new or changed password hash in the OS keyring.
    Save,
    /// Remove any stored password hash from the OS keyring.
    Delete,
}

/// Decides whether the OS keyring needs to be written or deleted after login.
///
/// Skipping redundant writes avoids extra OS authorization dialogs (especially
/// on macOS, where `keyring::Entry::set_password` performs both a Keychain read
/// and a modify).
///
/// # Arguments
/// * `remember` - Whether the player asked to remember the password.
/// * `password_hash` - Hash that just succeeded at login.
/// * `known_entry` - Cached OS keyring state for the account before login.
///
/// # Returns
/// * The [`KeyringSyncAction`] to perform.
fn plan_keyring_sync(
    remember: bool,
    password_hash: &str,
    known_entry: &KnownKeyringEntry,
) -> KeyringSyncAction {
    if remember {
        match known_entry {
            KnownKeyringEntry::Present(existing) if existing == password_hash => {
                KeyringSyncAction::Noop
            }
            KnownKeyringEntry::Present(_)
            | KnownKeyringEntry::Absent
            | KnownKeyringEntry::Unknown => KeyringSyncAction::Save,
        }
    } else {
        match known_entry {
            KnownKeyringEntry::Absent => KeyringSyncAction::Noop,
            KnownKeyringEntry::Present(_) | KnownKeyringEntry::Unknown => KeyringSyncAction::Delete,
        }
    }
}

/// Scene that presents the account login form.
///
/// Displays IP, username and password fields.
/// Login is performed on a background thread; the result is polled in `update`.
/// On success the scene transitions to `CharacterSelection`.
pub struct LoginScene {
    /// Login form panel with text inputs and buttons.
    login_form: LoginForm,
    /// Certificate-mismatch dialog (shown when server cert changes).
    cert_dialog: Option<CertDialog>,
    /// Queued scene transition from widget actions.
    pending_scene: Option<SceneType>,

    // -- Async login state (unchanged from the egui version) --
    is_submitting: bool,
    api_result_rx: Option<std::sync::mpsc::Receiver<Result<LoginSuccess, String>>>,
    login_thread: Option<std::thread::JoinHandle<()>>,

    // -- Mouse position for SDL-->UiEvent conversion --
    mouse_x: i32,
    mouse_y: i32,

    /// Rising-edge tracker for controller → nav events.
    controller_nav: ControllerNavState,
    /// On-screen keyboard for controller text input.
    keyboard: OnScreenKeyboard,
    /// Background fetcher for the API's message of the day.
    motd_feed: MotdFeed,
    /// [`cert_trust::trust_generation`] seen last; a change means a new
    /// certificate was trusted and a TOFU-failed MOTD fetch can be retried.
    trust_generation: u64,
    /// Last server option seen from `login_form`, so `app_state.api.base_url`
    /// is only overwritten when the user actually switches servers (preserving
    /// explicit `MAG_API_URL` / `MAG_BASE_URL` overrides at startup).
    last_selected_server_ip: String,
    /// Whether the user has switched the server dropdown since startup.
    server_ip_changed: bool,
    /// "Message of the Day" panel drawn right of the login form.
    motd_panel: MotdPanel,
}

impl Default for LoginScene {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginScene {
    /// Creates a new `LoginScene` with default field values and the configured server IP.
    ///
    /// The username field is pre-populated from the last successful login if one
    /// was previously saved.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new`.
    pub fn new() -> Self {
        let login_form = LoginForm::new(
            &crate::hosts::get_server_ip(),
            &crate::hosts::server_ip_options(),
            crate::hosts::is_cargo_run(),
            &preferences::load_last_username().unwrap_or_default(),
        );

        let initial_server_ip = login_form.server_ip().to_owned();
        let mut scene = Self {
            login_form,
            cert_dialog: None,
            pending_scene: None,
            is_submitting: false,
            api_result_rx: None,
            login_thread: None,
            mouse_x: 0,
            mouse_y: 0,
            controller_nav: ControllerNavState::new(),
            keyboard: OnScreenKeyboard::new(),
            motd_feed: MotdFeed::new(),
            trust_generation: cert_trust::trust_generation(),
            last_selected_server_ip: initial_server_ip,
            server_ip_changed: false,
            motd_panel: MotdPanel::new(),
        };
        scene.refresh_saved_password();
        scene
    }

    /// Reloads the remembered password for the entered username from the OS
    /// keyring into the form.
    fn refresh_saved_password(&mut self) {
        let entry = match preferences::lookup_password_hash(self.login_form.username()) {
            preferences::PasswordHashLookup::Found(hash) => KnownKeyringEntry::Present(hash),
            preferences::PasswordHashLookup::NotFound => KnownKeyringEntry::Absent,
            preferences::PasswordHashLookup::Unavailable => KnownKeyringEntry::Unknown,
        };
        self.login_form.set_keyring_lookup(entry);
    }

    /// Starts an asynchronous login request using the current form values.
    ///
    /// Hashing, the API call, and any needed OS keyring update all run on a
    /// background thread since each may block.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state used to persist API session fields.
    /// * `api_base_url` - Resolved API base URL for the request.
    /// * `username` - Account username.
    /// * `password` - Account password (plain-text; hashed before sending).
    /// * `saved_hash` - Remembered password hash to send instead of hashing
    ///   `password`.
    /// * `remember` - Store the hash in the OS keyring on success (`true`) or
    ///   remove any stored one (`false`).
    fn begin_login_request(
        &mut self,
        app_state: &mut AppState<'_>,
        api_base_url: String,
        username: String,
        password: String,
        saved_hash: Option<String>,
        remember: bool,
    ) {
        let (sender, receiver) = mpsc::channel::<Result<LoginSuccess, String>>();

        self.login_form.set_error(None);
        self.is_submitting = true;
        self.login_form.set_submitting(true);
        self.api_result_rx = Some(receiver);

        let base_url = api_base_url;
        let known_entry = self.login_form.known_keyring_entry(&username);

        app_state.api.base_url = base_url.clone();
        app_state.api.username = Some(username.clone());

        self.login_thread = Some(std::thread::spawn(move || {
            let result = saved_hash
                .map_or_else(|| account_api::hash_password(&username, &password), Ok)
                .and_then(|hash| {
                    let token = account_api::login(&base_url, &username, &hash)?;
                    let keyring_update = match plan_keyring_sync(remember, &hash, &known_entry) {
                        KeyringSyncAction::Noop => None,
                        KeyringSyncAction::Save => {
                            match preferences::save_password_hash(&username, &hash) {
                                Ok(()) => {
                                    Some((username.clone(), KnownKeyringEntry::Present(hash)))
                                }
                                Err(err) => {
                                    log::warn!("{err}");
                                    None
                                }
                            }
                        }
                        KeyringSyncAction::Delete => {
                            match preferences::delete_password_hash(&username) {
                                Ok(()) => Some((username.clone(), KnownKeyringEntry::Absent)),
                                Err(err) => {
                                    log::warn!("{err}");
                                    None
                                }
                            }
                        }
                    };
                    Ok(LoginSuccess {
                        token,
                        keyring_update,
                    })
                });
            if let Err(error) = sender.send(result) {
                log::error!("Failed to send login result: {}", error);
            }
        }));
    }

    /// Processes a [`LoginFormAction::Login`] — validates input, resolves the
    /// API base URL and fires the async request.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    /// * `ip` - Server IP / hostname from the form.
    /// * `username` - Username from the form.
    /// * `password` - Password from the form.
    /// * `saved_hash` - Remembered password hash to use instead, if any.
    /// * `remember` - Whether to remember the password on success.
    fn handle_login_action(
        &mut self,
        app_state: &mut AppState<'_>,
        ip: String,
        username: String,
        password: String,
        saved_hash: Option<String>,
        remember: bool,
    ) {
        log::info!("Login clicked: ip={}, username={}", ip, username);

        let entered_host = ip.trim();
        if entered_host.is_empty() {
            self.login_form
                .set_error(Some("Please enter an IP address or hostname".to_owned()));
            return;
        }

        let api_base_url = if !self.server_ip_changed
            && entered_host == self.last_selected_server_ip
            && !app_state.api.base_url.trim().is_empty()
        {
            app_state.api.base_url.clone()
        } else {
            match crate::hosts::build_api_base_url(entered_host) {
                Some(url) => url,
                None => {
                    self.login_form.set_error(Some(
                        "Server URL must use https:// (TLS required)".to_owned(),
                    ));
                    return;
                }
            }
        };

        self.begin_login_request(
            app_state,
            api_base_url,
            username,
            password,
            saved_hash,
            remember,
        );
    }
}

impl Scene for LoginScene {
    fn main_panel_bounds(&self) -> Option<crate::ui::widget::Bounds> {
        Some(*self.login_form.bounds())
    }

    fn automation_targets(&self) -> Vec<(&'static str, crate::ui::widget::Bounds)> {
        let mut targets = self.login_form.automation_targets();
        if self.motd_panel.is_visible() {
            targets.push(("motd", *self.motd_panel.bounds()));
        }
        targets
    }

    fn on_enter(&mut self, app_state: &mut AppState<'_>) {
        if self.login_form.needs_keyring_lookup() {
            self.refresh_saved_password();
        }
        self.motd_feed.refresh();
        if app_state.api.take_session_expired() {
            self.login_form.set_error(Some(
                "Your session expired. Please sign in again.".to_owned(),
            ));
        }
    }

    fn on_exit(&mut self, _app_state: &mut AppState<'_>) {
        self.login_form.set_error(None);
    }

    fn handle_event(&mut self, app_state: &mut AppState<'_>, event: &Event) -> Option<SceneType> {
        // Track mouse position for the SDL-->UiEvent conversion.
        if let Event::MouseMotion { x, y, .. } = event {
            self.mouse_x = *x;
            self.mouse_y = *y;
        }

        let modifiers =
            KeyModifiers::from_sdl2(Mod::from_bits_truncate(sdl2::keyboard::Mod::empty().bits()));

        // When the on-screen keyboard is visible, intercept raw SDL
        // controller buttons for keyboard-specific actions before the
        // rising-edge nav tracker sees them.
        if self.keyboard.is_visible()
            && let Event::ControllerButtonDown { button, .. } = event
        {
            match button {
                Btn::X => {
                    self.keyboard.handle_event(&UiEvent::KeyboardToggleShift);
                    return self.pending_scene.take();
                }
                Btn::Start => {
                    self.keyboard.handle_event(&UiEvent::KeyboardDismiss);
                    // Process dismiss action immediately.
                    for kb_action in self.keyboard.take_actions() {
                        if let OnScreenKeyboardAction::Dismiss = kb_action {
                            self.keyboard.hide();
                        }
                    }
                    return self.pending_scene.take();
                }
                Btn::DPadUp => {
                    self.keyboard.handle_event(&UiEvent::KeyboardRowUp);
                    return self.pending_scene.take();
                }
                Btn::DPadDown => {
                    self.keyboard.handle_event(&UiEvent::KeyboardRowDown);
                    return self.pending_scene.take();
                }
                _ => {} // A, B, DPadLeft, DPadRight fall through to nav
            }
        }

        // Controller → nav event (rising-edge gated for axes).
        if let Some(nav_event) = self.controller_nav.process_event(event) {
            if self.keyboard.is_visible() {
                // Route nav events to the keyboard while it is open.
                self.keyboard.handle_event(&nav_event);
                for kb_action in self.keyboard.take_actions() {
                    match kb_action {
                        OnScreenKeyboardAction::TypeChar(ch) => {
                            self.login_form.inject_char(ch);
                        }
                        OnScreenKeyboardAction::Backspace => {
                            self.login_form.inject_backspace();
                        }
                        OnScreenKeyboardAction::Dismiss | OnScreenKeyboardAction::Submit => {
                            self.keyboard.hide();
                        }
                    }
                }
            } else if self.cert_dialog.is_some() {
                let dialog = self.cert_dialog.as_mut().unwrap();
                dialog.handle_event(&nav_event);
            } else {
                self.login_form.handle_event(&nav_event);
            }
        }

        // Build UiEvent from the raw SDL event.
        if let Some(ui_event) = ui::sdl_to_ui_event(event, self.mouse_x, self.mouse_y, modifiers) {
            // Certificate dialog blocks all input to the form behind it.
            if self.cert_dialog.is_some() {
                let dialog = self.cert_dialog.as_mut().unwrap();
                dialog.handle_event(&ui_event);
                let actions = dialog.take_cert_actions();

                // Collect data we need before dropping the borrow.
                let mut accept_data: Option<(String, String)> = None;
                let mut reject = false;

                for action in actions {
                    match action {
                        CertDialogAction::Accept => {
                            let d = self.cert_dialog.as_ref().unwrap();
                            accept_data = Some((d.host.clone(), d.received_fp.clone()));
                        }
                        CertDialogAction::Reject => {
                            reject = true;
                        }
                    }
                }

                if let Some((host, fp)) = accept_data {
                    self.cert_dialog = None;
                    match cert_trust::trust_fingerprint(&host, &fp) {
                        Ok(()) => {
                            let retry_url = app_state.api.base_url.clone();
                            if retry_url.trim().is_empty() {
                                self.login_form.set_error(Some(
                                    "Accepted new certificate. Click Login again.".to_owned(),
                                ));
                            } else {
                                let username = self.login_form.username().to_owned();
                                let password = self.login_form.password().to_owned();
                                let saved_hash = self.login_form.saved_hash();
                                let remember = self.login_form.remember_password();
                                self.begin_login_request(
                                    app_state, retry_url, username, password, saved_hash, remember,
                                );
                            }
                        }
                        Err(err) => {
                            self.login_form
                                .set_error(Some(format!("Failed to update known hosts: {err}")));
                        }
                    }
                } else if reject {
                    self.cert_dialog = None;
                }

                return self.pending_scene.take();
            }

            // ── Normal (no dialog) ──────────────────────────────────────
            if !self.motd_panel.handle_event(&ui_event) {
                self.login_form.handle_event(&ui_event);
            }
        }

        // Drain form actions unconditionally — controller nav events bypass
        // the sdl_to_ui_event block so actions must be processed regardless.
        for action in self.login_form.take_login_actions() {
            match action {
                LoginFormAction::Login {
                    ip,
                    username,
                    password,
                    saved_hash,
                    remember,
                } => {
                    self.handle_login_action(
                        app_state, ip, username, password, saved_hash, remember,
                    );
                }
                LoginFormAction::CreateAccount => {
                    log::info!("Create new account clicked");
                    let ip = self.login_form.server_ip().to_owned();
                    if (self.server_ip_changed || app_state.api.base_url.trim().is_empty())
                        && let Some(base_url) = crate::hosts::build_api_base_url(&ip)
                    {
                        app_state.api.base_url = base_url;
                    }
                    return Some(SceneType::NewAccount);
                }
                LoginFormAction::ResetPassword => {
                    log::info!("Reset password clicked");
                    return Some(SceneType::RequestReset);
                }
                LoginFormAction::Quit => {
                    return Some(SceneType::Exit);
                }
                LoginFormAction::OpenDiscord => {
                    crate::platform::open_url("https://discord.gg/PdvduwGPnW");
                }
                LoginFormAction::OpenKeyboard(field_idx) => {
                    self.login_form.set_text_focus(field_idx);
                    self.keyboard.show();
                }
            }
        }

        self.pending_scene.take()
    }

    fn update(&mut self, app_state: &mut AppState<'_>, dt: Duration) -> Option<SceneType> {
        // Animate background and form.
        app_state.panning_background.update(dt);
        if self.login_form.saved_password_stale() {
            self.refresh_saved_password();
        }
        self.login_form.update(dt);
        // Keep the API URL tracking the server combo box whenever the user
        // picks a different host, without clobbering an explicit MAG_API_URL /
        // MAG_BASE_URL override on startup.
        let selected_server_ip = self.login_form.server_ip();
        if selected_server_ip != self.last_selected_server_ip {
            self.last_selected_server_ip = selected_server_ip.to_owned();
            self.server_ip_changed = true;
            if let Some(url) = crate::hosts::build_api_base_url(selected_server_ip) {
                app_state.api.base_url = url;
            }
        }
        let trust_generation = cert_trust::trust_generation();
        if trust_generation != self.trust_generation {
            self.trust_generation = trust_generation;
            self.motd_feed.refresh();
        }
        self.motd_feed
            .update(&app_state.api.base_url, account_api::fetch_motd);
        self.motd_panel
            .layout(*self.login_form.bounds(), self.motd_feed.markup());

        // Poll async login result.
        if self.is_submitting {
            let result = if let Some(receiver) = &self.api_result_rx {
                match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        app_state.api.token = None;
                        Some(Err("Login task failed unexpectedly".to_owned()))
                    }
                }
            } else {
                None
            };

            if let Some(result) = result {
                self.is_submitting = false;
                self.login_form.set_submitting(false);
                self.api_result_rx = None;

                match result {
                    Ok(success) => {
                        log::info!("Login successful!");
                        app_state.api.token = Some(success.token);
                        if let Some((keyring_user, keyring_entry)) = success.keyring_update {
                            self.login_form
                                .record_keyring_entry(&keyring_user, keyring_entry);
                        }
                        let username = self.login_form.username().to_owned();
                        if let Err(err) = preferences::save_last_username(&username) {
                            log::warn!("Failed to save last username: {}", err);
                        }
                        self.login_form.clear_password();
                        return Some(SceneType::CharacterSelection);
                    }
                    Err(error) => {
                        log::error!("Login failed: {}", error);
                        app_state.api.token = None;
                        if let Some(mismatch) = cert_trust::take_last_fingerprint_mismatch() {
                            self.cert_dialog = Some(CertDialog::new(
                                &mismatch.host,
                                &mismatch.expected_fingerprint,
                                &mismatch.received_fingerprint,
                            ));
                        }
                        self.login_form.set_error(Some(error));
                    }
                }
            }
        }
        None
    }

    fn render_world(
        &mut self,
        app_state: &mut AppState<'_>,
        canvas: &mut Canvas<Window>,
    ) -> Result<(), String> {
        let AppState {
            panning_background,
            gfx_cache,
            text_engine,
            ..
        } = app_state;
        let mut ctx = RenderContext {
            canvas,
            gfx: gfx_cache,
            text: text_engine,
        };

        panning_background.render(&mut ctx)?;
        self.login_form.render(&mut ctx)?;
        self.motd_panel.render(&mut ctx)?;
        self.keyboard.render(&mut ctx)?;

        if let Some(ref mut dialog) = self.cert_dialog {
            dialog.render(&mut ctx)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_keyring_sync_skips_redundant_write_when_hash_matches() {
        let known = KnownKeyringEntry::Present("$argon2id$same".to_owned());
        assert_eq!(
            plan_keyring_sync(true, "$argon2id$same", &known),
            KeyringSyncAction::Noop
        );
    }

    #[test]
    fn plan_keyring_sync_saves_when_hash_changes_or_missing_or_unknown() {
        let changed = KnownKeyringEntry::Present("$argon2id$old".to_owned());
        assert_eq!(
            plan_keyring_sync(true, "$argon2id$new", &changed),
            KeyringSyncAction::Save
        );
        assert_eq!(
            plan_keyring_sync(true, "$argon2id$new", &KnownKeyringEntry::Absent),
            KeyringSyncAction::Save
        );
        assert_eq!(
            plan_keyring_sync(true, "$argon2id$new", &KnownKeyringEntry::Unknown),
            KeyringSyncAction::Save
        );
    }

    #[test]
    fn plan_keyring_sync_skips_delete_only_when_confirmed_absent() {
        assert_eq!(
            plan_keyring_sync(false, "$argon2id$any", &KnownKeyringEntry::Absent),
            KeyringSyncAction::Noop
        );
        let present = KnownKeyringEntry::Present("$argon2id$old".to_owned());
        assert_eq!(
            plan_keyring_sync(false, "$argon2id$any", &present),
            KeyringSyncAction::Delete
        );
        assert_eq!(
            plan_keyring_sync(false, "$argon2id$any", &KnownKeyringEntry::Unknown),
            KeyringSyncAction::Delete
        );
    }
}
