use crate::{
    constants::{TARGET_HEIGHT_INT, TARGET_WIDTH_INT},
    preferences::{self, CharacterIdentity, CharacterSettings, Settings, WindowLayout},
    state::AppState,
    ui::widget::{Bounds, Widget},
};

use super::{
    GameScene, UiAnchors,
    ui_layout::{PanelPlacements, ResizableSize},
};

impl GameScene {
    /// Restores all profile-scoped HUD panels to their default positions in
    /// the current UI viewport and resets their placements.
    fn reset_character_panel_positions(&mut self) {
        let a = UiAnchors::for_viewport(self.ui_viewport);
        let (x, y) = a.skills_panel_pos();
        self.skills_panel.set_position(x, y);
        let (x, y) = a.settings_panel_pos();
        self.settings_panel.set_position(x, y);
        let (x, y) = a.inventory_panel_pos();
        self.inventory_panel.set_position(x, y);
        let (x, y) = a.talent_panel_pos();
        self.talent_panel.set_position(x, y);
        let (x, y) = a.journal_panel_pos();
        self.journal_panel.set_position(x, y);
        self.chat_box.set_window_bounds(a.chat_bounds());
        let (x, y) = a.minimap_window_pos();
        self.minimap_widget.set_expanded_position(x, y);
        // Reposition only: recreating the compass would drop its quest target.
        let (x, y) = a.compass_pos();
        self.compass.set_position(x, y);
        let (x, y) = a.helper_window_pos();
        self.helper_window.set_position(x, y);

        let announcement = self.panel_placements.announcement;
        self.panel_placements = PanelPlacements::defaults(&a);
        self.panel_placements.announcement = announcement;
    }

    /// Applies any saved per-character panel positions on top of the defaults.
    ///
    /// Saved positions are expressed in the UI viewport recorded in
    /// [`CharacterSettings::layout_ui_size`]; each one is re-anchored to its
    /// nearest viewport edge/centre and resolved into the current viewport,
    /// so a layout saved at one UI scale loads sensibly at another.
    ///
    /// Missing saved positions intentionally leave the corresponding widget at
    /// its default location, which prevents another character's panel layout
    /// from leaking into the current session.
    ///
    /// # Arguments
    ///
    /// * `settings` - The character's saved settings.
    fn apply_character_panel_positions(&mut self, settings: &CharacterSettings) {
        self.reset_character_panel_positions();

        let saved_ui = settings
            .layout_ui_size
            .filter(|&(w, h)| w > 0 && h > 0)
            .unwrap_or((TARGET_WIDTH_INT, TARGET_HEIGHT_INT));
        let sa = UiAnchors::for_size(saved_ui.0, saved_ui.1);
        let na = UiAnchors::for_viewport(self.ui_viewport);
        let now_ui = na.size();

        macro_rules! apply_saved {
            ($saved:expr, $widget:expr, $placement:expr, $default:ident) => {
                if let Some(pos) = $saved {
                    let b = *$widget.bounds();
                    let (x, y) = $placement.place(
                        pos,
                        (b.width, b.height),
                        sa.$default(),
                        saved_ui,
                        na.$default(),
                        now_ui,
                    );
                    $widget.set_position(x, y);
                    let b = *$widget.bounds();
                    $placement.settle((b.x, b.y));
                }
            };
        }

        apply_saved!(
            settings.inventory_panel_pos,
            self.inventory_panel,
            self.panel_placements.inventory,
            inventory_panel_pos
        );
        apply_saved!(
            settings.skills_panel_pos,
            self.skills_panel,
            self.panel_placements.skills,
            skills_panel_pos
        );
        apply_saved!(
            settings.settings_panel_pos,
            self.settings_panel,
            self.panel_placements.settings,
            settings_panel_pos
        );
        apply_saved!(
            settings.compass_pos,
            self.compass,
            self.panel_placements.compass,
            compass_pos
        );
        apply_saved!(
            settings.helper_window_pos,
            self.helper_window,
            self.panel_placements.helper,
            helper_window_pos
        );

        if let Some(layout) = settings.chat_window {
            let preferred = (
                layout.width.max(crate::ui::hud::chat_box::CHAT_MIN_W),
                layout.height.max(crate::ui::hud::chat_box::CHAT_MIN_H),
            );
            self.panel_placements.chat_size = ResizableSize::new(preferred);
            let saved_size = (preferred.0.min(saved_ui.0), preferred.1.min(saved_ui.1));
            let now_size = (preferred.0.min(now_ui.0), preferred.1.min(now_ui.1));
            let sc = sa.chat_bounds();
            let nc = na.chat_bounds();
            let (x, y) = self.panel_placements.chat.place_resized(
                (layout.x, layout.y),
                saved_size,
                now_size,
                (sc.x, sc.y),
                saved_ui,
                (nc.x, nc.y),
                now_ui,
            );
            self.chat_box
                .set_window_bounds(Bounds::new(x, y, preferred.0, preferred.1));
            let chat = *self.chat_box.bounds();
            self.panel_placements.chat.settle((chat.x, chat.y));
            self.panel_placements
                .chat_size
                .settle((chat.width, chat.height));
        }
        if let Some(pos) = settings.minimap_window_pos {
            let (x, y) = self.panel_placements.minimap.place(
                pos,
                self.minimap_widget.expanded_size(),
                sa.minimap_window_pos(),
                saved_ui,
                na.minimap_window_pos(),
                now_ui,
            );
            self.minimap_widget.set_expanded_position(x, y);
            self.panel_placements
                .minimap
                .settle(self.minimap_widget.expanded_position());
        }
    }

