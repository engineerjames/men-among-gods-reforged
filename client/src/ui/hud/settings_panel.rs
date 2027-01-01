//! Settings / options panel.
//!
//! Presents a compact main menu with category buttons (Display Settings,
//! Diagnostics, Controls, Controller, Mouse Settings, Autoloot Settings), an
//! inline volume slider, and session controls.
//! Each category button opens a sub-panel that overlaps the main panel
//! content. Only one sub-panel is visible at a time.

use sdl2::keyboard::Keycode;
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use mag_core::autoloot::AutolootConfig;
use mag_core::constants::{SERVER_MAPX, SERVER_MAPY};

use crate::font_cache;
use crate::preferences::{DisplayMode, LightingMode, Settings};
use crate::types::controller::{CONTROLLER_BIND_SLOTS, ControllerBindings, ControllerButton};
use crate::types::mouse::{ExtraMouseButton, MouseModifier, MouseModifierBindings};
use crate::ui::RenderContext;
use crate::ui::forms::quit_confirm_dialog::{ExitKind, QuitConfirmDialog, QuitConfirmDialogAction};
use crate::ui::keybindings::{KeyBinding, KeyBindings, KeybindAction};
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, HudPanel, UiEvent, Widget, WidgetAction};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::checkbox::Checkbox;
use crate::ui::widgets::dropdown::Dropdown;
use crate::ui::widgets::label::Label;
use crate::ui::widgets::slider::Slider;
use crate::ui::widgets::text_input::TextInput;
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};
use crate::ui_viewport::DisplayMetrics;

use super::autoloot_settings_panel::{AL_PANEL_H, AutolootSettingsSubPanel};

// ---------------------------------------------------------------------------
// Layout constants — main panel
// ---------------------------------------------------------------------------

/// Row height for controls.
pub(super) const ROW_H: i32 = 14;
/// Horizontal inset from panel edges for controls.
pub(super) const H_INSET: i32 = 10;
/// Width available for controls inside the panel.
pub(super) const CONTROL_W: u32 = 280;
/// Height of a button row.
pub(super) const BTN_H: u32 = 16;

// Y offsets from main panel top (relative, added to bounds.y).
const Y_DISPLAY_BTN: i32 = TITLE_BAR_H + 8;
const Y_DIAG_BTN: i32 = Y_DISPLAY_BTN + BTN_H as i32 + 6;
const Y_CONTROLS_BTN: i32 = Y_DIAG_BTN + BTN_H as i32 + 6;
const Y_CONTROLLER_BTN: i32 = Y_CONTROLS_BTN + BTN_H as i32 + 6;
const Y_MOUSE_BTN: i32 = Y_CONTROLLER_BTN + BTN_H as i32 + 6;
const Y_AUTOLOOT_BTN: i32 = Y_MOUSE_BTN + BTN_H as i32 + 6;
const Y_VOLUME: i32 = Y_AUTOLOOT_BTN + BTN_H as i32 + 10;
const Y_MUSIC: i32 = Y_VOLUME + ROW_H + 4;
const Y_SEPARATOR: i32 = Y_MUSIC + ROW_H + 8;
const Y_SESSION_BTNS: i32 = Y_SEPARATOR + 10;
const Y_RETURN_BTN: i32 = Y_SESSION_BTNS + BTN_H as i32 + 6;

/// Total panel height needed to fit all main-panel controls.
pub const SETTINGS_PANEL_H: u32 = (Y_RETURN_BTN + BTN_H as i32 + 8) as u32;

// Pre-game layout: Display button, volume slider, music checkbox, Close button.
const PG_Y_VOLUME: i32 = Y_DIAG_BTN + 4;
const PG_Y_MUSIC: i32 = PG_Y_VOLUME + ROW_H + 4;
const PG_Y_CLOSE: i32 = PG_Y_MUSIC + ROW_H + 10;

/// Panel height of the reduced pre-game settings panel.
pub const PREGAME_SETTINGS_PANEL_H: u32 = (PG_Y_CLOSE + BTN_H as i32 + 8) as u32;

// ---------------------------------------------------------------------------
// Layout constants — Display sub-panel
// ---------------------------------------------------------------------------

const DS_ROW_H: i32 = 14;
/// Controller adjustment step for the weather-intensity slider.
const WEATHER_INTENSITY_STEP: f32 = 0.05;
/// Controller adjustment step for the UI-scale slider.
const UI_SCALE_STEP: f32 = 0.05;
const DS_Y_SHADOWS: i32 = TITLE_BAR_H + 8;
const DS_Y_SPELL_FX: i32 = DS_Y_SHADOWS + DS_ROW_H;
const DS_Y_SMOOTH_LIGHTING: i32 = DS_Y_SPELL_FX + DS_ROW_H;
const DS_Y_NAMES: i32 = DS_Y_SMOOTH_LIGHTING + DS_ROW_H;
const DS_Y_HEALTH: i32 = DS_Y_NAMES + DS_ROW_H;
const DS_Y_DANGER: i32 = DS_Y_HEALTH + DS_ROW_H;
const DS_Y_HELPER_TEXT: i32 = DS_Y_DANGER + DS_ROW_H;
const DS_Y_WALLS: i32 = DS_Y_HELPER_TEXT + DS_ROW_H;
const DS_Y_CHAT_AUTO_HIDE: i32 = DS_Y_WALLS + DS_ROW_H;
const DS_Y_SEP: i32 = DS_Y_CHAT_AUTO_HIDE + DS_ROW_H + 4;
const DS_Y_DISPLAY_MODE: i32 = DS_Y_SEP + 8;
const DS_Y_PIXEL_PERFECT: i32 = DS_Y_DISPLAY_MODE + 20;
const DS_Y_VSYNC: i32 = DS_Y_PIXEL_PERFECT + DS_ROW_H;
const DS_Y_WEATHER: i32 = DS_Y_VSYNC + DS_ROW_H;
const DS_Y_WEATHER_INTENSITY: i32 = DS_Y_WEATHER + DS_ROW_H;
const DS_Y_UI_SCALE: i32 = DS_Y_WEATHER_INTENSITY + DS_ROW_H;
const DS_PANEL_H: u32 = (DS_Y_UI_SCALE + DS_ROW_H + 10 + BTN_H as i32 + 8) as u32;

// ---------------------------------------------------------------------------
// Layout constants — Diagnostics sub-panel
// ---------------------------------------------------------------------------

const DG_Y_SHOW_POS: i32 = TITLE_BAR_H + 8;
const DG_Y_PING: i32 = DG_Y_SHOW_POS + ROW_H + 4;
const DG_Y_PROFILER_BTN: i32 = DG_Y_PING + ROW_H + 6;
const DG_Y_LOGDIR_BTN: i32 = DG_Y_PROFILER_BTN + BTN_H as i32 + 6;
const DG_Y_SEND_LOGS_BTN: i32 = DG_Y_LOGDIR_BTN + BTN_H as i32 + 6;
const DG_Y_NETWORK_TEST_BTN: i32 = DG_Y_SEND_LOGS_BTN + BTN_H as i32 + 6;
const DG_Y_COMPASS_CHK: i32 = DG_Y_NETWORK_TEST_BTN + BTN_H as i32 + 8;
const DG_Y_COMPASS_XY: i32 = DG_Y_COMPASS_CHK + ROW_H + 4;
/// Gap between the compass override X and Y inputs.
const DG_COMPASS_INPUT_GAP: u32 = 6;
const DG_PANEL_H: u32 = (DG_Y_COMPASS_XY + BTN_H as i32 + 10 + BTN_H as i32 + 8) as u32;

// ---------------------------------------------------------------------------
// Layout constants — Controls sub-panel
// ---------------------------------------------------------------------------

const CT_ROW_H: i32 = 20;
const CT_BTN_W: u32 = 120;
const CT_Y_FIRST_ROW: i32 = TITLE_BAR_H + 8;

const fn controls_panel_height(action_count: usize) -> u32 {
    (CT_Y_FIRST_ROW + CT_ROW_H * action_count as i32 + 10 + BTN_H as i32 + 8) as u32
}

const CT_PANEL_H: u32 = controls_panel_height(KeybindAction::ALL.len());

// ---------------------------------------------------------------------------
// Layout constants — Controller sub-panel
// ---------------------------------------------------------------------------

const CB_ROW_H: i32 = 20;
const CB_BTN_W: u32 = 120;
/// Y of the first hint line ("Bindings must be set using").
const CB_Y_HINT: i32 = TITLE_BAR_H + 8;
/// Y of the second hint line ("left or right triggers and a button").
const CB_Y_HINT2: i32 = CB_Y_HINT + ROW_H;
/// Y of the validation-error label (empty when no error).
const CB_Y_ERROR: i32 = CB_Y_HINT2 + ROW_H + 2;
/// Y of the first binding-row button, shifted down to make room for hint + error.
const CB_Y_FIRST_ROW: i32 = CB_Y_ERROR + ROW_H + 6;

const fn controller_panel_height(slot_count: usize) -> u32 {
    (CB_Y_FIRST_ROW + CB_ROW_H * slot_count as i32 + 10 + BTN_H as i32 + 8) as u32
}

const CB_PANEL_H: u32 = controller_panel_height(CONTROLLER_BIND_SLOTS);

// ---------------------------------------------------------------------------
// Layout constants — Mouse sub-panel
// ---------------------------------------------------------------------------

const MS_ROW_H: i32 = 22;
const MS_BIND_BTN_W: u32 = 110;
const MS_CLEAR_BTN_W: u32 = 56;
const MS_Y_HINT: i32 = TITLE_BAR_H + 8;
const MS_Y_HINT2: i32 = MS_Y_HINT + ROW_H;
const MS_Y_FIRST_ROW: i32 = MS_Y_HINT2 + ROW_H + 6;

const fn mouse_panel_height(modifier_count: usize) -> u32 {
    (MS_Y_FIRST_ROW + MS_ROW_H * modifier_count as i32 + 10 + BTN_H as i32 + 8) as u32
}

const MS_PANEL_H: u32 = mouse_panel_height(MouseModifier::ALL.len());

// ---------------------------------------------------------------------------
// Which sub-panel is active
// ---------------------------------------------------------------------------

/// Identifies which settings sub-panel is currently showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsSubPanel {
    /// Display (merged Visual + Display).
    Display,
    /// Diagnostics (ping, profiler, log dir, pixel positions).
    Diagnostics,
    /// Controls (keyboard bindings).
    Controls,
    /// Controller (gamepad button bindings).
    Controller,
    /// Mouse side-button modifier bindings.
    Mouse,
    /// Grave auto-loot category configuration.
    Autoloot,
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Standard button background used in the settings UI.
pub(super) fn btn_bg() -> Background {
    Background::SolidColor(Color::RGBA(40, 40, 60, 200))
}

/// Standard button border used in the settings UI.
pub(super) fn btn_border() -> Border {
    Border {
        color: Color::RGBA(120, 120, 140, 200),
        width: 1,
    }
}

/// Semi-transparent dark background used by sub-panels.
pub(super) const SUB_PANEL_BG: Color = Color::RGBA(10, 10, 30, 220);
/// Border color shared by all panels.
pub(super) const BORDER_COLOR: Color = Color::RGBA(120, 120, 140, 200);
/// Grey-out overlay applied to the main settings panel while a sub-panel is open.
const SUB_PANEL_DIM_OVERLAY: Color = Color::RGBA(90, 90, 100, 120);

/// Shorthand to shift a widget by a pixel delta.
pub(super) fn shift(w: &mut impl Widget, dx: i32, dy: i32) {
    let b = w.bounds();
    let (nx, ny) = (b.x + dx, b.y + dy);
    w.set_position(nx, ny);
}

/// Returns `Consumed` for mouse events inside `bounds` to block pass-through.
pub(super) fn consume_mouse_events_in_bounds(bounds: &Bounds, event: &UiEvent) -> EventResponse {
    match event {
        UiEvent::MouseClick { x, y, .. }
        | UiEvent::MouseDown { x, y, .. }
        | UiEvent::MouseMove { x, y }
        | UiEvent::MouseWheel { x, y, .. } => {
            if bounds.contains_point(*x, *y) {
                EventResponse::Consumed
            } else {
                EventResponse::Ignored
            }
        }
        _ => EventResponse::Ignored,
    }
}

/// Returns the top-left origin for a sub-panel centered on `parent_bounds` and
/// clamped inside the active UI viewport.
fn clamped_sub_panel_origin(
    parent_bounds: &Bounds,
    panel_width: u32,
    panel_height: u32,
) -> (i32, i32) {
    let x = parent_bounds.x + (parent_bounds.width as i32 - panel_width as i32) / 2;
    let y = parent_bounds.y + (parent_bounds.height as i32 - panel_height as i32) / 2;
    clamp_to_viewport(x, y, panel_width, panel_height)
}

/// Returns the display label for a keyboard binding button.
fn keybinding_button_label(bindings: &KeyBindings, action: KeybindAction) -> String {
    bindings
        .binding_for(action)
        .map(|binding| binding.to_string())
        .unwrap_or_else(|| "Unbound".to_owned())
}

/// Draw a sub-panel background and border rectangle.
pub(super) fn draw_sub_panel_frame(
    ctx: &mut RenderContext,
    bounds: &Bounds,
    bg_color: Color,
    border_color: Color,
) -> Result<(), String> {
    let rect = sdl2::rect::Rect::new(bounds.x, bounds.y, bounds.width, bounds.height);
    ctx.canvas.set_blend_mode(BlendMode::BLEND);
    ctx.canvas.set_draw_color(bg_color);
    ctx.canvas.fill_rect(rect)?;
    ctx.canvas.set_draw_color(border_color);
    ctx.canvas.draw_rect(rect)?;
    Ok(())
}

// ===========================================================================
// DisplaySettingsSubPanel
// ===========================================================================

/// Maps the "Smooth Lighting" checkbox state to a [`LightingMode`].
///
/// # Arguments
///
/// * `checked` - Whether the checkbox is checked.
///
/// # Returns
///
/// * [`LightingMode::Smooth`] when checked, otherwise [`LightingMode::Classic`].
fn lighting_mode_from_checked(checked: bool) -> LightingMode {
    if checked {
        LightingMode::Smooth
    } else {
        LightingMode::Classic
    }
}

/// Sub-panel for display/visual settings.
///
/// Contains visual toggles (shadows, spell effects, smooth lighting, names, health, helper
/// text, hide walls, chat auto-hide) and display controls (mode, pixel-perfect scaling,
/// VSync).
struct DisplaySettingsSubPanel {
    bounds: Bounds,
    visible: bool,
    title_bar: TitleBar,
    chk_shadows: Checkbox,
    chk_spell_effects: Checkbox,
    chk_smooth_lighting: Checkbox,
    chk_show_names: Checkbox,
    chk_show_health: Checkbox,
    chk_show_danger: Checkbox,
    chk_helper_text: Checkbox,
    chk_hide_walls: Checkbox,
    chk_chat_auto_hide: Checkbox,
    drp_display_mode: Dropdown,
    chk_pixel_perfect: Checkbox,
    chk_vsync: Checkbox,
    chk_weather: Checkbox,
    sld_weather_intensity: Slider,
    sld_ui_scale: Slider,
    btn_close: RectButton,
    pending_actions: Vec<WidgetAction>,
    /// Whether the weather-intensity slider is currently being adjusted
    /// via controller navigation.
    weather_adjusting: bool,
    /// Whether the UI-scale slider is currently being adjusted via
    /// controller navigation.
    ui_scale_adjusting: bool,
    /// Controller focus index. 0=Shadows, 1=SpellEffects, 2=SmoothLighting,
    /// 3=ShowNames, 4=ShowHealth, 5=Danger, 6=HelperText, 7=HideWalls,
    /// 8=ChatAutoHide, 9=DisplayMode, 10=PixelPerfect,
    /// 11=VSync, 12=Weather, 13=WeatherIntensity, 14=UiScale, 15=Close.
    controller_focused: Option<usize>,
}

