//! A composite widget that arranges circular image buttons in a vertical
//! column. Each button toggles a corresponding HUD panel.

use crate::filepaths;
use crate::ui::RenderContext;
use crate::ui::keybindings::KeyBindings;
use crate::ui::widget::{Bounds, EventResponse, HudPanel, UiEvent, Widget, WidgetAction};
use crate::ui::widgets::button::CircularImageButton;

/// Number of panel toggle buttons displayed in the HUD button bar.
pub const NUMBER_OF_BUTTONS: usize = 6;

/// Whole-button image filenames in panel order.
const BUTTON_IMAGE_FILES: [&str; NUMBER_OF_BUTTONS] = [
    "map.png",
    "journal.png",
    "skills.png",
    "talent_tree.png",
    "inventory.png",
    "settings.png",
];

/// Index of the Talents button within the button column. Kept in sync with
/// `panel_kinds` construction in `HudButtonBar::new` via a debug assertion.
const TALENTS_BUTTON_INDEX: usize = 3;

/// Panel order shared by the button images and their positions.
const PANEL_KINDS: [HudPanel; NUMBER_OF_BUTTONS] = [
    HudPanel::Minimap,
    HudPanel::Journal,
    HudPanel::Skills,
    HudPanel::Talents,
    HudPanel::Inventory,
    HudPanel::Settings,
];

/// Six circular image buttons arranged in a vertical column.
///
/// Clicking a button produces a [`WidgetAction::TogglePanel`] action that the
/// owning scene can drain to toggle the corresponding panel's visibility.
pub struct HudButtonBar {
    buttons: [CircularImageButton; NUMBER_OF_BUTTONS],
    panel_kinds: [HudPanel; NUMBER_OF_BUTTONS],
    pending_actions: Vec<WidgetAction>,
    /// Cached bounding box that encloses all buttons.
    bounds: Bounds,
}

impl HudButtonBar {
    /// Creates a new button bar arranged as a vertical column.
    ///
    /// # Arguments
    ///
    /// * `cx` - Shared center X for all buttons.
    /// * `bottom_cy` - Center Y of the bottom-most button.
    /// * `spacing` - Vertical distance between adjacent button centers.
    /// * `button_radius` - Radius of each individual circular button.
    ///
    /// # Returns
    ///
    /// A new `HudButtonBar` ready for rendering.
    pub fn new(cx: i32, bottom_cy: i32, spacing: u32, button_radius: u32) -> Self {
        let panel_kinds = PANEL_KINDS;
        debug_assert!(matches!(
            panel_kinds[TALENTS_BUTTON_INDEX],
            HudPanel::Talents
        ));

        let positions = Self::compute_positions(cx, bottom_cy, spacing);
        let button_dir = filepaths::get_asset_directory().join("gfx").join("buttons");

        let buttons = std::array::from_fn(|i| {
            CircularImageButton::new(
                positions[i].0,
                positions[i].1,
                button_radius,
                button_dir.join(BUTTON_IMAGE_FILES[i]),
            )
        });

        let bounds = Self::enclosing_bounds(&positions, button_radius);

        Self {
            buttons,
            panel_kinds,
            pending_actions: Vec::new(),
            bounds,
        }
    }

    /// Repositions all buttons in the vertical column to a new anchor.
    pub fn reposition(&mut self, cx: i32, bottom_cy: i32, spacing: u32, button_radius: u32) {
        let positions = Self::compute_positions(cx, bottom_cy, spacing);
        let r = button_radius as i32;
        for (btn, (px, py)) in self.buttons.iter_mut().zip(positions.iter()) {
            btn.set_position(px - r, py - r);
        }
        self.bounds = Self::enclosing_bounds(&positions, button_radius);
    }

