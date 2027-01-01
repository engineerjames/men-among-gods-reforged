use crate::{
    font_cache::TextEngine,
    gfx_cache::GraphicsCache,
    network::NetworkRuntime,
    platform::PlatformProfile,
    player_state::PlayerState,
    preferences::{DisplayMode, Settings},
    sfx_cache::SoundCache,
    ui::visuals::panning_background::PanningBackground,
    ui::widget::WidgetAction,
};

/// A display-related change requested by a scene, to be applied by the main
/// loop which owns the SDL2 window and renderer.
#[derive(Clone, Debug)]
pub enum DisplayCommand {
    SetDisplayMode(DisplayMode),
    SetPixelPerfectScaling(bool),
    SetVSync(bool),
}

/// Applies a global (non-character) settings action from a settings panel.
///
/// Display mode, pixel-perfect scaling and VSync are queued in
/// `display_command` because only the main loop owns the window.
///
/// # Arguments
///
/// * `settings` - Settings to mutate.
/// * `display_command` - Slot receiving any display change for the main loop.
/// * `action` - Action drained from a settings panel.
///
/// # Returns
///
/// * `true` if the action was a global setting and was applied.
pub fn apply_global_settings_action(
    settings: &mut Settings,
    display_command: &mut Option<DisplayCommand>,
    action: &WidgetAction,
) -> bool {
    match *action {
        WidgetAction::SetShadows(v) => settings.shadows_enabled = v,
        WidgetAction::SetSpellEffects(v) => settings.spell_effects_enabled = v,
        WidgetAction::SetLightingMode(v) => settings.lighting_mode = v,
        WidgetAction::SetWeather(v) => settings.weather_enabled = v,
        WidgetAction::SetWeatherIntensity(v) => settings.weather_intensity = v.clamp(0.0, 1.0),
        WidgetAction::SetUiScale(v) => {
            settings.ui_scale = v.clamp(
                crate::constants::UI_SCALE_MIN,
                crate::constants::UI_SCALE_MAX,
            );
        }
        WidgetAction::SetShowNames(v) => settings.show_names = v,
        WidgetAction::SetShowHealthPct(v) => settings.show_proz = v,
        WidgetAction::SetShowDangerGlyphs(v) => settings.show_danger_glyphs = v,
        WidgetAction::SetHideWalls(v) => settings.hide = v,
        WidgetAction::SetShowHelperText(v) => settings.show_helper_text = v,
        WidgetAction::SetShowPositions(v) => settings.show_positions = v,
        WidgetAction::SetChatAutoHide(v) => settings.chat_auto_hide = v,
        WidgetAction::SetMasterVolume(v) => settings.master_volume = v,
        WidgetAction::SetMusicEnabled(v) => settings.music_enabled = v,
        WidgetAction::SetDisplayMode(m) => {
            *display_command = Some(DisplayCommand::SetDisplayMode(m));
        }
        WidgetAction::SetPixelPerfectScaling(v) => {
            *display_command = Some(DisplayCommand::SetPixelPerfectScaling(v));
        }
        WidgetAction::SetVSync(v) => *display_command = Some(DisplayCommand::SetVSync(v)),
        _ => return false,
    }
    true
}

/// Holds the data needed to connect a character to the game server after
/// obtaining a login ticket from the API.
#[derive(Clone, Debug)]
pub struct GameLoginTarget {
    pub ticket: u64,
    pub character_id: u64,
    pub character_name: String,
    /// Bearer token for `/diag/*` uploads; outlives the account JWT.
    pub diag_token: Option<String>,
}

/// Tracks the current API authentication state, including the base URL,
/// logged-in username, JWT token, and an optional pending game-login target.
#[derive(Clone, Debug)]
pub struct ApiTokenState {
    pub base_url: String,
    pub username: Option<String>,
    pub token: Option<String>,
    pub login_target: Option<GameLoginTarget>,
    /// Set when the session was dropped because the API rejected the JWT.
    /// Consumed by the login scene to explain the forced sign-out.
    pub session_expired: bool,
}

impl ApiTokenState {
    /// Creates a new `ApiTokenState` with the given API base URL and no
    /// active session.
    ///
    /// # Arguments
    /// * `base_url` - The root URL of the account/auth API (e.g. `https://127.0.0.1:5554`).
    ///
    /// # Returns
    /// * A new `ApiTokenState` with all session fields set to `None`.
    pub fn new(base_url: String) -> Self {
        Self {
            base_url,
            username: None,
            token: None,
            login_target: None,
            session_expired: false,
        }
    }

    /// Drops the current session after the API rejected the JWT with a 401.
    ///
    /// Flags `session_expired` so the login scene can tell the player why they
    /// were signed out.
    pub fn expire_session(&mut self) {
        self.username = None;
        self.token = None;
        self.login_target = None;
        self.session_expired = true;
    }

    /// Drops the current session after an explicit user-initiated log out.
    pub fn log_out(&mut self) {
        self.username = None;
        self.token = None;
        self.login_target = None;
        self.session_expired = false;
    }