impl DisplaySettingsSubPanel {
    /// Creates a new display settings sub-panel positioned relative to `origin`.
    ///
    /// # Arguments
    ///
    /// * `origin_x` - Left edge of the sub-panel.
    /// * `origin_y` - Top edge of the sub-panel.
    /// * `width` - Panel width.
    ///
    /// # Returns
    ///
    /// A new `DisplaySettingsSubPanel`, initially hidden.
    fn new(origin_x: i32, origin_y: i32, width: u32) -> Self {
        let x = origin_x + H_INSET;
        let w = CONTROL_W.min(width.saturating_sub(H_INSET as u32 * 2));
        let close_y = origin_y + DS_PANEL_H as i32 - BTN_H as i32 - 8;
        Self {
            bounds: Bounds::new(origin_x, origin_y, width, DS_PANEL_H),
            visible: false,
            title_bar: TitleBar::new_static("Display Settings", origin_x, origin_y, width),
            chk_shadows: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_SHADOWS, w, DS_ROW_H as u32),
                "Enable Shadows",
                0,
            ),
            chk_spell_effects: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_SPELL_FX, w, DS_ROW_H as u32),
                "Enable Spell Effects",
                0,
            ),
            chk_smooth_lighting: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_SMOOTH_LIGHTING, w, DS_ROW_H as u32),
                "Smooth Lighting",
                0,
            ),
            chk_show_names: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_NAMES, w, DS_ROW_H as u32),
                "Show Names",
                0,
            ),
            chk_show_health: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_HEALTH, w, DS_ROW_H as u32),
                "Show % Health",
                0,
            ),
            chk_show_danger: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_DANGER, w, DS_ROW_H as u32),
                "Show NPC Danger Glyphs",
                0,
            ),
            chk_helper_text: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_HELPER_TEXT, w, DS_ROW_H as u32),
                "Show Helper Text",
                0,
            ),
            chk_hide_walls: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_WALLS, w, DS_ROW_H as u32),
                "Hide Walls",
                0,
            ),
            chk_chat_auto_hide: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_CHAT_AUTO_HIDE, w, DS_ROW_H as u32),
                "Auto-Hide Chat",
                0,
            ),
            drp_display_mode: Dropdown::new(
                Bounds::new(x, origin_y + DS_Y_DISPLAY_MODE, w, 16),
                DisplayMode::ALL.iter().map(|m| m.to_string()).collect(),
                0,
                0,
            ),
            chk_pixel_perfect: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_PIXEL_PERFECT, w, DS_ROW_H as u32),
                "Pixel-Perfect Scaling",
                0,
            ),
            chk_vsync: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_VSYNC, w, DS_ROW_H as u32),
                "VSync",
                0,
            ),
            chk_weather: Checkbox::new(
                Bounds::new(x, origin_y + DS_Y_WEATHER, w, DS_ROW_H as u32),
                "Enable Weather Effects",
                0,
            ),
            sld_weather_intensity: Slider::new(
                Bounds::new(x, origin_y + DS_Y_WEATHER_INTENSITY, w, DS_ROW_H as u32),
                "Weather Intensity",
                0.0,
                1.0,
                1.0,
                0,
            ),
            sld_ui_scale: Slider::new(
                Bounds::new(x, origin_y + DS_Y_UI_SCALE, w, DS_ROW_H as u32),
                "UI Scale",
                crate::constants::UI_SCALE_MIN,
                crate::constants::UI_SCALE_MAX,
                crate::constants::UI_SCALE_DEFAULT,
                0,
            )
            .with_direct_percent(),
            btn_close: RectButton::new(Bounds::new(x, close_y, w, BTN_H), btn_bg())
                .with_label("Close", 0)
                .with_border(btn_border()),
            pending_actions: Vec::new(),
            controller_focused: None,
            weather_adjusting: false,
            ui_scale_adjusting: false,
        }
    }

    /// Number of focusable elements in the display sub-panel.
    const FOCUSABLE_COUNT: usize = 16;

    /// Applies controller focus highlighting.
    fn apply_controller_focus(&mut self) {
        let f = self.controller_focused;
        self.chk_shadows.set_hovered(f == Some(0));
        self.chk_spell_effects.set_hovered(f == Some(1));
        self.chk_smooth_lighting.set_hovered(f == Some(2));
        self.chk_show_names.set_hovered(f == Some(3));
        self.chk_show_health.set_hovered(f == Some(4));
        self.chk_show_danger.set_hovered(f == Some(5));
        self.chk_helper_text.set_hovered(f == Some(6));
        self.chk_hide_walls.set_hovered(f == Some(7));
        self.chk_chat_auto_hide.set_hovered(f == Some(8));
        self.drp_display_mode.set_hovered(f == Some(9));
        self.chk_pixel_perfect.set_hovered(f == Some(10));
        self.chk_vsync.set_hovered(f == Some(11));
        self.chk_weather.set_hovered(f == Some(12));
        self.sld_weather_intensity.set_hovered(f == Some(13));
        self.sld_weather_intensity
            .set_active(f == Some(13) && self.weather_adjusting);
        self.sld_ui_scale.set_hovered(f == Some(14));
        self.sld_ui_scale
            .set_active(f == Some(14) && self.ui_scale_adjusting);
        self.btn_close.set_hovered(f == Some(15));
    }

    /// Restricts the UI Scale slider to the crisp scales the display supports,
    /// disables it when only one scale is available, and updates its value
    /// unless the user is currently dragging the thumb.
    ///
    /// # Arguments
    ///
    /// * `steps` - Allowed UI scales for the current display (ascending).
    /// * `ui_scale` - The user's UI-scale preference.
    fn sync_ui_scale(&mut self, steps: &[f32], ui_scale: f32) {
        self.sld_ui_scale.set_snap_points(steps);
        let adjustable = steps.len() > 1;
        self.sld_ui_scale.set_enabled(adjustable);
        if !adjustable {
            self.ui_scale_adjusting = false;
        }
        if !self.sld_ui_scale.is_dragging() {
            self.sld_ui_scale.set_value(ui_scale);
        }
    }

    /// Loads widget values from the data snapshot.
    ///
    /// # Arguments
    ///
    /// * `data` - Snapshot of current settings values.
    fn sync_state(&mut self, data: &SettingsPanelData) {
        self.chk_shadows.set_checked(data.shadows_enabled);
        self.chk_spell_effects
            .set_checked(data.spell_effects_enabled);
        self.chk_smooth_lighting
            .set_checked(data.lighting_mode == LightingMode::Smooth);
        self.chk_show_names.set_checked(data.show_names);
        self.chk_show_health.set_checked(data.show_health_pct);
        self.chk_show_danger.set_checked(data.show_danger_glyphs);
        self.chk_helper_text.set_checked(data.show_helper_text);
        self.chk_hide_walls.set_checked(data.hide_walls);
        self.chk_chat_auto_hide.set_checked(data.chat_auto_hide);
        self.chk_pixel_perfect
            .set_checked(data.pixel_perfect_scaling);
        self.chk_vsync.set_checked(data.vsync_enabled);
        self.chk_weather.set_checked(data.weather_enabled);
        self.sld_weather_intensity.set_value(data.weather_intensity);
        self.sld_weather_intensity.set_enabled(data.weather_enabled);
        self.sync_ui_scale(&data.ui_scale_steps, data.ui_scale);

        let mode_idx = DisplayMode::ALL
            .iter()
            .position(|m| *m == data.display_mode)
            .unwrap_or(0);
        self.drp_display_mode.set_selected(mode_idx);
    }

    /// Collects `WidgetAction`s from toggled/changed children.
    fn collect_child_actions(&mut self) {
        if self.chk_shadows.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetShadows(self.chk_shadows.is_checked()));
        }
        if self.chk_spell_effects.was_toggled() {
            self.pending_actions.push(WidgetAction::SetSpellEffects(
                self.chk_spell_effects.is_checked(),
            ));
        }
        if self.chk_smooth_lighting.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetLightingMode(lighting_mode_from_checked(
                    self.chk_smooth_lighting.is_checked(),
                )));
        }
        if self.chk_show_names.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetShowNames(self.chk_show_names.is_checked()));
        }
        if self.chk_show_health.was_toggled() {
            self.pending_actions.push(WidgetAction::SetShowHealthPct(
                self.chk_show_health.is_checked(),
            ));
        }
        if self.chk_show_danger.was_toggled() {
            self.pending_actions.push(WidgetAction::SetShowDangerGlyphs(
                self.chk_show_danger.is_checked(),
            ));
        }
        if self.chk_hide_walls.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetHideWalls(self.chk_hide_walls.is_checked()));
        }
        if self.chk_chat_auto_hide.was_toggled() {
            self.pending_actions.push(WidgetAction::SetChatAutoHide(
                self.chk_chat_auto_hide.is_checked(),
            ));
        }
        if self.chk_helper_text.was_toggled() {
            self.pending_actions.push(WidgetAction::SetShowHelperText(
                self.chk_helper_text.is_checked(),
            ));
        }
        if self.drp_display_mode.was_changed() {
            let mode = DisplayMode::ALL[self.drp_display_mode.selected_index()];
            self.pending_actions
                .push(WidgetAction::SetDisplayMode(mode));
        }
        if self.chk_pixel_perfect.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetPixelPerfectScaling(
                    self.chk_pixel_perfect.is_checked(),
                ));
        }
        if self.chk_vsync.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetVSync(self.chk_vsync.is_checked()));
        }
        if self.chk_weather.was_toggled() {
            let enabled = self.chk_weather.is_checked();
            self.sld_weather_intensity.set_enabled(enabled);
            self.pending_actions.push(WidgetAction::SetWeather(enabled));
        }
        if self.sld_weather_intensity.was_changed() {
            self.pending_actions.push(WidgetAction::SetWeatherIntensity(
                self.sld_weather_intensity.value(),
            ));
        }
        // Defer applying UI scale until the mouse drag completes so the
        // settings panel does not rescale underneath the cursor mid-drag.
        if !self.sld_ui_scale.is_dragging() && self.sld_ui_scale.was_changed() {
            self.pending_actions
                .push(WidgetAction::SetUiScale(self.sld_ui_scale.value()));
        }
    }

    /// Shifts all widgets by a pixel delta.
    fn shift_all(&mut self, dx: i32, dy: i32) {
        self.bounds.x += dx;
        self.bounds.y += dy;
        self.title_bar
            .set_bar_position(self.bounds.x, self.bounds.y);
        shift(&mut self.chk_shadows, dx, dy);
        shift(&mut self.chk_spell_effects, dx, dy);
        shift(&mut self.chk_smooth_lighting, dx, dy);
        shift(&mut self.chk_show_names, dx, dy);
        shift(&mut self.chk_show_health, dx, dy);
        shift(&mut self.chk_show_danger, dx, dy);
        shift(&mut self.chk_helper_text, dx, dy);
        shift(&mut self.chk_hide_walls, dx, dy);
        shift(&mut self.chk_chat_auto_hide, dx, dy);
        shift(&mut self.drp_display_mode, dx, dy);
        shift(&mut self.chk_pixel_perfect, dx, dy);
        shift(&mut self.chk_vsync, dx, dy);
        shift(&mut self.chk_weather, dx, dy);
        shift(&mut self.sld_weather_intensity, dx, dy);
        shift(&mut self.sld_ui_scale, dx, dy);
        shift(&mut self.btn_close, dx, dy);
    }

    /// Returns whether the title bar close button was pressed.
    fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Handles a UI event. Returns `Consumed` if the sub-panel ate it.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        // Title bar (close button only — no independent drag).
        let (tb_resp, _drag) = self.title_bar.handle_event(event);
        if self.was_close_requested() {
            self.visible = false;
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Controller navigation.
        match event {
            UiEvent::NavNext => {
                if self.weather_adjusting {
                    self.sld_weather_intensity.adjust_by(WEATHER_INTENSITY_STEP);
                    self.collect_child_actions();
                } else if self.ui_scale_adjusting {
                    self.sld_ui_scale.adjust_by(UI_SCALE_STEP);
                    self.collect_child_actions();
                } else {
                    self.controller_focused = Some(match self.controller_focused {
                        None => 0,
                        Some(i) => (i + 1) % Self::FOCUSABLE_COUNT,
                    });
                    self.apply_controller_focus();
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                if self.weather_adjusting {
                    self.sld_weather_intensity
                        .adjust_by(-WEATHER_INTENSITY_STEP);
                    self.collect_child_actions();
                } else if self.ui_scale_adjusting {
                    self.sld_ui_scale.adjust_by(-UI_SCALE_STEP);
                    self.collect_child_actions();
                } else {
                    self.controller_focused = Some(match self.controller_focused {
                        None => Self::FOCUSABLE_COUNT - 1,
                        Some(0) => Self::FOCUSABLE_COUNT - 1,
                        Some(i) => i - 1,
                    });
                    self.apply_controller_focus();
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                match self.controller_focused {
                    Some(0) => {
                        let v = !self.chk_shadows.is_checked();
                        self.chk_shadows.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetShadows(v));
                    }
                    Some(1) => {
                        let v = !self.chk_spell_effects.is_checked();
                        self.chk_spell_effects.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetSpellEffects(v));
                    }
                    Some(2) => {
                        let v = !self.chk_smooth_lighting.is_checked();
                        self.chk_smooth_lighting.set_checked(v);
                        self.pending_actions
                            .push(WidgetAction::SetLightingMode(lighting_mode_from_checked(v)));
                    }
                    Some(3) => {
                        let v = !self.chk_show_names.is_checked();
                        self.chk_show_names.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetShowNames(v));
                    }
                    Some(4) => {
                        let v = !self.chk_show_health.is_checked();
                        self.chk_show_health.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetShowHealthPct(v));
                    }
                    Some(5) => {
                        let v = !self.chk_show_danger.is_checked();
                        self.chk_show_danger.set_checked(v);
                        self.pending_actions
                            .push(WidgetAction::SetShowDangerGlyphs(v));
                    }
                    Some(6) => {
                        let v = !self.chk_helper_text.is_checked();
                        self.chk_helper_text.set_checked(v);
                        self.pending_actions
                            .push(WidgetAction::SetShowHelperText(v));
                    }
                    Some(7) => {
                        let v = !self.chk_hide_walls.is_checked();
                        self.chk_hide_walls.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetHideWalls(v));
                    }
                    Some(8) => {
                        let v = !self.chk_chat_auto_hide.is_checked();
                        self.chk_chat_auto_hide.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetChatAutoHide(v));
                    }
                    Some(9) => {
                        // Cycle display mode dropdown.
                        let next =
                            (self.drp_display_mode.selected_index() + 1) % DisplayMode::ALL.len();
                        self.drp_display_mode.set_selected(next);
                        self.pending_actions
                            .push(WidgetAction::SetDisplayMode(DisplayMode::ALL[next]));
                    }
                    Some(10) => {
                        let v = !self.chk_pixel_perfect.is_checked();
                        self.chk_pixel_perfect.set_checked(v);
                        self.pending_actions
                            .push(WidgetAction::SetPixelPerfectScaling(v));
                    }
                    Some(11) => {
                        let v = !self.chk_vsync.is_checked();
                        self.chk_vsync.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetVSync(v));
                    }
                    Some(12) => {
                        let v = !self.chk_weather.is_checked();
                        self.chk_weather.set_checked(v);
                        self.sld_weather_intensity.set_enabled(v);
                        self.pending_actions.push(WidgetAction::SetWeather(v));
                    }
                    Some(13) => {
                        // Enter weather-intensity adjust mode if enabled.
                        if self.sld_weather_intensity.is_enabled() {
                            self.weather_adjusting = true;
                        }
                    }
                    Some(14) => {
                        if self.sld_ui_scale.is_enabled() {
                            self.ui_scale_adjusting = true;
                        }
                    }
                    Some(15) => {
                        self.visible = false;
                        self.controller_focused = None;
                    }
                    _ => {}
                }
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                if self.weather_adjusting || self.ui_scale_adjusting {
                    self.weather_adjusting = false;
                    self.ui_scale_adjusting = false;
                    self.apply_controller_focus();
                } else {
                    self.visible = false;
                    self.controller_focused = None;
                }
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.weather_adjusting = false;
                self.ui_scale_adjusting = false;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if self.btn_close.handle_event(event) == EventResponse::Consumed {
            self.visible = false;
            return EventResponse::Consumed;
        }

        // Expanded dropdown gets priority.
        if self.drp_display_mode.is_expanded() {
            let resp = self.drp_display_mode.handle_event(event);
            self.collect_child_actions();
            if resp == EventResponse::Consumed {
                return EventResponse::Consumed;
            }
        }

        let children_responses = [
            self.chk_shadows.handle_event(event),
            self.chk_spell_effects.handle_event(event),
            self.chk_smooth_lighting.handle_event(event),
            self.chk_show_names.handle_event(event),
            self.chk_show_health.handle_event(event),
            self.chk_show_danger.handle_event(event),
            self.chk_helper_text.handle_event(event),
            self.chk_hide_walls.handle_event(event),
            self.chk_chat_auto_hide.handle_event(event),
            if !self.drp_display_mode.is_expanded() {
                self.drp_display_mode.handle_event(event)
            } else {
                EventResponse::Ignored
            },
            self.chk_pixel_perfect.handle_event(event),
            self.chk_vsync.handle_event(event),
            self.chk_weather.handle_event(event),
            self.sld_weather_intensity.handle_event(event),
            self.sld_ui_scale.handle_event(event),
        ];

        self.collect_child_actions();

        if children_responses.contains(&EventResponse::Consumed) {
            return EventResponse::Consumed;
        }

        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    /// Renders the sub-panel and its children.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        draw_sub_panel_frame(ctx, &self.bounds, SUB_PANEL_BG, BORDER_COLOR)?;
        self.title_bar.render(ctx)?;

        // Visual/display separator line.
        let sep_y = self.bounds.y + DS_Y_SEP;
        ctx.canvas.set_draw_color(Color::RGBA(120, 120, 140, 150));
        ctx.canvas.draw_line(
            sdl2::rect::Point::new(self.bounds.x + H_INSET, sep_y),
            sdl2::rect::Point::new(self.bounds.x + self.bounds.width as i32 - H_INSET, sep_y),
        )?;

        self.chk_shadows.render(ctx)?;
        self.chk_spell_effects.render(ctx)?;
        self.chk_smooth_lighting.render(ctx)?;
        self.chk_show_names.render(ctx)?;
        self.chk_show_health.render(ctx)?;
        self.chk_show_danger.render(ctx)?;
        self.chk_helper_text.render(ctx)?;
        self.chk_hide_walls.render(ctx)?;
        self.chk_chat_auto_hide.render(ctx)?;
        self.chk_pixel_perfect.render(ctx)?;
        self.chk_vsync.render(ctx)?;
        self.chk_weather.render(ctx)?;
        self.sld_weather_intensity.render(ctx)?;
        self.sld_ui_scale.render(ctx)?;
        self.btn_close.render(ctx)?;
        // Dropdown last so expanded list overlays.
        self.drp_display_mode.render(ctx)?;

        Ok(())
    }

    /// Drains pending actions.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