    /// Computes the (cx, cy) center positions for each button in the column.
    ///
    /// Buttons are laid out vertically with the bottom-most button at
    /// `(cx, bottom_cy)` and each subsequent button placed `spacing` pixels
    /// higher.
    ///
    /// # Arguments
    ///
    /// * `cx` - Shared center X for all buttons.
    /// * `bottom_cy` - Center Y of the bottom-most button.
    /// * `spacing` - Vertical distance between adjacent button centers.
    ///
    /// # Returns
    ///
    /// An array of six `(i32, i32)` center positions, ordered top to bottom.
    fn compute_positions(cx: i32, bottom_cy: i32, spacing: u32) -> [(i32, i32); NUMBER_OF_BUTTONS] {
        let s = spacing as i32;
        [
            (cx, bottom_cy - 5 * s), // (Minimap)
            (cx, bottom_cy - 4 * s), // (Journal)
            (cx, bottom_cy - 3 * s), // (Skills)
            (cx, bottom_cy - 2 * s), // (Talents)
            (cx, bottom_cy - s),     // (Inventory)
            (cx, bottom_cy),         // bottom (Settings)
        ]
    }

    /// Returns the center of a panel's toggle button in the shared HUD column.
    ///
    /// # Arguments
    ///
    /// * `cx` - Shared center X for all buttons.
    /// * `bottom_cy` - Center Y of the bottom-most button.
    /// * `spacing` - Vertical distance between adjacent button centers.
    /// * `panel` - Panel whose button position is requested.
    ///
    /// # Returns
    ///
    /// The button center, or `None` when `panel` has no toggle button.
    pub fn panel_center(
        cx: i32,
        bottom_cy: i32,
        spacing: u32,
        panel: HudPanel,
    ) -> Option<(i32, i32)> {
        let index = PANEL_KINDS.iter().position(|kind| *kind == panel)?;
        Some((
            cx,
            bottom_cy - (NUMBER_OF_BUTTONS - 1 - index) as i32 * spacing as i32,
        ))
    }

    /// Computes the smallest axis-aligned bounding box that encloses all button circles.
    fn enclosing_bounds(positions: &[(i32, i32); NUMBER_OF_BUTTONS], button_r: u32) -> Bounds {
        let r = button_r as i32;
        let min_x = positions.iter().map(|(x, _)| x - r).min().unwrap();
        let min_y = positions.iter().map(|(_, y)| y - r).min().unwrap();
        let max_x = positions.iter().map(|(x, _)| x + r).max().unwrap();
        let max_y = positions.iter().map(|(_, y)| y + r).max().unwrap();
        Bounds::new(min_x, min_y, (max_x - min_x) as u32, (max_y - min_y) as u32)
    }

    /// Returns the display label for the button currently under the mouse
    /// cursor, or `None` when no button is hovered.
    ///
    /// # Returns
    ///
    /// * `Some(String)` with the panel name and optional binding, or `None`.
    pub fn hover_text(&self, keybindings: &KeyBindings) -> Option<String> {
        self.buttons
            .iter()
            .zip(self.panel_kinds)
            .find(|(button, _)| button.is_hovered())
            .and_then(|(_, panel)| panel.tooltip(keybindings))
    }

    /// Sets the unspent talent-points indicator on the Talents button.
    ///
    /// Displays a small red number badge in the upper-right corner when
    /// `count > 0`, and hides the badge when `count == 0`. Counts above 99
    /// are clamped to `"99+"` to fit within the circle.
    ///
    /// # Arguments
    ///
    /// * `count` - Number of unspent talent points.
    pub fn set_talent_points_badge(&mut self, count: u8) {
        let badge = if count == 0 {
            None
        } else if count > 99 {
            Some("99+".to_owned())
        } else {
            Some(count.to_string())
        };
        self.buttons[TALENTS_BUTTON_INDEX].set_badge(badge);
    }

    /// Sets the draw opacity for all buttons in the bar.
    ///
    /// # Arguments
    ///
    /// * `alpha` - Opacity value (0 = invisible, 255 = fully opaque).
    pub fn set_alpha(&mut self, alpha: u8) {
        for btn in &mut self.buttons {
            btn.set_draw_alpha(alpha);
        }
    }

    /// Sets the draw opacity for one panel toggle button.
    ///
    /// # Arguments
    ///
    /// * `panel` - Panel whose button should be updated.
    /// * `alpha` - Opacity value (0 = invisible, 255 = fully opaque).
    pub fn set_panel_alpha(&mut self, panel: HudPanel, alpha: u8) {
        if let Some(index) = self.panel_kinds.iter().position(|kind| *kind == panel) {
            self.buttons[index].set_draw_alpha(alpha);
        }
    }
}