    /// Loads a persisted profile for the given character identity and applies
    /// its settings to the game state (skill buttons, toggles, volume).
    ///
    /// # Arguments
    /// * `app_state` – mutable application state whose `player_state` fields are updated.
    /// * `identity` – identifies which character's profile to load from disk.
    pub(super) fn apply_loaded_profile(
        &mut self,
        app_state: &mut AppState<'_>,
        identity: &CharacterIdentity,
    ) {
        // Always start from a clean per-character state so unconfigured
        // characters do not inherit another character's bindings or HUD layout.
        app_state.settings = preferences::load_settings(identity);
        // The profile may carry a different UI scale; switch to it before
        // converting the saved positions into the resulting viewport.
        self.refresh_ui_viewport(app_state);
        self.apply_character_panel_positions(&app_state.settings.character);
        self.helper_window
            .set_key_bindings(&app_state.settings.character.key_bindings);

        log::info!(
            "Applied SDL profile state for character '{}' (id={})",
            identity.name,
            identity.id
        );
    }

    /// Builds a [`Settings`] snapshot from current in-game settings.
    ///
    /// Clones the live `app_state.settings` and patches in the current panel
    /// positions and GameScene-owned fields before returning.
    ///
    /// # Returns
    /// `Some(Settings)` if player state is available, `None` otherwise.
    pub(super) fn build_settings_snapshot(&self, app_state: &AppState) -> Option<Settings> {
        // We require player state to exist (i.e. we're in-game) before saving.
        let _ps = app_state.player_state.as_ref()?;

        let mut snapshot = app_state.settings.clone();
        snapshot.character.inventory_panel_pos = Some((
            self.inventory_panel.bounds().x,
            self.inventory_panel.bounds().y,
        ));
        snapshot.character.skills_panel_pos =
            Some((self.skills_panel.bounds().x, self.skills_panel.bounds().y));
        snapshot.character.settings_panel_pos = Some((
            self.settings_panel.bounds().x,
            self.settings_panel.bounds().y,
        ));
        let chat = self.chat_box.bounds();
        snapshot.character.chat_window = Some(WindowLayout {
            x: chat.x,
            y: chat.y,
            width: chat.width,
            height: chat.height,
        });
        snapshot.character.minimap_window_pos = Some(self.minimap_widget.expanded_position());
        snapshot.character.compass_pos = Some((self.compass.bounds().x, self.compass.bounds().y));
        snapshot.character.helper_window_pos =
            Some((self.helper_window.bounds().x, self.helper_window.bounds().y));
        snapshot.character.layout_ui_size = Some(self.ui_viewport.size());

        Some(snapshot)
    }