// ===========================================================================
// DiagnosticsSubPanel
// ===========================================================================

/// Sub-panel for diagnostic tools.
///
/// Contains the "Show Pixel Positions" toggle (moved from Visual), ping
/// readout, profiler button, log directory button, and the compass debug
/// target override (checkbox + X/Y inputs).
struct DiagnosticsSubPanel {
    bounds: Bounds,
    visible: bool,
    title_bar: TitleBar,
    chk_show_positions: Checkbox,
    lbl_ping: Label,
    btn_profiler: RectButton,
    btn_log_dir: RectButton,
    btn_send_logs: RectButton,
    btn_network_test: RectButton,
    chk_compass_override: Checkbox,
    inp_compass_x: TextInput,
    inp_compass_y: TextInput,
    btn_close: RectButton,
    pending_actions: Vec<WidgetAction>,
    /// Controller focus index. 0=ShowPositions, 1=Profiler, 2=LogDir,
    /// 3=SendLogs, 4=NetworkTest, 5=CompassOverride, 6=Close.
    controller_focused: Option<usize>,
}

impl DiagnosticsSubPanel {
    /// Creates a new diagnostics sub-panel positioned at the given origin.
    ///
    /// # Arguments
    ///
    /// * `origin_x` - Left edge of the sub-panel.
    /// * `origin_y` - Top edge of the sub-panel.
    /// * `width` - Panel width.
    ///
    /// # Returns
    ///
    /// A new `DiagnosticsSubPanel`, initially hidden.
    fn new(origin_x: i32, origin_y: i32, width: u32) -> Self {
        let x = origin_x + H_INSET;
        let w = CONTROL_W.min(width.saturating_sub(H_INSET as u32 * 2));
        let close_y = origin_y + DG_PANEL_H as i32 - BTN_H as i32 - 8;
        let input_w = (w - DG_COMPASS_INPUT_GAP) / 2;
        let compass_input = |ix: i32, placeholder: &str| {
            TextInput::new(
                Bounds::new(ix, origin_y + DG_Y_COMPASS_XY, input_w, BTN_H),
                placeholder,
                0,
                4,
                false,
                Color::RGBA(100, 100, 140, 200),
                Color::RGBA(180, 180, 255, 255),
            )
        };
        Self {
            bounds: Bounds::new(origin_x, origin_y, width, DG_PANEL_H),
            visible: false,
            title_bar: TitleBar::new_static("Diagnostics", origin_x, origin_y, width),
            chk_show_positions: Checkbox::new(
                Bounds::new(x, origin_y + DG_Y_SHOW_POS, w, ROW_H as u32),
                "Show Pixel Positions",
                0,
            ),
            lbl_ping: Label::new("Ping: N/A", 0, x, origin_y + DG_Y_PING),
            btn_profiler: RectButton::new(
                Bounds::new(x, origin_y + DG_Y_PROFILER_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Profile Performance", 0)
            .with_border(btn_border()),
            btn_log_dir: RectButton::new(
                Bounds::new(x, origin_y + DG_Y_LOGDIR_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Open Log Directory", 0)
            .with_border(btn_border()),
            btn_send_logs: RectButton::new(
                Bounds::new(x, origin_y + DG_Y_SEND_LOGS_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Send Logs", 0)
            .with_border(btn_border()),
            btn_network_test: RectButton::new(
                Bounds::new(x, origin_y + DG_Y_NETWORK_TEST_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Network Test", 0)
            .with_border(btn_border()),
            chk_compass_override: Checkbox::new(
                Bounds::new(x, origin_y + DG_Y_COMPASS_CHK, w, ROW_H as u32),
                "Override Compass Target (X, Y)",
                0,
            ),
            inp_compass_x: compass_input(x, "X"),
            inp_compass_y: compass_input(x + (input_w + DG_COMPASS_INPUT_GAP) as i32, "Y"),
            btn_close: RectButton::new(Bounds::new(x, close_y, w, BTN_H), btn_bg())
                .with_label("Close", 0)
                .with_border(btn_border()),
            pending_actions: Vec::new(),
            controller_focused: None,
        }
    }

    /// Number of focusable elements.
    const FOCUSABLE_COUNT: usize = 7;

    /// Applies controller focus highlighting.
    fn apply_controller_focus(&mut self) {
        let f = self.controller_focused;
        self.chk_show_positions.set_hovered(f == Some(0));
        self.btn_profiler.set_hovered(f == Some(1));
        self.btn_log_dir.set_hovered(f == Some(2));
        self.btn_send_logs.set_hovered(f == Some(3));
        self.btn_network_test.set_hovered(f == Some(4));
        self.chk_compass_override.set_hovered(f == Some(5));
        self.btn_close.set_hovered(f == Some(6));
    }

    /// Returns whether one of the compass override inputs has keyboard focus.
    fn has_text_focus(&self) -> bool {
        self.visible && (self.inp_compass_x.is_focused() || self.inp_compass_y.is_focused())
    }

    /// Emits the compass override for a toggle of the override checkbox.
    ///
    /// Enabling with invalid coordinates is refused (the box is unchecked
    /// again); disabling clears the override so the normal target returns.
    fn on_compass_override_toggled(&mut self) {
        let target = if self.chk_compass_override.is_checked() {
            let parsed =
                parse_compass_target(self.inp_compass_x.value(), self.inp_compass_y.value());
            if parsed.is_none() {
                self.chk_compass_override.set_checked(false);
            }
            parsed
        } else {
            None
        };
        self.pending_actions
            .push(WidgetAction::SetCompassDebugTarget(target));
    }

    /// Re-applies the override after an X/Y edit, if enabled and valid.
    ///
    /// Invalid intermediate input (e.g. an emptied field) keeps the last
    /// applied override rather than switching it off mid-edit.
    fn on_compass_input_changed(&mut self) {
        if self.chk_compass_override.is_checked()
            && let Some(target) =
                parse_compass_target(self.inp_compass_x.value(), self.inp_compass_y.value())
        {
            self.pending_actions
                .push(WidgetAction::SetCompassDebugTarget(Some(target)));
        }
    }

    /// Loads widget values from the data snapshot.
    ///
    /// # Arguments
    ///
    /// * `data` - Snapshot of current settings values.
    fn sync_state(&mut self, data: &SettingsPanelData) {
        self.chk_show_positions.set_checked(data.show_positions);
        self.update_ping(data.last_rtt_ms);
        self.chk_compass_override
            .set_checked(data.compass_debug_target.is_some());
        // Keep the last typed values when no override is active so it can be
        // re-enabled quickly.
        if let Some((x, y)) = data.compass_debug_target {
            self.inp_compass_x.set_value(&x.to_string());
            self.inp_compass_y.set_value(&y.to_string());
        }
        self.inp_compass_x.set_focused(false);
        self.inp_compass_y.set_focused(false);
    }

    /// Updates the ping readout label.
    ///
    /// # Arguments
    ///
    /// * `rtt_ms` - Latest round-trip time in milliseconds, or `None`.
    fn update_ping(&mut self, rtt_ms: Option<u32>) {
        let text = match rtt_ms {
            Some(ms) => format!("Ping: {} ms", ms),
            None => "Ping: N/A".to_owned(),
        };
        self.lbl_ping.set_text(&text);
    }

    /// Shifts all widgets by a pixel delta.
    fn shift_all(&mut self, dx: i32, dy: i32) {
        self.bounds.x += dx;
        self.bounds.y += dy;
        self.title_bar
            .set_bar_position(self.bounds.x, self.bounds.y);
        shift(&mut self.chk_show_positions, dx, dy);
        shift(&mut self.lbl_ping, dx, dy);
        shift(&mut self.btn_profiler, dx, dy);
        shift(&mut self.btn_log_dir, dx, dy);
        shift(&mut self.btn_send_logs, dx, dy);
        shift(&mut self.btn_network_test, dx, dy);
        shift(&mut self.chk_compass_override, dx, dy);
        shift(&mut self.inp_compass_x, dx, dy);
        shift(&mut self.inp_compass_y, dx, dy);
        shift(&mut self.btn_close, dx, dy);
    }

    /// Returns whether the title bar close button was pressed.
    fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Handles a UI event. Returns `Consumed` if the sub-panel ate it.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        let (tb_resp, _drag) = self.title_bar.handle_event(event);
        if self.was_close_requested() {
            self.visible = false;
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Controller navigation.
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
                    Some(0) => {
                        let new_val = !self.chk_show_positions.is_checked();
                        self.chk_show_positions.set_checked(new_val);
                        self.pending_actions
                            .push(WidgetAction::SetShowPositions(new_val));
                    }
                    Some(1) => {
                        self.pending_actions.push(WidgetAction::StartProfiler);
                        self.visible = false;
                        self.controller_focused = None;
                    }
                    Some(2) => {
                        self.pending_actions.push(WidgetAction::OpenLogDir);
                    }
                    Some(3) => {
                        self.pending_actions.push(WidgetAction::SendClientLogs);
                        self.visible = false;
                        self.controller_focused = None;
                    }
                    Some(4) => {
                        self.pending_actions.push(WidgetAction::RunNetworkTest);
                        self.visible = false;
                        self.controller_focused = None;
                    }
                    Some(5) => {
                        let v = !self.chk_compass_override.is_checked();
                        self.chk_compass_override.set_checked(v);
                        self.on_compass_override_toggled();
                    }
                    Some(6) => {
                        self.visible = false;
                        self.controller_focused = None;
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                self.visible = false;
                self.controller_focused = None;
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if self.btn_close.handle_event(event) == EventResponse::Consumed {
            self.visible = false;
            return EventResponse::Consumed;
        }

        // Both inputs see every event so clicking one unfocuses the other.
        let x_resp = self.inp_compass_x.handle_event(event);
        let y_resp = self.inp_compass_y.handle_event(event);
        if self.inp_compass_x.was_changed() | self.inp_compass_y.was_changed() {
            self.on_compass_input_changed();
        }
        if x_resp == EventResponse::Consumed || y_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }
        if self.chk_compass_override.handle_event(event) == EventResponse::Consumed {
            if self.chk_compass_override.was_toggled() {
                self.on_compass_override_toggled();
            }
            return EventResponse::Consumed;
        }

        if self.chk_show_positions.handle_event(event) == EventResponse::Consumed {
            if self.chk_show_positions.was_toggled() {
                self.pending_actions.push(WidgetAction::SetShowPositions(
                    self.chk_show_positions.is_checked(),
                ));
            }
            return EventResponse::Consumed;
        }

        if self.btn_profiler.handle_event(event) == EventResponse::Consumed {
            self.pending_actions.push(WidgetAction::StartProfiler);
            self.visible = false;
            self.controller_focused = None;
            return EventResponse::Consumed;
        }
        if self.btn_log_dir.handle_event(event) == EventResponse::Consumed {
            self.pending_actions.push(WidgetAction::OpenLogDir);
            return EventResponse::Consumed;
        }
        if self.btn_send_logs.handle_event(event) == EventResponse::Consumed {
            self.pending_actions.push(WidgetAction::SendClientLogs);
            self.visible = false;
            self.controller_focused = None;
            return EventResponse::Consumed;
        }
        if self.btn_network_test.handle_event(event) == EventResponse::Consumed {
            self.pending_actions.push(WidgetAction::RunNetworkTest);
            self.visible = false;
            self.controller_focused = None;
            return EventResponse::Consumed;
        }

        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    /// Renders the sub-panel and its children.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        draw_sub_panel_frame(ctx, &self.bounds, SUB_PANEL_BG, BORDER_COLOR)?;
        self.title_bar.render(ctx)?;
        self.chk_show_positions.render(ctx)?;
        self.lbl_ping.render(ctx)?;
        self.btn_profiler.render(ctx)?;
        self.btn_log_dir.render(ctx)?;
        self.btn_send_logs.render(ctx)?;
        self.btn_network_test.render(ctx)?;
        self.chk_compass_override.render(ctx)?;
        self.inp_compass_x.render(ctx)?;
        self.inp_compass_y.render(ctx)?;
        self.btn_close.render(ctx)?;

        Ok(())
    }

    /// Drains pending actions.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

/// Parses compass override X/Y input text into an on-map world tile.
///
/// # Arguments
///
/// * `x` - X input text.
/// * `y` - Y input text.
///
/// # Returns
///
/// * `Some((x, y))` when both parse as integers inside the server map,
///   otherwise `None`.
fn parse_compass_target(x: &str, y: &str) -> Option<(u16, u16)> {
    let parse = |s: &str, max: i32| s.trim().parse::<u16>().ok().filter(|&v| i32::from(v) < max);
    Some((parse(x, SERVER_MAPX)?, parse(y, SERVER_MAPY)?))
}

// ===========================================================================
// ControlsSubPanel
// ===========================================================================

/// Sub-panel for control/input settings.
///
/// Contains the inline keyboard bindings editor.
struct ControlsSubPanel {
    bounds: Bounds,
    visible: bool,
    title_bar: TitleBar,
    binding_buttons: Vec<RectButton>,
    listening_for: Option<usize>,
    bindings: KeyBindings,
    btn_close: RectButton,
    pending_actions: Vec<WidgetAction>,
    /// Controller focus index. 0..N-1 = binding buttons, N = Close.
    controller_focused: Option<usize>,
}

impl ControlsSubPanel {
    /// Creates a new controls sub-panel positioned at the given origin.
    ///
    /// # Arguments
    ///
    /// * `origin_x` - Left edge of the sub-panel.
    /// * `origin_y` - Top edge of the sub-panel.
    /// * `width` - Panel width.
    ///
    /// # Returns
    ///
    /// A new `ControlsSubPanel`, initially hidden.
    fn new(origin_x: i32, origin_y: i32, width: u32) -> Self {
        let btn_x = origin_x + width as i32 - H_INSET - CT_BTN_W as i32;
        let close_x = origin_x + H_INSET;
        let close_w = CONTROL_W.min(width.saturating_sub(H_INSET as u32 * 2));
        let close_y = origin_y + CT_PANEL_H as i32 - BTN_H as i32 - 8;
        let bindings = KeyBindings::default();
        let binding_buttons = KeybindAction::ALL
            .iter()
            .enumerate()
            .map(|(index, action)| {
                let y = origin_y + CT_Y_FIRST_ROW + CT_ROW_H * index as i32 + 2;
                RectButton::new(Bounds::new(btn_x, y, CT_BTN_W, BTN_H), btn_bg())
                    .with_label(&keybinding_button_label(&bindings, *action), 0)
                    .with_border(btn_border())
            })
            .collect();
        Self {
            bounds: Bounds::new(origin_x, origin_y, width, CT_PANEL_H),
            visible: false,
            title_bar: TitleBar::new_static("Keybindings", origin_x, origin_y, width),
            binding_buttons,
            listening_for: None,
            bindings,
            btn_close: RectButton::new(Bounds::new(close_x, close_y, close_w, BTN_H), btn_bg())
                .with_label("Close", 0)
                .with_border(btn_border()),
            pending_actions: Vec::new(),
            controller_focused: None,
        }
    }

    /// Returns the total number of focusable elements (binding buttons + close).
    fn focusable_count(&self) -> usize {
        self.binding_buttons.len() + 1
    }

    /// Applies controller focus highlighting.
    fn apply_controller_focus(&mut self) {
        let f = self.controller_focused;
        for (i, btn) in self.binding_buttons.iter_mut().enumerate() {
            btn.set_hovered(f == Some(i));
        }
        self.btn_close
            .set_hovered(f == Some(self.binding_buttons.len()));
    }

    /// Loads widget values from the data snapshot.
    fn sync_state(&mut self, data: &SettingsPanelData) {
        self.bindings = data.key_bindings.clone();
        self.cancel_listening();
    }

    /// Rebuilds the button labels from the current bindings.
    fn refresh_button_labels(&mut self) {
        for (index, action) in KeybindAction::ALL.iter().enumerate() {
            if let Some(button) = self.binding_buttons.get_mut(index) {
                button.set_label(&keybinding_button_label(&self.bindings, *action));
            }
        }
    }

    /// Cancels any in-progress key listening state and restores labels.
    fn cancel_listening(&mut self) {
        self.listening_for = None;
        self.refresh_button_labels();
    }

    /// Marks the panel visible and resets transient input state.
    fn show(&mut self) {
        self.visible = true;
        self.cancel_listening();
    }

    /// Hides the panel and clears transient input state.
    fn hide(&mut self) {
        self.visible = false;
        self.cancel_listening();
    }

    /// Returns whether a key is suitable for binding.
    fn is_bindable_key(keycode: Keycode) -> bool {
        !matches!(
            keycode,
            Keycode::LCtrl
                | Keycode::RCtrl
                | Keycode::LShift
                | Keycode::RShift
                | Keycode::LAlt
                | Keycode::RAlt
                | Keycode::LGui
                | Keycode::RGui
                | Keycode::CapsLock
                | Keycode::NumLockClear
                | Keycode::ScrollLock
        )
    }

    /// Shifts all widgets by a pixel delta.
    fn shift_all(&mut self, dx: i32, dy: i32) {
        self.bounds.x += dx;
        self.bounds.y += dy;
        self.title_bar
            .set_bar_position(self.bounds.x, self.bounds.y);
        for button in &mut self.binding_buttons {
            shift(button, dx, dy);
        }
        shift(&mut self.btn_close, dx, dy);
    }

    /// Returns whether the title bar close button was pressed.
    fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Handles a UI event. Returns `Consumed` if the sub-panel ate it.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        if let Some(index) = self.listening_for {
            if let UiEvent::KeyDown { keycode, modifiers } = event {
                if *keycode == Keycode::Escape {
                    self.cancel_listening();
                    return EventResponse::Consumed;
                }

                if Self::is_bindable_key(*keycode) {
                    let binding = KeyBinding::new(*keycode, *modifiers);
                    let action = KeybindAction::ALL[index];
                    self.bindings.set_binding(action, binding);
                    self.cancel_listening();
                    self.pending_actions
                        .push(WidgetAction::UpdateKeyBinding { action, binding });
                    return EventResponse::Consumed;
                }

                return EventResponse::Consumed;
            }

            match event {
                UiEvent::TextInput { .. } => return EventResponse::Consumed,
                UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. }
                    if self.bounds.contains_point(*x, *y) =>
                {
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        let (tb_resp, _drag) = self.title_bar.handle_event(event);
        if self.was_close_requested() {
            self.hide();
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Controller navigation.
        match event {
            UiEvent::NavNext => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => 0,
                    Some(i) => (i + 1) % count,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => count - 1,
                    Some(0) => count - 1,
                    Some(i) => i - 1,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                let close_idx = self.binding_buttons.len();
                match self.controller_focused {
                    Some(i) if i < close_idx => {
                        // Enter listening mode for this binding.
                        self.listening_for = Some(i);
                        if let Some(btn) = self.binding_buttons.get_mut(i) {
                            btn.set_label("Press a key...");
                        }
                    }
                    Some(i) if i == close_idx => {
                        self.hide();
                        self.controller_focused = None;
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                self.hide();
                self.controller_focused = None;
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if self.btn_close.handle_event(event) == EventResponse::Consumed {
            self.hide();
            return EventResponse::Consumed;
        }

        for (index, button) in self.binding_buttons.iter_mut().enumerate() {
            if button.handle_event(event) == EventResponse::Consumed {
                self.listening_for = Some(index);
                if let Some(active_button) = self.binding_buttons.get_mut(index) {
                    active_button.set_label("Press a key...");
                }
                return EventResponse::Consumed;
            }
        }

        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    /// Renders the sub-panel and its children.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        draw_sub_panel_frame(ctx, &self.bounds, SUB_PANEL_BG, BORDER_COLOR)?;
        self.title_bar.render(ctx)?;

        let label_x = self.bounds.x + H_INSET;
        for (index, action) in KeybindAction::ALL.iter().enumerate() {
            let y = self.bounds.y + CT_Y_FIRST_ROW + CT_ROW_H * index as i32;
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                0,
                action.label(),
                label_x,
                y + 3,
                font_cache::TextStyle::default(),
            )?;

            if let Some(button) = self.binding_buttons.get_mut(index) {
                button.render(ctx)?;
            }
        }

        self.btn_close.render(ctx)?;

        Ok(())
    }

    /// Drains pending actions.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

// ===========================================================================
// ControllerBindingsSubPanel
// ===========================================================================

/// Sub-panel for controller button → skill-bar slot bindings.
///
/// Displays 9 rows (skill-bar slots 1–9), each with a label and a clickable
/// button showing the currently bound controller button. Clicking a button
/// enters "listening" mode; the next controller button press is captured and
/// stored as the binding.
struct ControllerBindingsSubPanel {
    bounds: Bounds,
    visible: bool,
    title_bar: TitleBar,
    binding_buttons: Vec<RectButton>,
    /// Which slot index (0–8) is currently listening for a controller press.
    listening_for: Option<usize>,
    bindings: ControllerBindings,
    btn_close: RectButton,
    pending_actions: Vec<WidgetAction>,
    /// Controller focus index. 0..8 = slot buttons, 9 = Close.
    controller_focused: Option<usize>,
    /// First line of the static hint label ("Bindings must be set using").
    lbl_hint: Label,
    /// Second line of the static hint label ("left or right triggers and a button").
    lbl_hint2: Label,
    /// Validation-error label shown when an invalid binding attempt is made.
    lbl_error: Label,
}

impl ControllerBindingsSubPanel {
    /// Creates a new controller bindings sub-panel positioned at the given
    /// origin.
    ///
    /// # Arguments
    ///
    /// * `origin_x` - Left edge of the sub-panel.
    /// * `origin_y` - Top edge of the sub-panel.
    /// * `width` - Panel width.
    ///
    /// # Returns
    ///
    /// A new `ControllerBindingsSubPanel`, initially hidden.
    fn new(origin_x: i32, origin_y: i32, width: u32) -> Self {
        let btn_x = origin_x + width as i32 - H_INSET - CB_BTN_W as i32;
        let close_x = origin_x + H_INSET;
        let close_w = CONTROL_W.min(width.saturating_sub(H_INSET as u32 * 2));
        let close_y = origin_y + CB_PANEL_H as i32 - BTN_H as i32 - 8;
        let label_x = origin_x + H_INSET;
        let binding_buttons = (0..CONTROLLER_BIND_SLOTS)
            .map(|index| {
                let y = origin_y + CB_Y_FIRST_ROW + CB_ROW_H * index as i32 + 2;
                RectButton::new(Bounds::new(btn_x, y, CB_BTN_W, BTN_H), btn_bg())
                    .with_label("Unbound", 0)
                    .with_border(btn_border())
            })
            .collect();
        Self {
            bounds: Bounds::new(origin_x, origin_y, width, CB_PANEL_H),
            visible: false,
            title_bar: TitleBar::new_static("Controller Bindings", origin_x, origin_y, width),
            binding_buttons,
            listening_for: None,
            bindings: ControllerBindings::default(),
            btn_close: RectButton::new(Bounds::new(close_x, close_y, close_w, BTN_H), btn_bg())
                .with_label("Close", 0)
                .with_border(btn_border()),
            pending_actions: Vec::new(),
            controller_focused: None,
            lbl_hint: Label::new(
                "Bindings must be set using",
                0,
                label_x,
                origin_y + CB_Y_HINT,
            ),
            lbl_hint2: Label::new(
                "left or right triggers and a button",
                0,
                label_x,
                origin_y + CB_Y_HINT2,
            ),
            lbl_error: Label::new("", 0, label_x, origin_y + CB_Y_ERROR),
        }
    }

    /// Returns the total number of focusable elements (slot buttons + close).
    fn focusable_count(&self) -> usize {
        self.binding_buttons.len() + 1
    }

    /// Applies controller focus highlighting.
    fn apply_controller_focus(&mut self) {
        let f = self.controller_focused;
        for (i, btn) in self.binding_buttons.iter_mut().enumerate() {
            btn.set_hovered(f == Some(i));
        }
        self.btn_close
            .set_hovered(f == Some(self.binding_buttons.len()));
    }

    /// Loads widget values from the current controller bindings.
    ///
    /// # Arguments
    ///
    /// * `bindings` - The current controller bindings to display.
    fn sync_state(&mut self, bindings: &ControllerBindings) {
        self.bindings = bindings.clone();
        self.cancel_listening();
    }

    /// Rebuilds button labels from the current bindings.
    fn refresh_button_labels(&mut self) {
        for slot in 0..CONTROLLER_BIND_SLOTS {
            if let Some(button) = self.binding_buttons.get_mut(slot) {
                let label = self
                    .bindings
                    .get(slot)
                    .map(|b| b.label())
                    .unwrap_or("Unbound");
                button.set_label(label);
            }
        }
    }

    /// Cancels any in-progress listening state and restores labels.
    fn cancel_listening(&mut self) {
        self.listening_for = None;
        self.lbl_error.set_text("");
        self.refresh_button_labels();
    }

    /// Marks the panel visible and resets transient input state.
    fn show(&mut self) {
        self.visible = true;
        self.cancel_listening();
    }

    /// Hides the panel and clears transient input state.
    fn hide(&mut self) {
        self.visible = false;
        self.cancel_listening();
    }

    /// Records a captured controller button press for the active slot.
    ///
    /// Rejects the button if it is not a trigger combo (i.e. does not involve
    /// LT or RT). On rejection, an error message is shown in the panel and the
    /// listening state is preserved so the user can try again.
    ///
    /// # Arguments
    ///
    /// * `button` - The controller button that was pressed.
    pub fn capture_controller_button(&mut self, button: ControllerButton) {
        if let Some(slot) = self.listening_for {
            if !button.is_trigger_combo() {
                // Reject: must include a trigger modifier.
                self.lbl_error
                    .set_text("Must use LT or RT! Try again or press Escape.");
                // Restore the button label so the slot still shows "Press btn..."
                if let Some(btn) = self.binding_buttons.get_mut(slot) {
                    btn.set_label("Press btn...");
                }
                return;
            }
            self.lbl_error.set_text("");
            self.bindings.set(slot, Some(button));
            self.pending_actions
                .push(WidgetAction::UpdateControllerBinding {
                    slot: slot as u8,
                    button: Some(button),
                });
            self.cancel_listening();
        }
    }

    /// Returns `true` if the sub-panel is currently listening for a
    /// controller button press.
    ///
    /// # Returns
    ///
    /// * `true` when `is_listening` succeeds or the condition is met, otherwise `false`.
    pub fn is_listening(&self) -> bool {
        self.listening_for.is_some()
    }

    /// Returns the currently controller-focused binding slot index, if one
    /// is highlighted and it is a binding row (not the Close button).
    ///
    /// # Returns
    ///
    /// * `Some(slot)` — the 0-based binding slot index that has focus.
    /// * `None` — no binding slot is focused (or the Close button is focused).
    fn focused_binding_slot(&self) -> Option<usize> {
        if !self.visible {
            return None;
        }
        match self.controller_focused {
            Some(i) if i < self.binding_buttons.len() => Some(i),
            _ => None,
        }
    }

    /// Clears the controller binding for the given slot and emits the
    /// corresponding widget action so the caller can persist the change.
    ///
    /// # Arguments
    ///
    /// * `slot` - The 0-based binding slot index to clear.
    fn clear_binding(&mut self, slot: usize) {
        self.bindings.set(slot, None);
        self.pending_actions
            .push(WidgetAction::UpdateControllerBinding {
                slot: slot as u8,
                button: None,
            });
        self.refresh_button_labels();
    }

    /// Shifts all widgets by a pixel delta.
    fn shift_all(&mut self, dx: i32, dy: i32) {
        self.bounds.x += dx;
        self.bounds.y += dy;
        self.title_bar
            .set_bar_position(self.bounds.x, self.bounds.y);
        for button in &mut self.binding_buttons {
            shift(button, dx, dy);
        }
        shift(&mut self.btn_close, dx, dy);
        shift(&mut self.lbl_hint, dx, dy);
        shift(&mut self.lbl_hint2, dx, dy);
        shift(&mut self.lbl_error, dx, dy);
    }

    /// Returns whether the title bar close button was pressed.
    fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Handles a UI event. Returns `Consumed` if the sub-panel ate it.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        // While listening, consume all keyboard events (the actual binding
        // capture happens via `capture_controller_button` called from the
        // scene, not from the widget event path).
        if self.listening_for.is_some() {
            match event {
                UiEvent::KeyDown { keycode, .. } => {
                    if *keycode == Keycode::Escape {
                        self.cancel_listening();
                        return EventResponse::Consumed;
                    }
                    // Swallow other keys while listening.
                    return EventResponse::Consumed;
                }
                UiEvent::TextInput { .. } => return EventResponse::Consumed,
                UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. }
                    if self.bounds.contains_point(*x, *y) =>
                {
                    // Click inside panel cancels listening.
                    self.cancel_listening();
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        let (tb_resp, _drag) = self.title_bar.handle_event(event);
        if self.was_close_requested() {
            self.hide();
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Controller navigation.
        match event {
            UiEvent::NavNext => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => 0,
                    Some(i) => (i + 1) % count,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => count - 1,
                    Some(0) => count - 1,
                    Some(i) => i - 1,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                let close_idx = self.binding_buttons.len();
                match self.controller_focused {
                    Some(i) if i < close_idx => {
                        // Enter listening mode for this slot.
                        self.listening_for = Some(i);
                        if let Some(btn) = self.binding_buttons.get_mut(i) {
                            btn.set_label("Press btn...");
                        }
                    }
                    Some(i) if i == close_idx => {
                        self.hide();
                        self.controller_focused = None;
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                if self.listening_for.is_some() {
                    self.cancel_listening();
                } else {
                    self.hide();
                    self.controller_focused = None;
                }
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if self.btn_close.handle_event(event) == EventResponse::Consumed {
            self.hide();
            return EventResponse::Consumed;
        }

        for (index, button) in self.binding_buttons.iter_mut().enumerate() {
            if button.handle_event(event) == EventResponse::Consumed {
                self.listening_for = Some(index);
                if let Some(active_button) = self.binding_buttons.get_mut(index) {
                    active_button.set_label("Press btn...");
                }
                return EventResponse::Consumed;
            }
        }

        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    /// Renders the sub-panel and its children.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        draw_sub_panel_frame(ctx, &self.bounds, SUB_PANEL_BG, BORDER_COLOR)?;
        self.title_bar.render(ctx)?;
        self.lbl_hint.render(ctx)?;
        self.lbl_hint2.render(ctx)?;
        self.lbl_error.render(ctx)?;

        let label_x = self.bounds.x + H_INSET;
        for slot in 0..CONTROLLER_BIND_SLOTS {
            let y = self.bounds.y + CB_Y_FIRST_ROW + CB_ROW_H * slot as i32;
            let slot_label = format!("Slot {}", slot + 1);
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                0,
                &slot_label,
                label_x,
                y + 3,
                font_cache::TextStyle::default(),
            )?;

            if let Some(button) = self.binding_buttons.get_mut(slot) {
                button.render(ctx)?;
            }
        }

        self.btn_close.render(ctx)?;

        Ok(())
    }

    /// Drains pending actions.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

// ===========================================================================
// MouseSettingsSubPanel
// ===========================================================================

/// Sub-panel for mouse button modifier bindings.
///
/// Displays one row for each supported modifier target. Clicking a binding
/// button enters listening mode; the owning scene captures the next extra
/// mouse-button press from raw SDL events and forwards it here.
struct MouseSettingsSubPanel {
    bounds: Bounds,
    visible: bool,
    title_bar: TitleBar,
    binding_buttons: Vec<RectButton>,
    clear_buttons: Vec<RectButton>,
    listening_for: Option<MouseModifier>,
    bindings: MouseModifierBindings,
    btn_close: RectButton,
    pending_actions: Vec<WidgetAction>,
    /// Controller focus index. 0..2 = modifier binding buttons,
    /// 3..5 = clear buttons, 6 = Close.
    controller_focused: Option<usize>,
    lbl_hint: Label,
    lbl_hint2: Label,
}

impl MouseSettingsSubPanel {
    /// Creates a new mouse settings sub-panel positioned at the given origin.
    ///
    /// # Arguments
    ///
    /// * `origin_x` - Left edge of the sub-panel.
    /// * `origin_y` - Top edge of the sub-panel.
    /// * `width` - Panel width.
    ///
    /// # Returns
    ///
    /// A new `MouseSettingsSubPanel`, initially hidden.
    fn new(origin_x: i32, origin_y: i32, width: u32) -> Self {
        let clear_x = origin_x + width as i32 - H_INSET - MS_CLEAR_BTN_W as i32;
        let bind_x = clear_x - 6 - MS_BIND_BTN_W as i32;
        let close_x = origin_x + H_INSET;
        let close_w = CONTROL_W.min(width.saturating_sub(H_INSET as u32 * 2));
        let close_y = origin_y + MS_PANEL_H as i32 - BTN_H as i32 - 8;
        let label_x = origin_x + H_INSET;

        let binding_buttons = MouseModifier::ALL
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let y = origin_y + MS_Y_FIRST_ROW + MS_ROW_H * index as i32 + 2;
                RectButton::new(Bounds::new(bind_x, y, MS_BIND_BTN_W, BTN_H), btn_bg())
                    .with_label("Unbound", 0)
                    .with_border(btn_border())
            })
            .collect();
        let clear_buttons = MouseModifier::ALL
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let y = origin_y + MS_Y_FIRST_ROW + MS_ROW_H * index as i32 + 2;
                RectButton::new(Bounds::new(clear_x, y, MS_CLEAR_BTN_W, BTN_H), btn_bg())
                    .with_label("Clear", 0)
                    .with_border(btn_border())
            })
            .collect();

        Self {
            bounds: Bounds::new(origin_x, origin_y, width, MS_PANEL_H),
            visible: false,
            title_bar: TitleBar::new_static("Mouse Settings", origin_x, origin_y, width),
            binding_buttons,
            clear_buttons,
            listening_for: None,
            bindings: MouseModifierBindings::default(),
            btn_close: RectButton::new(Bounds::new(close_x, close_y, close_w, BTN_H), btn_bg())
                .with_label("Close", 0)
                .with_border(btn_border()),
            pending_actions: Vec::new(),
            controller_focused: None,
            lbl_hint: Label::new(
                "Bind any extra mouse button to",
                0,
                label_x,
                origin_y + MS_Y_HINT,
            ),
            lbl_hint2: Label::new(
                "act as Ctrl/Shift/Alt while held",
                0,
                label_x,
                origin_y + MS_Y_HINT2,
            ),
        }
    }

    /// Returns the total number of focusable elements.
    fn focusable_count(&self) -> usize {
        self.binding_buttons.len() + self.clear_buttons.len() + 1
    }

    /// Applies controller focus highlighting.
    fn apply_controller_focus(&mut self) {
        let focused = self.controller_focused;
        let binding_count = self.binding_buttons.len();
        let clear_count = self.clear_buttons.len();
        for (index, button) in self.binding_buttons.iter_mut().enumerate() {
            button.set_hovered(focused == Some(index));
        }
        for (index, button) in self.clear_buttons.iter_mut().enumerate() {
            button.set_hovered(focused == Some(binding_count + index));
        }
        self.btn_close
            .set_hovered(focused == Some(binding_count + clear_count));
    }

    /// Loads widget values from the current mouse modifier bindings.
    ///
    /// # Arguments
    ///
    /// * `bindings` - Current mouse modifier bindings to display.
    fn sync_state(&mut self, bindings: &MouseModifierBindings) {
        self.bindings = bindings.clone();
        self.cancel_listening();
    }

    /// Rebuilds binding button labels from the current bindings.
    fn refresh_button_labels(&mut self) {
        for (index, modifier) in MouseModifier::ALL.iter().enumerate() {
            if let Some(button) = self.binding_buttons.get_mut(index) {
                button.set_label(self.bindings.button_label(*modifier));
            }
        }
    }

    /// Cancels any in-progress listening state and restores labels.
    fn cancel_listening(&mut self) {
        self.listening_for = None;
        self.refresh_button_labels();
    }

    /// Marks the panel visible and resets transient input state.
    fn show(&mut self) {
        self.visible = true;
        self.cancel_listening();
    }

    /// Hides the panel and clears transient input state.
    fn hide(&mut self) {
        self.visible = false;
        self.cancel_listening();
    }

    /// Records a captured extra mouse-button press for the active modifier.
    ///
    /// # Arguments
    ///
    /// * `button` - Extra mouse button that was pressed.
    fn capture_mouse_button(&mut self, button: ExtraMouseButton) {
        if let Some(modifier) = self.listening_for {
            self.bindings.set(modifier, Some(button));
            self.pending_actions
                .push(WidgetAction::UpdateMouseModifierBinding {
                    modifier,
                    button: Some(button),
                });
            self.cancel_listening();
        }
    }

    /// Returns `true` if the panel is waiting for an extra mouse-button press.
    ///
    /// # Returns
    ///
    /// * `true` when a binding row is listening, otherwise `false`.
    fn is_listening(&self) -> bool {
        self.listening_for.is_some()
    }

    /// Clears the binding for a modifier row and emits the update action.
    ///
    /// # Arguments
    ///
    /// * `modifier` - Modifier target to clear.
    fn clear_binding(&mut self, modifier: MouseModifier) {
        self.bindings.set(modifier, None);
        self.pending_actions
            .push(WidgetAction::UpdateMouseModifierBinding {
                modifier,
                button: None,
            });
        self.refresh_button_labels();
    }

    /// Shifts all widgets by a pixel delta.
    fn shift_all(&mut self, dx: i32, dy: i32) {
        self.bounds.x += dx;
        self.bounds.y += dy;
        self.title_bar
            .set_bar_position(self.bounds.x, self.bounds.y);
        for button in &mut self.binding_buttons {
            shift(button, dx, dy);
        }
        for button in &mut self.clear_buttons {
            shift(button, dx, dy);
        }
        shift(&mut self.btn_close, dx, dy);
        shift(&mut self.lbl_hint, dx, dy);
        shift(&mut self.lbl_hint2, dx, dy);
    }

    /// Returns whether the title bar close button was pressed.
    fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Handles a UI event. Returns `Consumed` if the sub-panel ate it.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        if self.listening_for.is_some() {
            match event {
                UiEvent::KeyDown { keycode, .. } => {
                    if *keycode == Keycode::Escape {
                        self.cancel_listening();
                    }
                    return EventResponse::Consumed;
                }
                UiEvent::TextInput { .. } => return EventResponse::Consumed,
                UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. }
                    if self.bounds.contains_point(*x, *y) =>
                {
                    self.cancel_listening();
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        let (tb_resp, _drag) = self.title_bar.handle_event(event);
        if self.was_close_requested() {
            self.hide();
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        match event {
            UiEvent::NavNext => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => 0,
                    Some(index) => (index + 1) % count,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                let count = self.focusable_count();
                self.controller_focused = Some(match self.controller_focused {
                    None => count - 1,
                    Some(0) => count - 1,
                    Some(index) => index - 1,
                });
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                let binding_count = self.binding_buttons.len();
                let clear_count = self.clear_buttons.len();
                match self.controller_focused {
                    Some(index) if index < binding_count => {
                        let modifier = MouseModifier::ALL[index];
                        self.listening_for = Some(modifier);
                        if let Some(button) = self.binding_buttons.get_mut(index) {
                            button.set_label("Press Mouse");
                        }
                    }
                    Some(index) if index < binding_count + clear_count => {
                        let modifier = MouseModifier::ALL[index - binding_count];
                        self.clear_binding(modifier);
                    }
                    Some(index) if index == binding_count + clear_count => {
                        self.hide();
                        self.controller_focused = None;
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                if self.listening_for.is_some() {
                    self.cancel_listening();
                } else {
                    self.hide();
                    self.controller_focused = None;
                }
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        if self.btn_close.handle_event(event) == EventResponse::Consumed {
            self.hide();
            return EventResponse::Consumed;
        }

        for (index, button) in self.binding_buttons.iter_mut().enumerate() {
            if button.handle_event(event) == EventResponse::Consumed {
                let modifier = MouseModifier::ALL[index];
                self.listening_for = Some(modifier);
                if let Some(active_button) = self.binding_buttons.get_mut(index) {
                    active_button.set_label("Press Mouse");
                }
                return EventResponse::Consumed;
            }
        }

        for (index, button) in self.clear_buttons.iter_mut().enumerate() {
            if button.handle_event(event) == EventResponse::Consumed {
                self.clear_binding(MouseModifier::ALL[index]);
                return EventResponse::Consumed;
            }
        }

        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    /// Renders the sub-panel and its children.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        draw_sub_panel_frame(ctx, &self.bounds, SUB_PANEL_BG, BORDER_COLOR)?;
        self.title_bar.render(ctx)?;
        self.lbl_hint.render(ctx)?;
        self.lbl_hint2.render(ctx)?;

        let label_x = self.bounds.x + H_INSET;
        for (index, modifier) in MouseModifier::ALL.iter().enumerate() {
            let y = self.bounds.y + MS_Y_FIRST_ROW + MS_ROW_H * index as i32;
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                0,
                modifier.label(),
                label_x,
                y + 3,
                font_cache::TextStyle::default(),
            )?;

            if let Some(button) = self.binding_buttons.get_mut(index) {
                button.render(ctx)?;
            }
            if let Some(button) = self.clear_buttons.get_mut(index) {
                button.render(ctx)?;
            }
        }

        self.btn_close.render(ctx)?;

        Ok(())
    }

    /// Drains pending actions.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

// ===========================================================================
// Data snapshot
// ===========================================================================

/// Snapshot of current settings values used to populate the panel when it
/// opens.
///
/// Built by the owning scene and passed to [`SettingsPanel::sync_state`].
pub struct SettingsPanelData {
    /// Whether shadow rendering is enabled.
    pub shadows_enabled: bool,
    /// Whether spell visual effects are rendered.
    pub spell_effects_enabled: bool,
    /// Selected world lighting renderer.
    pub lighting_mode: LightingMode,
    /// Whether weather / ambient particle effects are rendered.
    pub weather_enabled: bool,
    /// Weather intensity multiplier (0.0 = off, 1.0 = full server intensity).
    pub weather_intensity: f32,
    /// In-game HUD scale factor (`0.5..=1.0`).
    pub ui_scale: f32,
    /// Crisp UI scales the current display supports (ascending). The UI Scale
    /// slider snaps to these and is disabled when there is only one.
    pub ui_scale_steps: Vec<f32>,
    /// Whether overhead player names are shown.
    pub show_names: bool,
    /// Whether overhead health percentages are shown.
    pub show_health_pct: bool,
    /// Whether danger glyphs are shown for hostile NPCs.
    pub show_danger_glyphs: bool,
    /// Whether walls are hidden.
    pub hide_walls: bool,
    /// Whether the chat box fades out after a period of inactivity.
    pub chat_auto_hide: bool,
    /// Whether context-sensitive helper text is shown near the cursor.
    pub show_helper_text: bool,
    /// Whether helper text is replaced with the cursor's logical screen position.
    pub show_positions: bool,
    /// Master volume (0.0–1.0).
    pub master_volume: f32,
    /// Whether background music is enabled.
    pub music_enabled: bool,
    /// Current display mode.
    pub display_mode: DisplayMode,
    /// Whether pixel-perfect (integer) scaling is active.
    pub pixel_perfect_scaling: bool,
    /// Whether VSync is enabled.
    pub vsync_enabled: bool,
    /// Latest network round-trip time, if available.
    pub last_rtt_ms: Option<u32>,
    /// Whether the performance profiler is currently running.
    pub profiler_active: bool,
    /// Seconds remaining on the profiler, if active.
    pub profiler_remaining_secs: Option<u64>,
    /// Current keyboard bindings for control actions.
    pub key_bindings: KeyBindings,
    /// Current controller button bindings for skill-bar slots.
    pub controller_bindings: ControllerBindings,
    /// Current mouse button modifier bindings.
    pub mouse_modifier_bindings: MouseModifierBindings,
    /// Whether grave auto-loot is enabled for the active character.
    pub autoloot_enabled: bool,
    /// Grave auto-loot category configuration for the active character.
    pub autoloot: AutolootConfig,
    /// Active compass debug override target, if any.
    pub compass_debug_target: Option<(u16, u16)>,
}

impl SettingsPanelData {
    /// Fills the display-dependent fields (available UI scales) from the
    /// current frame's display metrics.
    ///
    /// # Arguments
    ///
    /// * `metrics` - Display metrics published by the main loop.
    ///
    /// # Returns
    ///
    /// * The updated snapshot.
    pub fn with_display_metrics(mut self, metrics: DisplayMetrics) -> Self {
        self.ui_scale_steps = metrics.allowed_ui_scales();
        self
    }

    /// Builds a snapshot from persisted settings, with no live diagnostics
    /// (ping/profiler) data.
    ///
    /// # Arguments
    ///
    /// * `settings` - Current user settings.
    ///
    /// # Returns
    ///
    /// * A snapshot suitable for [`SettingsPanel::sync_state`].
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            shadows_enabled: settings.shadows_enabled,
            spell_effects_enabled: settings.spell_effects_enabled,
            lighting_mode: settings.lighting_mode,
            weather_enabled: settings.weather_enabled,
            weather_intensity: settings.weather_intensity,
            ui_scale: settings.ui_scale,
            ui_scale_steps: vec![crate::constants::UI_SCALE_MAX],
            show_names: settings.show_names,
            show_health_pct: settings.show_proz,
            show_danger_glyphs: settings.show_danger_glyphs,
            hide_walls: settings.hide,
            chat_auto_hide: settings.chat_auto_hide,
            show_helper_text: settings.show_helper_text,
            show_positions: settings.show_positions,
            master_volume: settings.master_volume,
            music_enabled: settings.music_enabled,
            display_mode: settings.display_mode,
            pixel_perfect_scaling: settings.pixel_perfect_scaling,
            vsync_enabled: settings.vsync_enabled,
            last_rtt_ms: None,
            profiler_active: false,
            profiler_remaining_secs: None,
            key_bindings: settings.character.key_bindings.clone(),
            controller_bindings: settings.character.controller_bindings.clone(),
            mouse_modifier_bindings: settings.character.mouse_modifier_bindings.clone(),
            autoloot_enabled: settings.character.auto_loot_graves,
            autoloot: settings.character.autoloot,
            compass_debug_target: None,
        }
    }
}

// ===========================================================================
// SettingsPanel (main panel)
// ===========================================================================

/// The settings / options HUD panel.
///
/// Presents a compact menu of category buttons (Display,
/// Diagnostics, Controls), an inline volume slider, and session controls
/// (Disconnect, Quit, Return to Game). Each category button opens a
/// sub-panel that overlaps the main panel content.
pub struct SettingsPanel {
    bounds: Bounds,
    bg_color: Color,
    border_color: Color,
    visible: bool,
    pending_actions: Vec<WidgetAction>,

    /// Draggable title bar.
    title_bar: TitleBar,

    // --- Category buttons ---
    btn_display: RectButton,
    btn_diagnostics: RectButton,
    btn_controls: RectButton,
    btn_controller: RectButton,
    btn_mouse: RectButton,
    btn_autoloot: RectButton,

    // --- Inline volume / music ---
    sld_volume: Slider,
    chk_music: Checkbox,

    // --- Session buttons ---
    btn_disconnect: RectButton,
    btn_quit: RectButton,
    btn_return: RectButton,
    /// Confirmation dialog shown before quitting.
    quit_dialog: QuitConfirmDialog,

    // --- Sub-panels ---
    active_sub_panel: Option<SettingsSubPanel>,
    sub_display: DisplaySettingsSubPanel,
    sub_diagnostics: DiagnosticsSubPanel,
    sub_controls: ControlsSubPanel,
    sub_controller: ControllerBindingsSubPanel,
    sub_mouse: MouseSettingsSubPanel,
    sub_autoloot: AutolootSettingsSubPanel,

    /// Controller focus index into the focusable elements list, if any.
    /// Order: 0=Display, 1=Diagnostics, 2=Controls, 3=Controller,
    ///        4=Mouse, 5=Autoloot, 6=Volume, 7=Disconnect, 8=Quit, 9=Return,
    ///        10=Music.
    controller_focused: Option<usize>,
    /// `true` when the controller is actively adjusting the volume slider
    /// (entered via NavConfirm on index 6, exited via NavConfirm or NavBack).
    volume_adjusting: bool,
    /// Reduced pre-game mode: only Display, Volume and Close are available.
    pregame: bool,
}

impl SettingsPanel {
    /// Creates a new settings panel with all child controls laid out
    /// relative to the given bounds.
    ///
    /// # Arguments
    ///
    /// * `bounds` - Position and size of the panel.
    /// * `bg_color` - Semi-transparent background color.
    ///
    /// # Returns
    ///
    /// A new `SettingsPanel`, initially hidden.
    pub fn new(bounds: Bounds, bg_color: Color) -> Self {
        let x = bounds.x + H_INSET;
        let w = CONTROL_W.min(bounds.width.saturating_sub(H_INSET as u32 * 2));
        let half_w = (w.saturating_sub(10)) / 2;

        let (display_x, display_y) = clamped_sub_panel_origin(&bounds, bounds.width, DS_PANEL_H);
        let (diagnostics_x, diagnostics_y) =
            clamped_sub_panel_origin(&bounds, bounds.width, DG_PANEL_H);
        let (controls_x, controls_y) = clamped_sub_panel_origin(&bounds, bounds.width, CT_PANEL_H);
        let (controller_x, controller_y) =
            clamped_sub_panel_origin(&bounds, bounds.width, CB_PANEL_H);
        let (mouse_x, mouse_y) = clamped_sub_panel_origin(&bounds, bounds.width, MS_PANEL_H);
        let (autoloot_x, autoloot_y) = clamped_sub_panel_origin(&bounds, bounds.width, AL_PANEL_H);

        Self {
            bounds,
            bg_color,
            border_color: BORDER_COLOR,
            visible: false,
            pending_actions: Vec::new(),

            title_bar: TitleBar::new("Settings", bounds.x, bounds.y, bounds.width),

            btn_display: RectButton::new(
                Bounds::new(x, bounds.y + Y_DISPLAY_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Display", 0)
            .with_border(btn_border()),

            btn_diagnostics: RectButton::new(
                Bounds::new(x, bounds.y + Y_DIAG_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Diagnostics", 0)
            .with_border(btn_border()),

            btn_controls: RectButton::new(
                Bounds::new(x, bounds.y + Y_CONTROLS_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Keybindings", 0)
            .with_border(btn_border()),

            btn_controller: RectButton::new(
                Bounds::new(x, bounds.y + Y_CONTROLLER_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Controller", 0)
            .with_border(btn_border()),

            btn_mouse: RectButton::new(Bounds::new(x, bounds.y + Y_MOUSE_BTN, w, BTN_H), btn_bg())
                .with_label("Mouse Settings", 0)
                .with_border(btn_border()),

            btn_autoloot: RectButton::new(
                Bounds::new(x, bounds.y + Y_AUTOLOOT_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Autoloot Settings", 0)
            .with_border(btn_border()),

            sld_volume: Slider::new(
                Bounds::new(x, bounds.y + Y_VOLUME, w, ROW_H as u32),
                "Volume",
                0.0,
                1.0,
                1.0,
                0,
            ),
            chk_music: Checkbox::new(
                Bounds::new(x, bounds.y + Y_MUSIC, w, ROW_H as u32),
                "Enable Music",
                0,
            ),

            btn_disconnect: RectButton::new(
                Bounds::new(x, bounds.y + Y_SESSION_BTNS, half_w, BTN_H),
                btn_bg(),
            )
            .with_label("Disconnect", 0)
            .with_border(btn_border()),
            btn_quit: RectButton::new(
                Bounds::new(
                    x + half_w as i32 + 10,
                    bounds.y + Y_SESSION_BTNS,
                    half_w,
                    BTN_H,
                ),
                btn_bg(),
            )
            .with_label("Quit", 0)
            .with_border(btn_border()),
            btn_return: RectButton::new(
                Bounds::new(x, bounds.y + Y_RETURN_BTN, w, BTN_H),
                btn_bg(),
            )
            .with_label("Return to Game", 0)
            .with_border(btn_border()),
            quit_dialog: QuitConfirmDialog::new(),

            active_sub_panel: None,
            sub_display: DisplaySettingsSubPanel::new(display_x, display_y, bounds.width),
            sub_diagnostics: DiagnosticsSubPanel::new(diagnostics_x, diagnostics_y, bounds.width),
            sub_controls: ControlsSubPanel::new(controls_x, controls_y, bounds.width),
            sub_controller: ControllerBindingsSubPanel::new(
                controller_x,
                controller_y,
                bounds.width,
            ),
            sub_mouse: MouseSettingsSubPanel::new(mouse_x, mouse_y, bounds.width),
            sub_autoloot: AutolootSettingsSubPanel::new(autoloot_x, autoloot_y, bounds.width),

            controller_focused: None,
            volume_adjusting: false,
            pregame: false,
        }
    }

    /// Creates the reduced pre-game settings panel (Display, Volume, Music, Close)
    /// used before a character is in the world.
    ///
    /// # Arguments
    ///
    /// * `x` - Left edge of the panel.
    /// * `y` - Top edge of the panel.
    /// * `width` - Panel width.
    /// * `bg_color` - Semi-transparent background color.
    ///
    /// # Returns
    ///
    /// A new pre-game `SettingsPanel`, initially hidden.
    pub fn new_pregame(x: i32, y: i32, width: u32, bg_color: Color) -> Self {
        let mut panel = Self::new(Bounds::new(x, y, width, PREGAME_SETTINGS_PANEL_H), bg_color);
        panel.pregame = true;
        panel.sld_volume.set_position(x + H_INSET, y + PG_Y_VOLUME);
        panel.chk_music.set_position(x + H_INSET, y + PG_Y_MUSIC);
        panel.btn_return.set_position(x + H_INSET, y + PG_Y_CLOSE);
        panel.btn_return.set_label("Close");
        panel
    }

    /// Toggles the panel's visibility.
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        if !self.visible {
            self.volume_adjusting = false;
            self.close_active_sub_panel();
            self.controller_focused = None;
        }
    }

    /// Closes the panel and any active sub-panel.
    pub fn close(&mut self) {
        self.visible = false;
        self.volume_adjusting = false;
        self.close_active_sub_panel();
        self.controller_focused = None;
    }

    /// Handles an Escape key press while the settings panel is open.
    ///
    /// Cancels an open quit confirmation dialog or active binding listener
    /// first; otherwise closes the settings panel.
    ///
    /// # Returns
    ///
    /// * `true` if the panel was visible and handled the Escape press, `false`
    ///   if the panel was already hidden.
    pub fn handle_escape(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        if self.quit_dialog.is_visible() {
            self.quit_dialog.hide();
            return true;
        }
        if self.sub_controls.listening_for.is_some() {
            self.sub_controls.cancel_listening();
            return true;
        }
        if self.sub_controller.is_listening() {
            self.sub_controller.cancel_listening();
            return true;
        }
        if self.sub_mouse.is_listening() {
            self.sub_mouse.cancel_listening();
            return true;
        }
        self.close();
        true
    }

    /// Opens the panel with the quit confirmation dialog showing.
    pub fn show_quit_confirm(&mut self) {
        self.visible = true;
        self.quit_dialog.center_on(&self.bounds);
        self.quit_dialog.show(ExitKind::Quit);
    }

    /// Returns whether the panel is currently visible.
    ///
    /// # Returns
    ///
    /// * `true` when `is_visible` succeeds or the condition is met, otherwise `false`.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Returns whether a settings text input currently has keyboard focus.
    ///
    /// # Returns
    ///
    /// * `true` while the user is typing into a visible settings field, in
    ///   which case keyboard hotkeys must not fire.
    pub fn has_text_focus(&self) -> bool {
        self.visible
            && self.active_sub_panel == Some(SettingsSubPanel::Diagnostics)
            && self.sub_diagnostics.has_text_focus()
    }

    /// Loads all control values from the given data snapshot.
    ///
    /// Call this when the panel becomes visible so controls reflect the
    /// current game state.
    ///
    /// # Arguments
    ///
    /// * `data` - Snapshot of current settings values.
    pub fn sync_state(&mut self, data: &SettingsPanelData) {
        self.sld_volume.set_value(data.master_volume);
        self.chk_music.set_checked(data.music_enabled);
        self.sub_display.sync_state(data);
        self.sub_diagnostics.sync_state(data);
        self.sub_controls.sync_state(data);
        self.sub_controller.sync_state(&data.controller_bindings);
        self.sub_mouse.sync_state(&data.mouse_modifier_bindings);
        self.sub_autoloot
            .sync_state(data.autoloot_enabled, &data.autoloot);
    }

    /// Updates the UI Scale slider's allowed values (e.g. after the window
    /// moved to a display with a different density) and snaps it to the
    /// effective scale.
    ///
    /// # Arguments
    ///
    /// * `steps` - Allowed UI scales for the current display (ascending).
    /// * `ui_scale` - The user's UI-scale preference.
    pub fn sync_ui_scale(&mut self, steps: &[f32], ui_scale: f32) {
        self.sub_display.sync_ui_scale(steps, ui_scale);
    }

    #[cfg(test)]
    pub(crate) fn ui_scale_slider_state(&self) -> (bool, f32) {
        (
            self.sub_display.sld_ui_scale.is_enabled(),
            self.sub_display.sld_ui_scale.value(),
        )
    }

    /// Lists named, clickable regions for the UI automation driver.
    ///
    /// # Returns
    ///
    /// * `settings_display` (the Display category button) while the panel is
    ///   visible, plus `settings_ui_scale_min` / `settings_ui_scale_max` (the
    ///   two ends of the UI Scale slider track) while the Display sub-panel
    ///   is open. Empty when hidden.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        if !self.visible {
            return Vec::new();
        }
        let mut targets = vec![("settings_display", *self.btn_display.bounds())];
        if self.active_sub_panel == Some(SettingsSubPanel::Display) {
            let track = self.sub_display.sld_ui_scale.track_bounds();
            let end_x = track.x + track.width as i32 - 1;
            targets.push((
                "settings_ui_scale_min",
                Bounds::new(track.x, track.y, 1, track.height),
            ));
            targets.push((
                "settings_ui_scale_max",
                Bounds::new(end_x, track.y, 1, track.height),
            ));
        }
        targets
    }

    /// Updates the ping readout label.
    ///
    /// Called each frame when visible so the value stays current.
    ///
    /// # Arguments
    ///
    /// * `rtt_ms` - Latest round-trip time in milliseconds, or `None`.
    pub fn update_ping(&mut self, rtt_ms: Option<u32>) {
        self.sub_diagnostics.update_ping(rtt_ms);
    }

    /// Returns `true` if the controller bindings sub-panel is currently
    /// waiting for a button press to complete a binding assignment.
    ///
    /// # Returns
    ///
    /// * `true` when `is_controller_listening` succeeds or the condition is met, otherwise `false`.
    pub fn is_controller_listening(&self) -> bool {
        self.sub_controller.is_listening()
    }

    /// Forwards a captured controller button to the controller bindings
    /// sub-panel and collects the resulting `UpdateControllerBinding` action.
    ///
    /// # Arguments
    ///
    /// * `button` - The controller button that was pressed.
    pub fn capture_controller_button(&mut self, button: ControllerButton) {
        self.sub_controller.capture_controller_button(button);
        self.collect_sub_panel_actions();
    }

    /// Returns the controller-focused binding slot in the controller
    /// bindings sub-panel, if one is highlighted (excludes the Close
    /// button).
    ///
    /// # Returns
    ///
    /// * `Some(slot)` — the 0-based slot index.
    /// * `None` — the sub-panel is hidden or no binding row is focused.
    pub fn controller_focused_binding_slot(&self) -> Option<usize> {
        self.sub_controller.focused_binding_slot()
    }

    /// Clears the controller binding at `slot` in the controller bindings
    /// sub-panel and collects the resulting action for the caller to
    /// persist.
    ///
    /// # Arguments
    ///
    /// * `slot` - The 0-based binding slot to clear.
    pub fn clear_controller_binding(&mut self, slot: usize) {
        self.sub_controller.clear_binding(slot);
        self.collect_sub_panel_actions();
    }

    /// Returns `true` if the mouse settings sub-panel is currently waiting
    /// for an extra mouse-button press to complete a binding assignment.
    ///
    /// # Returns
    ///
    /// * `true` when a mouse modifier row is listening, otherwise `false`.
    pub fn is_mouse_modifier_listening(&self) -> bool {
        self.sub_mouse.is_listening()
    }

    /// Forwards a captured extra mouse-button press to the mouse settings
    /// sub-panel and collects the resulting update action.
    ///
    /// # Arguments
    ///
    /// * `button` - The extra mouse button that was pressed.
    pub fn capture_mouse_modifier_button(&mut self, button: ExtraMouseButton) {
        self.sub_mouse.capture_mouse_button(button);
        self.collect_sub_panel_actions();
    }

    /// Updates the profiler button label.
    ///
    /// # Arguments
    ///
    /// * `active` - Whether the profiler is currently running.
    /// * `remaining_secs` - Seconds remaining, if active.
    pub fn update_profiler_label(&mut self, active: bool, remaining_secs: Option<u64>) {
        let _ = (active, remaining_secs);
    }

    /// Opens the given sub-panel, closing any currently open one.
    fn open_sub_panel(&mut self, panel: SettingsSubPanel) {
        self.close_active_sub_panel();
        self.active_sub_panel = Some(panel);
        match panel {
            SettingsSubPanel::Display => self.sub_display.visible = true,
            SettingsSubPanel::Diagnostics => self.sub_diagnostics.visible = true,
            SettingsSubPanel::Controls => self.sub_controls.show(),
            SettingsSubPanel::Controller => self.sub_controller.show(),
            SettingsSubPanel::Mouse => self.sub_mouse.show(),
            SettingsSubPanel::Autoloot => self.sub_autoloot.show(),
        }
    }

    /// Closes whichever sub-panel is currently open.
    fn close_active_sub_panel(&mut self) {
        if let Some(panel) = self.active_sub_panel.take() {
            match panel {
                SettingsSubPanel::Display => self.sub_display.visible = false,
                SettingsSubPanel::Diagnostics => self.sub_diagnostics.visible = false,
                SettingsSubPanel::Controls => self.sub_controls.hide(),
                SettingsSubPanel::Controller => self.sub_controller.hide(),
                SettingsSubPanel::Mouse => self.sub_mouse.hide(),
                SettingsSubPanel::Autoloot => self.sub_autoloot.hide(),
            }
        }
    }

    /// Controller focus order for the full in-game panel.
    const MAIN_FOCUS_ORDER: [usize; 11] = [0, 1, 2, 3, 4, 5, 6, 10, 7, 8, 9];
    /// Controller focus order for the pre-game panel (Display, Volume, Music,
    /// Close).
    const PREGAME_FOCUS_ORDER: [usize; 4] = [0, 6, 10, 9];

    /// Returns the focus index one step forward or backward in the active
    /// focus order.
    ///
    /// # Arguments
    ///
    /// * `forward` - `true` for next, `false` for previous.
    ///
    /// # Returns
    ///
    /// * The next focus index.
    fn step_focus(&self, forward: bool) -> usize {
        let order: &[usize] = if self.pregame {
            &Self::PREGAME_FOCUS_ORDER
        } else {
            &Self::MAIN_FOCUS_ORDER
        };
        let n = order.len();
        let pos = self
            .controller_focused
            .and_then(|f| order.iter().position(|&i| i == f));
        let next = match (pos, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(p), true) => (p + 1) % n,
            (Some(p), false) => (p + n - 1) % n,
        };
        order[next]
    }

    /// Applies controller focus highlighting to the main panel widgets.
    fn apply_controller_focus(&mut self) {
        let f = self.controller_focused;
        self.btn_display.set_hovered(f == Some(0));
        self.btn_diagnostics.set_hovered(f == Some(1));
        self.btn_controls.set_hovered(f == Some(2));
        self.btn_controller.set_hovered(f == Some(3));
        self.btn_mouse.set_hovered(f == Some(4));
        self.btn_autoloot.set_hovered(f == Some(5));
        self.sld_volume.set_hovered(f == Some(6));
        self.sld_volume.set_active(self.volume_adjusting);
        self.chk_music.set_hovered(f == Some(10));
        self.btn_disconnect.set_hovered(f == Some(7));
        self.btn_quit.set_hovered(f == Some(8));
        self.btn_return.set_hovered(f == Some(9));
    }

    /// Resets the controller focus (e.g. when mouse takes over).
    fn clear_controller_focus(&mut self) {
        if self.controller_focused.is_some() {
            self.controller_focused = None;
            self.apply_controller_focus();
        }
    }

    /// Collects `WidgetAction`s from the volume slider and music checkbox.
    fn collect_main_actions(&mut self) {
        if self.sld_volume.was_changed() {
            self.pending_actions
                .push(WidgetAction::SetMasterVolume(self.sld_volume.value()));
        }
        if self.chk_music.was_toggled() {
            self.pending_actions
                .push(WidgetAction::SetMusicEnabled(self.chk_music.is_checked()));
        }
    }

    /// Drains actions from all sub-panels into the main pending list.
    fn collect_sub_panel_actions(&mut self) {
        self.pending_actions.extend(self.sub_display.take_actions());
        self.pending_actions
            .extend(self.sub_diagnostics.take_actions());
        self.pending_actions
            .extend(self.sub_controls.take_actions());
        self.pending_actions
            .extend(self.sub_controller.take_actions());
        self.pending_actions.extend(self.sub_mouse.take_actions());
        self.pending_actions
            .extend(self.sub_autoloot.take_actions());
    }
}

impl Widget for SettingsPanel {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        let dx = x - self.bounds.x;
        let dy = y - self.bounds.y;
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);

        shift(&mut self.btn_display, dx, dy);
        shift(&mut self.btn_diagnostics, dx, dy);
        shift(&mut self.btn_controls, dx, dy);
        shift(&mut self.btn_controller, dx, dy);
        shift(&mut self.btn_mouse, dx, dy);
        shift(&mut self.btn_autoloot, dx, dy);
        shift(&mut self.sld_volume, dx, dy);
        shift(&mut self.chk_music, dx, dy);
        shift(&mut self.btn_disconnect, dx, dy);
        shift(&mut self.btn_quit, dx, dy);
        shift(&mut self.btn_return, dx, dy);

        // Re-center and clamp sub-panels and quit dialog against the active UI viewport.
        macro_rules! recenter {
            ($sub:expr) => {{
                let (nx, ny) =
                    clamped_sub_panel_origin(&self.bounds, $sub.bounds.width, $sub.bounds.height);
                let dx = nx - $sub.bounds.x;
                let dy = ny - $sub.bounds.y;
                if dx != 0 || dy != 0 {
                    $sub.shift_all(dx, dy);
                }
            }};
        }
        recenter!(self.sub_display);
        recenter!(self.sub_diagnostics);
        recenter!(self.sub_controls);
        recenter!(self.sub_controller);
        recenter!(self.sub_mouse);
        recenter!(self.sub_autoloot);
        self.quit_dialog.center_on(&self.bounds);
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        // 1. Quit confirmation dialog is modal — blocks everything.
        if self.quit_dialog.is_visible() {
            self.quit_dialog.handle_event(event);
            for action in self.quit_dialog.take_actions() {
                match action {
                    QuitConfirmDialogAction::Confirm => {
                        self.pending_actions.push(match self.quit_dialog.kind() {
                            ExitKind::Quit => WidgetAction::Quit,
                            ExitKind::Disconnect => WidgetAction::Disconnect,
                        });
                    }
                    QuitConfirmDialogAction::Cancel => {
                        self.quit_dialog.hide();
                    }
                }
            }
            return EventResponse::Consumed;
        }

        // 2. Active sub-panel gets priority over the main panel, including
        //    its own title bar close button.
        if self.active_sub_panel.is_some() {
            let resp = match self.active_sub_panel.unwrap() {
                SettingsSubPanel::Display => self.sub_display.handle_event(event),
                SettingsSubPanel::Diagnostics => self.sub_diagnostics.handle_event(event),
                SettingsSubPanel::Controls => self.sub_controls.handle_event(event),
                SettingsSubPanel::Controller => self.sub_controller.handle_event(event),
                SettingsSubPanel::Mouse => self.sub_mouse.handle_event(event),
                SettingsSubPanel::Autoloot => self.sub_autoloot.handle_event(event),
            };
            self.collect_sub_panel_actions();

            let closed = match self.active_sub_panel.unwrap() {
                SettingsSubPanel::Display => !self.sub_display.visible,
                SettingsSubPanel::Diagnostics => !self.sub_diagnostics.visible,
                SettingsSubPanel::Controls => !self.sub_controls.visible,
                SettingsSubPanel::Controller => !self.sub_controller.visible,
                SettingsSubPanel::Mouse => !self.sub_mouse.visible,
                SettingsSubPanel::Autoloot => !self.sub_autoloot.visible,
            };
            if closed {
                self.active_sub_panel = None;
            }

            if resp == EventResponse::Consumed {
                return EventResponse::Consumed;
            }
        }

        // 2b. Controller navigation for the main panel.

        // When volume adjust mode is active, intercept nav events to
        // adjust the slider rather than moving focus.
        if self.volume_adjusting {
            const VOLUME_STEP: f32 = 0.05;
            match event {
                UiEvent::NavNext => {
                    self.sld_volume.adjust_by(VOLUME_STEP);
                    self.collect_main_actions();
                    return EventResponse::Consumed;
                }
                UiEvent::NavPrev => {
                    self.sld_volume.adjust_by(-VOLUME_STEP);
                    self.collect_main_actions();
                    return EventResponse::Consumed;
                }
                UiEvent::NavConfirm | UiEvent::NavBack => {
                    self.volume_adjusting = false;
                    self.sld_volume.set_active(false);
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        match event {
            UiEvent::NavNext => {
                self.volume_adjusting = false;
                self.controller_focused = Some(self.step_focus(true));
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavPrev => {
                self.volume_adjusting = false;
                self.controller_focused = Some(self.step_focus(false));
                self.apply_controller_focus();
                return EventResponse::Consumed;
            }
            UiEvent::NavConfirm => {
                match self.controller_focused {
                    Some(0) => self.open_sub_panel(SettingsSubPanel::Display),
                    Some(1) => self.open_sub_panel(SettingsSubPanel::Diagnostics),
                    Some(2) => self.open_sub_panel(SettingsSubPanel::Controls),
                    Some(3) => self.open_sub_panel(SettingsSubPanel::Controller),
                    Some(4) => self.open_sub_panel(SettingsSubPanel::Mouse),
                    Some(5) => self.open_sub_panel(SettingsSubPanel::Autoloot),
                    Some(6) => {
                        // Volume slider: enter adjust mode so NavNext/NavPrev
                        // will increase/decrease volume until confirmed.
                        self.volume_adjusting = true;
                        self.sld_volume.set_active(true);
                    }
                    Some(7) => {
                        self.quit_dialog.center_on(&self.bounds);
                        self.quit_dialog.show(ExitKind::Disconnect);
                    }
                    Some(8) => {
                        self.quit_dialog.center_on(&self.bounds);
                        self.quit_dialog.show(ExitKind::Quit);
                    }
                    Some(9) => {
                        self.visible = false;
                        self.close_active_sub_panel();
                        self.pending_actions
                            .push(WidgetAction::TogglePanel(HudPanel::Settings));
                    }
                    Some(10) => {
                        let v = !self.chk_music.is_checked();
                        self.chk_music.set_checked(v);
                        self.pending_actions.push(WidgetAction::SetMusicEnabled(v));
                    }
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::NavBack => {
                // Close the settings panel entirely.
                self.visible = false;
                self.volume_adjusting = false;
                self.close_active_sub_panel();
                self.controller_focused = None;
                self.pending_actions
                    .push(WidgetAction::TogglePanel(HudPanel::Settings));
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } => {
                self.volume_adjusting = false;
                self.clear_controller_focus();
            }
            _ => {}
        }

        // 3. Title bar: drag / close.
        let (tb_resp, drag_pos) = self.title_bar.handle_event(event);
        if let Some((nx, ny)) = drag_pos {
            let (cx, cy) = clamp_to_viewport(nx, ny, self.bounds.width, self.bounds.height);
            self.set_position(cx, cy);
            return EventResponse::Consumed;
        }
        if self.title_bar.was_close_requested() {
            self.visible = false;
            self.close_active_sub_panel();
            self.pending_actions
                .push(WidgetAction::TogglePanel(HudPanel::Settings));
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // 4. Category buttons.
        if self.btn_display.handle_event(event) == EventResponse::Consumed {
            if self.active_sub_panel == Some(SettingsSubPanel::Display) {
                self.close_active_sub_panel();
            } else {
                self.open_sub_panel(SettingsSubPanel::Display);
            }
            return EventResponse::Consumed;
        }
        if !self.pregame {
            if self.btn_diagnostics.handle_event(event) == EventResponse::Consumed {
                if self.active_sub_panel == Some(SettingsSubPanel::Diagnostics) {
                    self.close_active_sub_panel();
                } else {
                    self.open_sub_panel(SettingsSubPanel::Diagnostics);
                }
                return EventResponse::Consumed;
            }
            if self.btn_controls.handle_event(event) == EventResponse::Consumed {
                if self.active_sub_panel == Some(SettingsSubPanel::Controls) {
                    self.close_active_sub_panel();
                } else {
                    self.open_sub_panel(SettingsSubPanel::Controls);
                }
                return EventResponse::Consumed;
            }
            if self.btn_controller.handle_event(event) == EventResponse::Consumed {
                if self.active_sub_panel == Some(SettingsSubPanel::Controller) {
                    self.close_active_sub_panel();
                } else {
                    self.open_sub_panel(SettingsSubPanel::Controller);
                }
                return EventResponse::Consumed;
            }
            if self.btn_mouse.handle_event(event) == EventResponse::Consumed {
                if self.active_sub_panel == Some(SettingsSubPanel::Mouse) {
                    self.close_active_sub_panel();
                } else {
                    self.open_sub_panel(SettingsSubPanel::Mouse);
                }
                return EventResponse::Consumed;
            }
            if self.btn_autoloot.handle_event(event) == EventResponse::Consumed {
                if self.active_sub_panel == Some(SettingsSubPanel::Autoloot) {
                    self.close_active_sub_panel();
                } else {
                    self.open_sub_panel(SettingsSubPanel::Autoloot);
                }
                return EventResponse::Consumed;
            }
        }

        // 5. Volume slider.
        if self.sld_volume.handle_event(event) == EventResponse::Consumed {
            self.collect_main_actions();
            return EventResponse::Consumed;
        }
        if self.chk_music.handle_event(event) == EventResponse::Consumed {
            self.collect_main_actions();
            return EventResponse::Consumed;
        }

        // 6. Session buttons (beneath sub-panel overlay).
        if !self.pregame {
            if self.btn_disconnect.handle_event(event) == EventResponse::Consumed {
                self.quit_dialog.center_on(&self.bounds);
                self.quit_dialog.show(ExitKind::Disconnect);
                return EventResponse::Consumed;
            }
            if self.btn_quit.handle_event(event) == EventResponse::Consumed {
                self.quit_dialog.center_on(&self.bounds);
                self.quit_dialog.show(ExitKind::Quit);
                return EventResponse::Consumed;
            }
        }
        if self.btn_return.handle_event(event) == EventResponse::Consumed {
            self.visible = false;
            self.close_active_sub_panel();
            self.pending_actions
                .push(WidgetAction::TogglePanel(HudPanel::Settings));
            return EventResponse::Consumed;
        }

        // 7. Consume any click inside panel bounds to prevent click-through.
        match event {
            UiEvent::MouseClick { x, y, .. } | UiEvent::MouseWheel { x, y, .. } => {
                if self.bounds.contains_point(*x, *y) {
                    EventResponse::Consumed
                } else {
                    EventResponse::Ignored
                }
            }
            _ => EventResponse::Ignored,
        }
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }

        // --- Main panel background ---
        let rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(self.bg_color);
        ctx.canvas.fill_rect(rect)?;
        ctx.canvas.set_draw_color(self.border_color);
        ctx.canvas.draw_rect(rect)?;

        // Title bar
        self.title_bar.render(ctx)?;

        // Category buttons
        self.btn_display.render(ctx)?;
        if !self.pregame {
            self.btn_diagnostics.render(ctx)?;
            self.btn_controls.render(ctx)?;
            self.btn_controller.render(ctx)?;
            self.btn_mouse.render(ctx)?;
            self.btn_autoloot.render(ctx)?;
        }

        // Volume slider and music toggle
        self.sld_volume.render(ctx)?;
        self.chk_music.render(ctx)?;

        if !self.pregame {
            // Separator line above session buttons
            let sep_y = self.bounds.y + Y_SEPARATOR;
            ctx.canvas.set_draw_color(Color::RGBA(120, 120, 140, 150));
            ctx.canvas.draw_line(
                sdl2::rect::Point::new(self.bounds.x + H_INSET, sep_y),
                sdl2::rect::Point::new(self.bounds.x + self.bounds.width as i32 - H_INSET, sep_y),
            )?;

            // Session buttons
            self.btn_disconnect.render(ctx)?;
            self.btn_quit.render(ctx)?;
        }
        self.btn_return.render(ctx)?;

        if self.active_sub_panel.is_some() {
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
            ctx.canvas.set_draw_color(SUB_PANEL_DIM_OVERLAY);
            ctx.canvas.fill_rect(rect)?;
        }

        // --- Active sub-panel drawn ON TOP ---
        self.sub_display.render(ctx)?;
        self.sub_diagnostics.render(ctx)?;
        self.sub_controls.render(ctx)?;
        self.sub_controller.render(ctx)?;
        self.sub_mouse.render(ctx)?;
        self.sub_autoloot.render(ctx)?;

        // Quit confirmation rendered topmost.
        self.quit_dialog.render(ctx)?;

        Ok(())
    }

    fn take_actions(&mut self) -> Vec<WidgetAction> {
        // Collect any remaining sub-panel actions not yet picked up.
        self.collect_sub_panel_actions();
        std::mem::take(&mut self.pending_actions)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::KeyModifiers;
    use crate::ui::widget::MouseButton;

    fn make_panel() -> SettingsPanel {
        SettingsPanel::new(
            Bounds::new(0, 0, 300, SETTINGS_PANEL_H),
            Color::RGBA(0, 0, 0, 180),
        )
    }

    fn make_data() -> SettingsPanelData {
        SettingsPanelData {
            shadows_enabled: true,
            spell_effects_enabled: false,
            lighting_mode: LightingMode::Classic,
            weather_enabled: true,
            weather_intensity: 0.75,
            ui_scale: 1.0,
            ui_scale_steps: vec![0.5, 1.0],
            show_names: true,
            show_health_pct: true,
            show_danger_glyphs: true,
            hide_walls: false,
            chat_auto_hide: true,
            show_helper_text: true,
            show_positions: true,
            master_volume: 0.75,
            music_enabled: true,
            display_mode: DisplayMode::Fullscreen,
            pixel_perfect_scaling: true,
            vsync_enabled: false,
            last_rtt_ms: Some(42),
            profiler_active: false,
            profiler_remaining_secs: None,
            key_bindings: KeyBindings::default(),
            controller_bindings: ControllerBindings::default(),
            mouse_modifier_bindings: MouseModifierBindings::default(),
            autoloot_enabled: true,
            autoloot: AutolootConfig::default(),
            compass_debug_target: None,
        }
    }

    fn left_click(x: i32, y: i32) -> UiEvent {
        UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        }
    }

    fn left_mouse_down(x: i32, y: i32) -> UiEvent {
        UiEvent::MouseDown {
            x,
            y,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        }
    }

    fn mouse_move(x: i32, y: i32) -> UiEvent {
        UiEvent::MouseMove { x, y }
    }

    #[test]
    fn starts_hidden() {
        let panel = make_panel();
        assert!(!panel.is_visible());
    }

    #[test]
    fn toggle_flips_visibility() {
        let mut panel = make_panel();
        panel.toggle();
        assert!(panel.is_visible());
        panel.toggle();
        assert!(!panel.is_visible());
    }

    #[test]
    fn hidden_panel_ignores_clicks() {
        let mut panel = make_panel();
        let resp = panel.handle_event(&left_click(50, 50));
        assert_eq!(resp, EventResponse::Ignored);
    }

    #[test]
    fn visible_panel_consumes_clicks_inside() {
        let mut panel = make_panel();
        panel.toggle();
        let resp = panel.handle_event(&left_click(50, 50));
        assert_eq!(resp, EventResponse::Consumed);
    }

    #[test]
    fn visible_panel_ignores_clicks_outside() {
        let mut panel = make_panel();
        panel.toggle();
        let resp = panel.handle_event(&left_click(500, 500));
        assert_eq!(resp, EventResponse::Ignored);
    }

    #[test]
    fn sync_state_populates_sub_panels() {
        let mut panel = make_panel();
        panel.sync_state(&make_data());
        // Display sub-panel checkboxes.
        assert!(panel.sub_display.chk_shadows.is_checked());
        assert!(!panel.sub_display.chk_spell_effects.is_checked());
        assert!(!panel.sub_display.chk_smooth_lighting.is_checked());
        assert!(panel.sub_display.chk_show_names.is_checked());
        assert!(panel.sub_display.chk_show_health.is_checked());
        assert!(!panel.sub_display.chk_hide_walls.is_checked());
        assert!(panel.sub_display.chk_chat_auto_hide.is_checked());
        assert!(panel.sub_display.chk_helper_text.is_checked());
        assert_eq!(panel.sub_display.drp_display_mode.selected_index(), 1);
        assert!(panel.sub_display.chk_pixel_perfect.is_checked());
        assert!(!panel.sub_display.chk_vsync.is_checked());
        // Diagnostics sub-panel.
        assert!(panel.sub_diagnostics.chk_show_positions.is_checked());
        // Volume on main panel.
        assert!((panel.sld_volume.value() - 0.75).abs() < 0.01);
    }

    #[test]
    fn pregame_panel_only_exposes_display_volume_close() {
        let mut panel = SettingsPanel::new_pregame(0, 0, 300, Color::RGBA(0, 0, 0, 180));
        panel.toggle();

        let order: Vec<_> = (0..4)
            .map(|_| {
                panel.handle_event(&UiEvent::NavNext);
                panel.controller_focused.unwrap()
            })
            .collect();
        assert_eq!(order, vec![0, 6, 10, 9]);

        // Music checkbox emits a global toggle.
        let music = *panel.chk_music.bounds();
        panel.handle_event(&left_click(music.x + 2, music.y + 2));
        assert!(
            panel
                .take_actions()
                .iter()
                .any(|a| matches!(a, WidgetAction::SetMusicEnabled(true)))
        );

        // Close (relabelled Return) hides the panel.
        let close = *panel.btn_return.bounds();
        panel.handle_event(&left_click(close.x + 2, close.y + 2));
        assert!(!panel.is_visible());

        // Hidden in-game buttons no longer react.
        panel.toggle();
        let quit = *panel.btn_quit.bounds();
        panel.handle_event(&left_click(quit.x + 2, quit.y + 2));
        assert!(!panel.quit_dialog.is_visible());
    }

    #[test]
    fn display_button_opens_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();
        // Click the "Display" button.
        let btn_y = Y_DISPLAY_BTN + 5;
        let resp = panel.handle_event(&left_click(15, btn_y));
        assert_eq!(resp, EventResponse::Consumed);
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Display));
        assert!(panel.sub_display.visible);
    }

    #[test]
    fn ui_scale_automation_targets_select_extreme_steps() {
        let mut panel = make_panel();
        assert!(panel.automation_targets().is_empty());
        panel.toggle();
        panel.sync_state(&make_data());
        let find = |panel: &SettingsPanel, name: &str| {
            crate::automation::find_target(&panel.automation_targets(), name)
                .map(|b| crate::automation::bounds_center(&b))
        };
        assert!(find(&panel, "settings_ui_scale_min").is_none());

        let (x, y) = find(&panel, "settings_display").unwrap();
        panel.handle_event(&left_click(x, y));
        panel.take_actions();

        for (name, expected) in [
            ("settings_ui_scale_min", 0.5),
            ("settings_ui_scale_max", 1.0),
        ] {
            let (x, y) = find(&panel, name).unwrap();
            panel.handle_event(&left_mouse_down(x, y));
            panel.handle_event(&left_click(x, y));
            let actions = panel.take_actions();
            assert!(
                actions
                    .iter()
                    .any(|a| matches!(a, WidgetAction::SetUiScale(v) if *v == expected)),
                "{name}: {actions:?}"
            );
        }
    }

    #[test]
    fn diagnostics_send_logs_emits_action_and_closes_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());

        // Open diagnostics sub-panel.
        panel.handle_event(&left_click(15, Y_DIAG_BTN + 5));
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Diagnostics));

        let btn_bounds = *panel.sub_diagnostics.btn_send_logs.bounds();
        let resp = panel.handle_event(&left_click(btn_bounds.x + 5, btn_bounds.y + 2));
        assert_eq!(resp, EventResponse::Consumed);

        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, WidgetAction::SendClientLogs)),
            "Expected SendClientLogs action, got {:?}",
            actions
        );
        assert!(!panel.sub_diagnostics.visible);
        assert_eq!(panel.active_sub_panel, None);
    }

    #[test]
    fn diagnostics_network_test_emits_action_and_closes_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());

        panel.handle_event(&left_click(15, Y_DIAG_BTN + 5));
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Diagnostics));

        let btn_bounds = *panel.sub_diagnostics.btn_network_test.bounds();
        let resp = panel.handle_event(&left_click(btn_bounds.x + 5, btn_bounds.y + 2));
        assert_eq!(resp, EventResponse::Consumed);

        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, WidgetAction::RunNetworkTest)),
            "Expected RunNetworkTest action, got {:?}",
            actions
        );
        assert!(!panel.sub_diagnostics.visible);
        assert_eq!(panel.active_sub_panel, None);
    }

    #[test]
    fn controls_sub_panel_is_centered_on_main_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_CONTROLS_BTN + 5));

        let panel_center_x = panel.bounds.x + panel.bounds.width as i32 / 2;
        let panel_center_y = panel.bounds.y + panel.bounds.height as i32 / 2;
        let sub_bounds = panel.sub_controls.bounds;
        let sub_center_x = sub_bounds.x + sub_bounds.width as i32 / 2;
        let sub_center_y = sub_bounds.y + sub_bounds.height as i32 / 2;

        assert_eq!(sub_center_x, panel_center_x);
        assert_eq!(sub_center_y, panel_center_y);
    }

    #[test]
    fn mouse_settings_button_opens_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();

        let resp = panel.handle_event(&left_click(15, Y_MOUSE_BTN + 5));

        assert_eq!(resp, EventResponse::Consumed);
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Mouse));
        assert!(panel.sub_mouse.visible);
    }

    #[test]
    fn mouse_settings_capture_emits_update_action() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());
        panel.handle_event(&left_click(15, Y_MOUSE_BTN + 5));
        let _ = panel.take_actions();

        let btn_bounds = *panel.sub_mouse.binding_buttons[0].bounds();
        let resp = panel.handle_event(&left_click(btn_bounds.x + 5, btn_bounds.y + 2));
        assert_eq!(resp, EventResponse::Consumed);
        assert!(panel.is_mouse_modifier_listening());

        panel.capture_mouse_modifier_button(ExtraMouseButton::Mouse4);
        let actions = panel.take_actions();

        assert!(
            actions.iter().any(|action| matches!(
                action,
                WidgetAction::UpdateMouseModifierBinding {
                    modifier: MouseModifier::Ctrl,
                    button: Some(ExtraMouseButton::Mouse4)
                }
            )),
            "Expected UpdateMouseModifierBinding action, got {:?}",
            actions
        );
        assert!(!panel.is_mouse_modifier_listening());
        assert_eq!(
            panel.sub_mouse.bindings.get(MouseModifier::Ctrl),
            Some(ExtraMouseButton::Mouse4)
        );
    }

    #[test]
    fn mouse_settings_clear_emits_update_action() {
        let mut panel = make_panel();
        let mut data = make_data();
        data.mouse_modifier_bindings
            .set(MouseModifier::Shift, Some(ExtraMouseButton::Mouse5));
        panel.toggle();
        panel.sync_state(&data);
        panel.handle_event(&left_click(15, Y_MOUSE_BTN + 5));
        let _ = panel.take_actions();

        let clear_bounds = *panel.sub_mouse.clear_buttons[1].bounds();
        let resp = panel.handle_event(&left_click(clear_bounds.x + 5, clear_bounds.y + 2));
        assert_eq!(resp, EventResponse::Consumed);
        let actions = panel.take_actions();

        assert!(
            actions.iter().any(|action| matches!(
                action,
                WidgetAction::UpdateMouseModifierBinding {
                    modifier: MouseModifier::Shift,
                    button: None
                }
            )),
            "Expected clear UpdateMouseModifierBinding action, got {:?}",
            actions
        );
        assert_eq!(panel.sub_mouse.bindings.get(MouseModifier::Shift), None);
    }

    #[test]
    fn controller_nav_can_open_mouse_settings_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();

        for _ in 0..5 {
            assert_eq!(
                panel.handle_event(&UiEvent::NavNext),
                EventResponse::Consumed
            );
        }
        assert_eq!(
            panel.handle_event(&UiEvent::NavConfirm),
            EventResponse::Consumed
        );

        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Mouse));
        assert!(panel.sub_mouse.visible);
    }