impl Widget for HudButtonBar {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        self.bounds.x = x;
        self.bounds.y = y;
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        for (i, btn) in self.buttons.iter_mut().enumerate() {
            if btn.handle_event(event) == EventResponse::Consumed {
                self.pending_actions
                    .push(WidgetAction::TogglePanel(self.panel_kinds[i]));
                return EventResponse::Consumed;
            }
        }
        EventResponse::Ignored
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        for btn in &mut self.buttons {
            btn.render(ctx)?;
        }
        Ok(())
    }

    fn take_actions(&mut self) -> Vec<WidgetAction> {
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

    #[test]
    fn compute_positions_vertical_column() {
        // Column centered at x=100, bottom button at y=300, spacing 40.
        let positions = HudButtonBar::compute_positions(100, 300, 40);

        // All buttons share the same X.
        assert!(positions.iter().all(|(x, _)| *x == 100));

        // Ordered top to bottom with equal spacing.
        assert_eq!(positions[0].1, 100); // 300 - 5*40 (Minimap)
        assert_eq!(positions[1].1, 140); // 300 - 4*40 (Journal)
        assert_eq!(positions[2].1, 180); // 300 - 3*40 (Skills)
        assert_eq!(positions[3].1, 220); // 300 - 2*40 (Talents)
        assert_eq!(positions[4].1, 260); // 300 - 40   (Inventory)
        assert_eq!(positions[5].1, 300); // 300         (Settings)
    }

    #[test]
    fn minimap_button_position_is_owned_by_bar() {
        assert_eq!(
            HudButtonBar::panel_center(100, 300, 40, HudPanel::Minimap),
            Some((100, 100))
        );
    }

    #[test]
    fn enclosing_bounds_covers_all_buttons() {
        let positions = HudButtonBar::compute_positions(200, 300, 40);
        let bounds = HudButtonBar::enclosing_bounds(&positions, 16);

        for (cx, cy) in &positions {
            assert!(bounds.contains_point(*cx, *cy));
        }
    }

    #[test]
    fn click_produces_toggle_action() {
        let bar = HudButtonBar::new(200, 300, 40, 16);
        let positions = HudButtonBar::compute_positions(200, 300, 40);
        let (cx, cy) = positions[4]; // Inventory button

        let mut bar = bar;
        let resp = bar.handle_event(&UiEvent::MouseClick {
            x: cx,
            y: cy,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);

        let actions = bar.take_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            WidgetAction::TogglePanel(HudPanel::Inventory) => {}
            other => panic!("Expected TogglePanel(Inventory), got {:?}", other),
        }
    }

    #[test]
    fn click_outside_all_buttons_ignored() {
        let mut bar = HudButtonBar::new(200, 300, 40, 16);
        let resp = bar.handle_event(&UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
        assert!(bar.take_actions().is_empty());
    }

    #[test]
    fn take_actions_drains() {
        let mut bar = HudButtonBar::new(200, 300, 40, 16);
        let positions = HudButtonBar::compute_positions(200, 300, 40);
        let (cx, cy) = positions[0]; // Journal button (first active button)

        bar.handle_event(&UiEvent::MouseClick {
            x: cx,
            y: cy,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(bar.take_actions().len(), 1);
        // Second drain should be empty
        assert!(bar.take_actions().is_empty());
    }

    #[test]
    fn set_talent_points_badge_toggles_indicator() {
        let mut bar = HudButtonBar::new(200, 300, 40, 16);

        // Initially no badge.
        assert!(bar.buttons[TALENTS_BUTTON_INDEX].badge_text().is_none());

        bar.set_talent_points_badge(1);
        assert_eq!(bar.buttons[TALENTS_BUTTON_INDEX].badge_text(), Some("1"));

        bar.set_talent_points_badge(42);
        assert_eq!(bar.buttons[TALENTS_BUTTON_INDEX].badge_text(), Some("42"));

        bar.set_talent_points_badge(0);
        assert!(bar.buttons[TALENTS_BUTTON_INDEX].badge_text().is_none());

        bar.set_talent_points_badge(200);
        assert_eq!(bar.buttons[TALENTS_BUTTON_INDEX].badge_text(), Some("99+"));
    }
}