    /// Returns and clears the pending session-expired flag.
    ///
    /// # Returns
    /// * `true` if the session was expired by the API since the last call.
    pub fn take_session_expired(&mut self) -> bool {
        std::mem::take(&mut self.session_expired)
    }
}

/// Central application state threaded through every scene.
///
/// Owns the graphics cache, sound cache, API auth state, and the optional
/// network runtime and player state that exist only while connected to the
/// game server.
///
/// The lifetime `'tc` ties the graphics cache (and its GPU textures) to the
/// [`TextureCreator`](sdl2::render::TextureCreator) that lives in `main()`.
pub struct AppState<'tc> {
    pub gfx_cache: GraphicsCache<'tc>,
    /// TrueType text rendering engine. Borrows the static SDL TTF context
    /// (set up in `main`) and the same `TextureCreator` as `gfx_cache`.
    pub text_engine: TextEngine<'static, 'tc>,
    pub sfx_cache: SoundCache,
    pub api: ApiTokenState,
    pub network: Option<NetworkRuntime>,
    pub player_state: Option<PlayerState>,
    /// Single source of truth for all user-facing settings (audio, display,
    /// HUD toggles, per-character keybinds, etc.).  Loaded from disk at
    /// startup and updated in-place by scene code; persisted on change.
    pub settings: Settings,
    /// Pending display change to be applied by the main loop.
    pub display_command: Option<DisplayCommand>,
    /// Integer supersample factor of the frame being rendered (device pixels
    /// per logical pixel). Set by the main loop; read by world rendering.
    pub render_scale: u32,
    /// Presentation viewport and render density of the current frame. Set
    /// by the main loop at the start of each frame; the game scene derives
    /// its crisp UI scale from it.
    pub display_metrics: crate::ui_viewport::DisplayMetrics,
    /// Sub-pixel logical world position (`0..960 × 0..540`) of the mouse
    /// event currently being dispatched, or `None` for non-pointer events.
    /// SDL events carry rounded integers; scenes with a denser UI space use
    /// this to hit-test at full pointer precision.
    pub pointer_logical: Option<(f32, f32)>,
    /// `true` when the most recent input came from a game controller rather
    /// than keyboard/mouse. Widgets read this flag to adapt their rendering
    /// (e.g. show controller button prompts instead of key hints).
    pub controller_active: bool,
    /// Shared panning background used by all pre-game scenes.
    pub panning_background: PanningBackground,
    /// Username carried between the request-reset and enter-reset-code scenes.
    pub reset_username: Option<String>,
    /// The platform detected at startup, used for platform-specific behaviour.
    pub platform: PlatformProfile,
    /// Pending diagnostics capture. The main loop sends the next rendered
    /// frame's screenshot plus the SDL system report section.
    pub diag_capture_request: Option<std::sync::mpsc::Sender<crate::system_info::DiagCapture>>,
}

impl<'tc> AppState<'tc> {
    /// Creates a new `AppState` with the given caches and API state.
    ///
    /// Network and player state start as `None`; they are set when the client
    /// connects to the game server.
    ///
    /// # Arguments
    /// * `gfx_cache` - Pre-loaded sprite / texture cache.
    /// * `text_engine` - TrueType text rendering engine.
    /// * `sfx_cache` - Pre-loaded sound effect and music cache.
    /// * `api` - Initialized API token state.
    /// * `panning_background` - Pre-built panning background for pre-game scenes.
    /// * `platform` - The platform detected at startup.
    ///
    /// # Returns
    /// * A new `AppState` ready for use in the scene manager.
    pub fn new(
        gfx_cache: GraphicsCache<'tc>,
        text_engine: TextEngine<'static, 'tc>,
        sfx_cache: SoundCache,
        api: ApiTokenState,
        panning_background: PanningBackground,
        platform: PlatformProfile,
    ) -> Self {
        Self {
            gfx_cache,
            text_engine,
            sfx_cache,
            api,
            network: None,
            player_state: None,
            settings: Settings::default(),
            display_command: None,
            render_scale: 1,
            display_metrics: crate::ui_viewport::DisplayMetrics::NATIVE,
            pointer_logical: None,
            controller_active: false,
            panning_background,
            reset_username: None,
            platform,
            diag_capture_request: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_settings_action_applies_and_queues_display_changes() {
        let mut settings = Settings::default();
        let mut cmd = None;

        assert!(apply_global_settings_action(
            &mut settings,
            &mut cmd,
            &WidgetAction::SetShadows(false)
        ));
        assert!(!settings.shadows_enabled);
        assert!(cmd.is_none());

        assert!(apply_global_settings_action(
            &mut settings,
            &mut cmd,
            &WidgetAction::SetLightingMode(crate::preferences::LightingMode::Classic)
        ));
        assert_eq!(
            settings.lighting_mode,
            crate::preferences::LightingMode::Classic
        );
        assert!(cmd.is_none());

        assert!(apply_global_settings_action(
            &mut settings,
            &mut cmd,
            &WidgetAction::SetVSync(false)
        ));
        assert!(matches!(cmd, Some(DisplayCommand::SetVSync(false))));

        assert!(!apply_global_settings_action(
            &mut settings,
            &mut cmd,
            &WidgetAction::Disconnect
        ));
    }
}