    /// Saves the current settings to disk for the active character.
    pub(super) fn save_active_profile(&self, app_state: &AppState) {
        let Some(identity) = self.active_profile_character.as_ref() else {
            return;
        };
        let Some(settings) = self.build_settings_snapshot(app_state) else {
            return;
        };

        if let Err(err) = preferences::save_settings(identity, &settings) {
            log::warn!(
                "Failed to persist SDL profile for '{}': {}",
                identity.name,
                err
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Settings;
    use crate::ui::widgets::title_bar::clamp_to_viewport;
    use crate::ui_viewport::UiViewport;

    /// Top-left position of a widget's bounds.
    fn pos(b: &Bounds) -> (i32, i32) {
        (b.x, b.y)
    }

    #[test]
    fn apply_character_panel_positions_resets_missing_saved_positions_to_defaults() {
        let mut scene = GameScene::new();
        scene.inventory_panel.set_position(900, 800);
        scene.skills_panel.set_position(700, 600);
        scene.settings_panel.set_position(500, 400);
        scene
            .chat_box
            .set_window_bounds(Bounds::new(40, 50, 500, 240));
        scene.minimap_widget.set_expanded_position(20, 30);
        scene.compass.set_position(5, 5);
        scene.helper_window.set_position(5, 5);

        let settings = CharacterSettings {
            inventory_panel_pos: Some((12, 34)),
            ..CharacterSettings::default()
        };

        scene.apply_character_panel_positions(&settings);

        let a = UiAnchors::for_size(TARGET_WIDTH_INT, TARGET_HEIGHT_INT);
        assert_eq!(*scene.compass.bounds(), *GameScene::new().compass.bounds());
        assert_eq!(
            *scene.helper_window.bounds(),
            *GameScene::new().helper_window.bounds()
        );
        assert_eq!(pos(scene.inventory_panel.bounds()), (12, 34));
        assert_eq!(pos(scene.skills_panel.bounds()), a.skills_panel_pos());
        assert_eq!(pos(scene.settings_panel.bounds()), a.settings_panel_pos());
        assert_eq!(*scene.chat_box.bounds(), a.chat_bounds());
        assert_eq!(
            scene.minimap_widget.expanded_position(),
            a.minimap_window_pos()
        );
    }

    #[test]
    fn default_panel_positions_match_new_scene_layout() {
        let scene = GameScene::new();
        let a = UiAnchors::for_size(TARGET_WIDTH_INT, TARGET_HEIGHT_INT);

        assert_eq!(pos(scene.skills_panel.bounds()), a.skills_panel_pos());
        assert_eq!(pos(scene.settings_panel.bounds()), a.settings_panel_pos());
        assert_eq!(pos(scene.inventory_panel.bounds()), a.inventory_panel_pos());
        assert_eq!(
            scene.minimap_widget.expanded_position(),
            a.minimap_window_pos()
        );
    }

    #[test]
    fn saved_layout_converts_between_ui_sizes() {
        let large = UiAnchors::for_size(1920, 1080);
        let native = UiAnchors::for_size(TARGET_WIDTH_INT, TARGET_HEIGHT_INT);
        let mut scene = GameScene::new();
        let inv_w = scene.inventory_panel.bounds().width as i32;
        // Skills at the large default; inventory 10px from the right edge.
        let settings = CharacterSettings {
            skills_panel_pos: Some(large.skills_panel_pos()),
            inventory_panel_pos: Some((1920 - inv_w - 10, 20)),
            layout_ui_size: Some((1920, 1080)),
            ..CharacterSettings::default()
        };

        scene.apply_character_panel_positions(&settings);

        assert_eq!(pos(scene.skills_panel.bounds()), native.skills_panel_pos());
        assert_eq!(pos(scene.inventory_panel.bounds()), (960 - inv_w - 10, 20));
    }

    #[test]
    fn defaults_follow_the_active_ui_viewport() {
        let mut scene = GameScene::new();
        scene.apply_ui_viewport(UiViewport::from_scale(0.5));
        let _ui = crate::ui_viewport::activate(scene.ui_viewport);
        scene.apply_character_panel_positions(&CharacterSettings::default());
        assert_eq!(scene.ui_viewport.size(), (1920, 1080));
        let large = UiAnchors::for_size(1920, 1080);
        assert_eq!(pos(scene.skills_panel.bounds()), large.skills_panel_pos());
    }

    #[test]
    fn default_character_settings_start_with_empty_skill_bindings() {
        let settings = Settings::default();
        assert!(
            settings
                .character
                .skill_keybinds
                .iter()
                .all(|slot| slot.is_none())
        );
    }

    #[test]
    fn apply_character_panel_positions_clamps_saved_window_geometry() {
        let mut scene = GameScene::new();
        let settings = CharacterSettings {
            chat_window: Some(WindowLayout {
                x: i32::MAX,
                y: i32::MAX,
                width: 1,
                height: 1,
            }),
            minimap_window_pos: Some((i32::MAX, i32::MAX)),
            compass_pos: Some((i32::MAX, i32::MAX)),
            ..CharacterSettings::default()
        };

        scene.apply_character_panel_positions(&settings);

        let compass = *scene.compass.bounds();
        assert_eq!(
            (compass.x, compass.y),
            clamp_to_viewport(i32::MAX, i32::MAX, compass.width, compass.height)
        );
        assert_eq!(
            (
                scene.chat_box.bounds().width,
                scene.chat_box.bounds().height
            ),
            (
                crate::ui::hud::chat_box::CHAT_MIN_W,
                crate::ui::hud::chat_box::CHAT_MIN_H,
            )
        );
        assert!(scene.chat_box.bounds().x >= 0);
        assert!(scene.chat_box.bounds().y >= 0);
        assert_ne!(
            scene.minimap_widget.expanded_position(),
            (i32::MAX, i32::MAX)
        );
    }

    #[test]
    fn reset_character_panel_positions_restores_talent_and_journal_panels() {
        let mut scene = GameScene::new();
        let a = UiAnchors::for_viewport(scene.ui_viewport);
        scene.talent_panel.set_position(12, 34);
        scene.journal_panel.set_position(56, 78);

        scene.reset_character_panel_positions();

        assert_eq!(
            (scene.talent_panel.bounds().x, scene.talent_panel.bounds().y),
            a.talent_panel_pos()
        );
        assert_eq!(
            (
                scene.journal_panel.bounds().x,
                scene.journal_panel.bounds().y
            ),
            a.journal_panel_pos()
        );
    }
}