    #[test]
    fn compass_override_validates_applies_live_and_clears() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());
        panel.open_sub_panel(SettingsSubPanel::Diagnostics);
        let center = |b: &Bounds| (b.x + 4, b.y + b.height as i32 / 2);
        let chk = center(panel.sub_diagnostics.chk_compass_override.bounds());
        let inp_x = center(panel.sub_diagnostics.inp_compass_x.bounds());
        let inp_y = center(panel.sub_diagnostics.inp_compass_y.bounds());
        let typed = |text: &str| UiEvent::TextInput { text: text.into() };
        let targets = |panel: &mut SettingsPanel| -> Vec<Option<(u16, u16)>> {
            panel
                .take_actions()
                .into_iter()
                .filter_map(|a| match a {
                    WidgetAction::SetCompassDebugTarget(t) => Some(t),
                    _ => None,
                })
                .collect()
        };

        // Enabling without valid coordinates is refused.
        panel.handle_event(&left_click(chk.0, chk.1));
        assert_eq!(targets(&mut panel), vec![None]);
        assert!(!panel.sub_diagnostics.chk_compass_override.is_checked());

        // Typing into the inputs takes text focus (blocks game hotkeys).
        panel.handle_event(&left_click(inp_x.0, inp_x.1));
        assert!(panel.has_text_focus());
        panel.handle_event(&typed("512"));
        panel.handle_event(&left_click(inp_y.0, inp_y.1));
        assert!(!panel.sub_diagnostics.inp_compass_x.is_focused());
        panel.handle_event(&typed("498"));
        assert!(
            targets(&mut panel).is_empty(),
            "nothing applies until enabled"
        );

        panel.handle_event(&left_click(chk.0, chk.1));
        assert_eq!(targets(&mut panel), vec![Some((512, 498))]);
        assert!(!panel.has_text_focus());

        // Live edits apply only while valid; an emptied field keeps the override.
        panel.handle_event(&left_click(inp_y.0, inp_y.1));
        for _ in 0..3 {
            panel.handle_event(&UiEvent::KeyDown {
                keycode: Keycode::Backspace,
                modifiers: KeyModifiers::default(),
            });
        }
        // "49" and "4" are valid and apply; the final empty field does not.
        assert_eq!(targets(&mut panel), vec![Some((512, 49)), Some((512, 4))]);
        panel.handle_event(&typed("7"));
        assert_eq!(targets(&mut panel), vec![Some((512, 7))]);

        // Disabling clears the override so the normal target is restored.
        panel.handle_event(&left_click(chk.0, chk.1));
        assert_eq!(targets(&mut panel), vec![None]);

        // Closing the settings panel releases text focus.
        panel.handle_event(&left_click(inp_x.0, inp_x.1));
        panel.toggle();
        assert!(!panel.has_text_focus());
    }

    #[test]
    fn parse_compass_target_requires_on_map_integers() {
        assert_eq!(parse_compass_target(" 7 ", "8"), Some((7, 8)));
        assert_eq!(parse_compass_target("1023", "1023"), Some((1023, 1023)));
        assert_eq!(parse_compass_target("1024", "0"), None);
        assert_eq!(parse_compass_target("abc", "1"), None);
        assert_eq!(parse_compass_target("1", ""), None);
    }

    #[test]
    fn only_one_sub_panel_at_a_time() {
        let mut panel = make_panel();
        panel.open_sub_panel(SettingsSubPanel::Display);
        assert!(panel.sub_display.visible);
        panel.open_sub_panel(SettingsSubPanel::Diagnostics);
        assert!(!panel.sub_display.visible);
        assert!(panel.sub_diagnostics.visible);
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Diagnostics));
    }

    #[test]
    fn autoloot_settings_button_opens_sub_panel_and_forwards_actions() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());

        let resp = panel.handle_event(&left_click(15, Y_AUTOLOOT_BTN + 5));
        assert_eq!(resp, EventResponse::Consumed);
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Autoloot));
        assert!(panel.sub_autoloot.visible);
        let _ = panel.take_actions();

        // Toggle the master enable checkbox (first row of the sub-panel).
        let sub_b = *panel.sub_autoloot.bounds();
        let resp = panel.handle_event(&left_click(
            sub_b.x + H_INSET + 5,
            sub_b.y + TITLE_BAR_H + 8 + ROW_H / 2,
        ));
        assert_eq!(resp, EventResponse::Consumed);
        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, WidgetAction::SetAutolootEnabled(false))),
            "Expected SetAutolootEnabled action, got {:?}",
            actions
        );
    }

    #[test]
    fn controller_nav_can_open_autoloot_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();
        for _ in 0..6 {
            panel.handle_event(&UiEvent::NavNext);
        }
        panel.handle_event(&UiEvent::NavConfirm);
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Autoloot));
    }

    #[test]
    fn disconnect_button_requires_confirmation() {
        use crate::ui::KeyModifiers;
        let mut panel = make_panel();
        panel.toggle();
        let btn_y = Y_SESSION_BTNS + 5;
        panel.handle_event(&left_click(15, btn_y));
        assert!(panel.take_actions().is_empty());
        assert!(panel.quit_dialog.is_visible());

        panel.handle_event(&UiEvent::KeyDown {
            keycode: sdl2::keyboard::Keycode::Return,
            modifiers: KeyModifiers::default(),
        });
        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, WidgetAction::Disconnect)),
            "Expected Disconnect action, got {:?}",
            actions
        );
    }

    #[test]
    fn toggle_off_closes_sub_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_CONTROLS_BTN + 5));
        assert!(panel.sub_controls.visible);
        // Toggle the whole settings panel off.
        panel.toggle();
        assert!(!panel.sub_controls.visible);
        assert_eq!(panel.active_sub_panel, None);
    }

    #[test]
    fn take_actions_drains() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_SESSION_BTNS + 5));
        panel.handle_event(&UiEvent::KeyDown {
            keycode: sdl2::keyboard::Keycode::Return,
            modifiers: crate::ui::KeyModifiers::default(),
        });
        let first = panel.take_actions();
        assert!(!first.is_empty());
        let second = panel.take_actions();
        assert!(second.is_empty());
    }

    #[test]
    fn display_sub_panel_checkbox_emits_action() {
        let mut panel = make_panel();
        panel.toggle();
        // Open display sub-panel.
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));
        assert!(panel.sub_display.visible);
        // Drain any actions from the first click.
        let _ = panel.take_actions();
        // Click the shadows checkbox using its actual bounds.
        let chk_b = *panel.sub_display.chk_shadows.bounds();
        let resp = panel.handle_event(&left_click(chk_b.x + 5, chk_b.y + 2));
        assert_eq!(resp, EventResponse::Consumed);
        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, WidgetAction::SetShadows(true))),
            "Expected SetShadows action, got {:?}",
            actions
        );
    }

    #[test]
    fn display_sub_panel_smooth_lighting_toggles_mode() {
        let mut panel = make_panel();
        panel.sync_state(&SettingsPanelData::from_settings(&Settings::default()));
        panel.toggle();
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));
        assert!(panel.sub_display.visible);
        let _ = panel.take_actions();
        // Defaults to Smooth, so the first click switches to Classic.
        assert!(panel.sub_display.chk_smooth_lighting.is_checked());
        let chk_b = *panel.sub_display.chk_smooth_lighting.bounds();
        panel.handle_event(&left_click(chk_b.x + 5, chk_b.y + 2));
        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, WidgetAction::SetLightingMode(LightingMode::Classic))),
            "Expected SetLightingMode(Classic), got {:?}",
            actions
        );

        // Controller focus index 2 is the smooth-lighting checkbox.
        panel.sub_display.controller_focused = Some(2);
        panel.sub_display.handle_event(&UiEvent::NavConfirm);
        assert!(panel.sub_display.chk_smooth_lighting.is_checked());
        assert!(
            panel
                .take_actions()
                .iter()
                .any(|a| matches!(a, WidgetAction::SetLightingMode(LightingMode::Smooth)))
        );
    }

    #[test]
    fn diagnostics_pixel_positions_emits_action() {
        let mut panel = make_panel();
        panel.toggle();
        // Open diagnostics sub-panel.
        panel.handle_event(&left_click(15, Y_DIAG_BTN + 5));
        assert!(panel.sub_diagnostics.visible);
        let _ = panel.take_actions();
        // Click the "Show Pixel Positions" checkbox using actual bounds.
        let chk_b = *panel.sub_diagnostics.chk_show_positions.bounds();
        panel.handle_event(&left_click(chk_b.x + 5, chk_b.y + 2));
        let actions = panel.take_actions();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, WidgetAction::SetShowPositions(true))),
            "Expected SetShowPositions action, got {:?}",
            actions
        );
    }

    #[test]
    fn controls_keybindings_emits_update_action() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());
        // Open controls sub-panel.
        panel.handle_event(&left_click(15, Y_CONTROLS_BTN + 5));
        assert!(panel.sub_controls.visible);
        let _ = panel.take_actions();
        let btn_b = *panel.sub_controls.binding_buttons[0].bounds();
        panel.handle_event(&left_click(btn_b.x + 5, btn_b.y + 2));
        let resp = panel.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::K,
            modifiers: KeyModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        });

        assert_eq!(resp, EventResponse::Consumed);
        let actions = panel.take_actions();
        assert!(
            actions.iter().any(|action| matches!(
                action,
                WidgetAction::UpdateKeyBinding {
                    action: KeybindAction::ToggleSkills,
                    binding
                } if binding.keycode == i32::from(Keycode::K) && binding.modifiers.ctrl
            )),
            "Expected UpdateKeyBinding action, got {:?}",
            actions
        );
    }

    #[test]
    fn sub_panel_title_bar_is_not_draggable() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));

        let start_bounds = panel.sub_display.bounds;
        let title_bar_x = start_bounds.x + 24;
        let title_bar_y = start_bounds.y + 6;

        let down_resp = panel.handle_event(&left_mouse_down(title_bar_x, title_bar_y));
        let move_resp = panel.handle_event(&mouse_move(title_bar_x + 40, title_bar_y + 20));

        assert_eq!(down_resp, EventResponse::Consumed);
        assert_eq!(move_resp, EventResponse::Consumed);
        assert_eq!(panel.sub_display.bounds, start_bounds);
        assert!(!panel.sub_display.title_bar.is_dragging());
    }

    #[test]
    fn sub_panel_bottom_close_button_closes_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));
        assert_eq!(panel.active_sub_panel, Some(SettingsSubPanel::Display));

        let close_bounds = *panel.sub_display.btn_close.bounds();
        let resp = panel.handle_event(&left_click(close_bounds.x + 5, close_bounds.y + 5));

        assert_eq!(resp, EventResponse::Consumed);
        assert!(!panel.sub_display.visible);
        assert_eq!(panel.active_sub_panel, None);
    }

    #[test]
    fn sub_panel_title_bar_close_does_not_close_main_panel() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));

        let sub_bounds = panel.sub_display.bounds;
        let close_x = sub_bounds.x + sub_bounds.width as i32 - 6;
        let close_y = sub_bounds.y + 5;
        let resp = panel.handle_event(&left_click(close_x, close_y));

        assert_eq!(resp, EventResponse::Consumed);
        assert!(panel.is_visible());
        assert!(!panel.sub_display.visible);
        assert_eq!(panel.active_sub_panel, None);
    }

    #[test]
    fn sub_panel_mouse_down_does_not_reach_volume_slider() {
        let mut panel = make_panel();
        panel.toggle();
        panel.sync_state(&make_data());
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));

        let slider_bounds = *panel.sld_volume.bounds();
        let original_value = panel.sld_volume.value();
        let resp = panel.handle_event(&left_mouse_down(
            slider_bounds.x + slider_bounds.width as i32 - 4,
            slider_bounds.y + slider_bounds.height as i32 / 2,
        ));

        assert_eq!(resp, EventResponse::Consumed);
        assert_eq!(panel.sld_volume.value(), original_value);
        assert!(!panel.sld_volume.was_changed());
    }

    #[test]
    fn sub_panel_mouse_move_does_not_hover_underlying_buttons() {
        let mut panel = make_panel();
        panel.toggle();
        panel.handle_event(&left_click(15, Y_DISPLAY_BTN + 5));

        let btn_bounds = *panel.btn_disconnect.bounds();
        let resp = panel.handle_event(&mouse_move(btn_bounds.x + 5, btn_bounds.y + 5));

        assert_eq!(resp, EventResponse::Consumed);
        assert!(!panel.btn_disconnect.is_hovered());
        assert!(!panel.btn_quit.is_hovered());
        assert!(!panel.btn_return.is_hovered());
    }

    #[test]
    fn quit_dialog_centers_on_settings_panel() {
        let mut panel = make_panel();
        panel.toggle();

        let quit_bounds = *panel.btn_quit.bounds();
        let resp = panel.handle_event(&left_click(quit_bounds.x + 5, quit_bounds.y + 5));

        assert_eq!(resp, EventResponse::Consumed);
        assert!(panel.quit_dialog.is_visible());

        let panel_center_x = panel.bounds.x + panel.bounds.width as i32 / 2;
        let panel_center_y = panel.bounds.y + panel.bounds.height as i32 / 2;
        let dialog_bounds = *panel.quit_dialog.bounds();
        let dialog_center_x = dialog_bounds.x + dialog_bounds.width as i32 / 2;
        let dialog_center_y = dialog_bounds.y + dialog_bounds.height as i32 / 2;

        assert_eq!(dialog_center_x, panel_center_x);
        assert_eq!(dialog_center_y, panel_center_y);
    }

    #[test]
    fn set_position_recenters_and_clamps_sub_panels_and_quit_dialog() {
        let mut panel = make_panel();
        panel.toggle();
        panel.show_quit_confirm();

        // Move the settings panel to the top-left corner; taller sub-panels
        // (Display, Autoloot) and the quit dialog must stay clamped inside the
        // native 960x540 viewport rather than drifting off-screen.
        panel.set_position(0, 0);

        let (vw, vh) = crate::ui_viewport::active().size();
        for sub_bounds in [
            panel.sub_display.bounds,
            panel.sub_diagnostics.bounds,
            panel.sub_controls.bounds,
            panel.sub_controller.bounds,
            panel.sub_mouse.bounds,
            panel.sub_autoloot.bounds,
            *panel.quit_dialog.bounds(),
        ] {
            assert!(sub_bounds.x >= 0, "x={} < 0", sub_bounds.x);
            assert!(sub_bounds.y >= 0, "y={} < 0", sub_bounds.y);
            assert!(
                sub_bounds.x + sub_bounds.width as i32 <= vw as i32,
                "right edge exceeds viewport"
            );
            assert!(
                sub_bounds.y + sub_bounds.height as i32 <= vh as i32,
                "bottom edge exceeds viewport"
            );
        }
    }
}
