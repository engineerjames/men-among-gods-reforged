use std::{
    sync::mpsc::{self, TryRecvError},
    time::Duration,
};

use mag_core::names;
use sdl2::{controller::Button as Btn, event::Event, keyboard::Mod, render::Canvas, video::Window};

use crate::{
    account_api,
    scenes::scene::{Scene, SceneType},
    state::AppState,
    ui::{
        self, RenderContext,
        controller_nav::ControllerNavState,
        forms::character_creation_form::{CharacterCreationForm, CharacterCreationFormAction},
        keymodifiers::KeyModifiers,
        widget::{UiEvent, Widget},
        widgets::on_screen_keyboard::{OnScreenKeyboard, OnScreenKeyboardAction},
    },
};

/// Scene for creating a new in-game character.
///
/// Lets the player choose a name, description, class (race) and sex.
/// The creation request runs on a background thread; on success the
/// scene transitions to `CharacterSelection`.
pub struct CharacterCreationScene {
    error: Option<String>,
    form: CharacterCreationForm,
    is_busy: bool,
    account_rx: Option<mpsc::Receiver<Result<account_api::CharacterSummary, String>>>,
    account_thread: Option<std::thread::JoinHandle<()>>,
    pending_scene: Option<SceneType>,
    mouse_x: i32,
    mouse_y: i32,

    /// Rising-edge tracker for controller → nav events.
    controller_nav: ControllerNavState,
    /// On-screen keyboard for controller text input.
    keyboard: OnScreenKeyboard,
}

impl Default for CharacterCreationScene {
    fn default() -> Self {
        Self::new()
    }
}

impl CharacterCreationScene {
    /// Creates a new `CharacterCreationScene` with default selections.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new`.
    pub fn new() -> Self {
        Self {
            error: None,
            form: CharacterCreationForm::new(),
            is_busy: false,
            account_rx: None,
            account_thread: None,
            pending_scene: None,
            mouse_x: 0,
            mouse_y: 0,
            controller_nav: ControllerNavState::new(),
            keyboard: OnScreenKeyboard::new(),
        }
    }
}

impl Scene for CharacterCreationScene {
    fn main_panel_bounds(&self) -> Option<crate::ui::widget::Bounds> {
        Some(*self.form.bounds())
    }

    fn automation_targets(&self) -> Vec<(&'static str, crate::ui::widget::Bounds)> {
        self.form.automation_targets()
    }

    fn handle_event(&mut self, _app_state: &mut AppState<'_>, event: &Event) -> Option<SceneType> {
        if let Event::MouseMotion { x, y, .. } = event {
            self.mouse_x = *x;
            self.mouse_y = *y;
        }

        let modifiers =
            KeyModifiers::from_sdl2(Mod::from_bits_truncate(sdl2::keyboard::Mod::empty().bits()));

        // When the on-screen keyboard is visible, intercept raw SDL
        // controller buttons for keyboard-specific actions.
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
                _ => {}
            }
        }

        // Controller → nav event (rising-edge gated for axes).
        if let Some(nav_event) = self.controller_nav.process_event(event) {
            if self.keyboard.is_visible() {
                self.keyboard.handle_event(&nav_event);
                for kb_action in self.keyboard.take_actions() {
                    match kb_action {
                        OnScreenKeyboardAction::TypeChar(ch) => {
                            self.form.inject_char(ch);
                        }
                        OnScreenKeyboardAction::Backspace => {
                            self.form.inject_backspace();
                        }
                        OnScreenKeyboardAction::Dismiss | OnScreenKeyboardAction::Submit => {
                            self.keyboard.hide();
                        }
                    }
                }
            } else {
                self.form.handle_event(&nav_event);
            }
        }

        if let Some(ui_event) = ui::sdl_to_ui_event(event, self.mouse_x, self.mouse_y, modifiers) {
            self.form.handle_event(&ui_event);
        }

        // Drain form actions unconditionally — controller nav events bypass
        // the sdl_to_ui_event block so actions must be processed regardless.
        for action in self.form.take_actions() {
            match action {
                CharacterCreationFormAction::Create {
                    name,
                    description: _,
                    class: _,
                    sex: _,
                } => {
                    let name = name.trim().to_owned();

                    if name.is_empty() {
                        self.form
                            .set_error(Some("Character name is required".to_owned()));
                        continue;
                    }

                    self.is_busy = true;
                    self.form.set_busy(true);
                    self.form.set_error(None);
                    self.error = None;
                    // Thread spawn deferred to update() which has app_state.
                }
                CharacterCreationFormAction::RandomName => {
                    let new_name = names::randomly_generate_name();
                    self.form.set_name(&new_name);
                }
                CharacterCreationFormAction::Back => {
                    self.error = None;
                    self.pending_scene = Some(SceneType::CharacterSelection);
                }
                CharacterCreationFormAction::OpenKeyboard(field_idx) => {
                    self.form.set_text_focus(field_idx);
                    self.keyboard.show();
                }
            }
        }

        self.pending_scene.take()
    }

    fn update(&mut self, app_state: &mut AppState<'_>, dt: Duration) -> Option<SceneType> {
        app_state.panning_background.update(dt);
        self.form.update(dt);

        // If the form submitted a create action and we haven't started the thread yet
        if self.is_busy && self.account_rx.is_none() && self.account_thread.is_none() {
            let Some(token) = app_state.api.token.as_deref() else {
                self.form
                    .set_error(Some("Missing account session token".to_owned()));
                self.is_busy = false;
                self.form.set_busy(false);
                return None;
            };

            let base_url = app_state.api.base_url.clone();
            let token = token.to_owned();
            let name = self.form.name_input_value().to_owned();
            let description = {
                let d = self.form.description_input_value().trim().to_owned();
                if d.is_empty() { None } else { Some(d) }
            };
            let sex = self.form.selected_sex();
            let race = self.form.selected_class();

            let (tx, rx) = mpsc::channel();
            self.account_thread = Some(std::thread::spawn(move || {
                let result = account_api::create_character(
                    &base_url,
                    &token,
                    &name,
                    description.as_deref(),
                    sex,
                    race,
                );
                let _ = tx.send(result);
            }));
            self.account_rx = Some(rx);
        }

        if !self.is_busy {
            return None;
        }

        let result = if let Some(receiver) = &self.account_rx {
            match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Err("Character creation failed: channel closed".to_owned()))
                }
            }
        } else {
            None
        };

        let result = result?;

        self.is_busy = false;
        self.form.set_busy(false);
        self.account_rx = None;

        if let Some(thread) = self.account_thread.take()
            && thread.join().is_err()
        {
            log::error!("Character creation thread panicked");
        }

        match result {
            Ok(summary) => {
                self.error = None;
                log::info!("Character creation successful: {}", summary.name);
                Some(SceneType::CharacterSelection)
            }
            Err(err) => {
                self.form.set_error(Some(err.clone()));

                if account_api::is_unauthorized(&err) {
                    log::warn!("API session rejected (401); returning to login screen");
                    app_state.api.expire_session();
                    return Some(SceneType::Login);
                }

                None
            }
        }
    }

    fn on_enter(&mut self, _app_state: &mut AppState<'_>) {}

    fn render_world(
        &mut self,
        app_state: &mut AppState<'_>,
        canvas: &mut Canvas<Window>,
    ) -> Result<(), String> {
        // Render panning background.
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

        // Render the form.
        self.form.render(&mut ctx)?;
        self.keyboard.render(&mut ctx)?;

        Ok(())
    }
}
