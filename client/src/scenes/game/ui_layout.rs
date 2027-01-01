//! HUD layout across UI-viewport changes.
//!
//! The game scene's HUD lives in a UI space whose size depends on the UI
//! scale (`960 × 540` at 100%, `1920 × 1080` at 50%). This module owns:
//!
//! * The default top-left position of every movable panel for a given UI
//!   size ([`UiAnchors`] helpers). These are the single source of truth for
//!   [`GameScene::new`], profile resets and relayout.
//! * [`PanelPlacement`], which remembers how a movable panel is anchored
//!   (following its default, or pinned to the nearest viewport edge/centre)
//!   so a UI-size change is reversible instead of lossily clamping.
//! * [`GameScene::refresh_ui_viewport`], the single, event-driven entry point
//!   that resolves the effective UI scale and re-lays-out the HUD.

use crate::{
    state::AppState,
    ui::{
        hud::{button_bar::HudButtonBar, compass::Compass, minimap_widget::MinimapWidget},
        widget::{Bounds, HudPanel, Widget},
        widgets::title_bar::clamp_to_size,
    },
    ui_viewport::{self, UiViewport},
};

use super::{
    CHATBOX_H, CHATBOX_W, GameScene, HUD_BTN_SPACING, HUD_BUTTON_RADIUS, HUD_PANEL_H, HUD_PANEL_W,
    INV_PANEL_H, INV_PANEL_W, MODE_BTN_RADIUS, SETTINGS_PANEL_H, SKILLS_PANEL_H, SKILLS_PANEL_W,
    SkillBar, TALENT_PANEL_H, TALENT_PANEL_W, UiAnchors,
};

impl UiAnchors {
    /// Computes all anchored HUD coordinates for a UI viewport.
    ///
    /// # Arguments
    ///
    /// * `viewport` - The UI viewport to lay out.
    ///
    /// # Returns
    ///
    /// * The anchors for `viewport.size()`.
    pub(super) fn for_viewport(viewport: UiViewport) -> Self {
        Self::for_size(viewport.width(), viewport.height())
    }

    /// Returns the UI viewport size these anchors were computed for.
    ///
    /// # Returns
    ///
    /// * `(ui_w, ui_h)`.
    pub(super) const fn size(&self) -> (u32, u32) {
        (self.ui_w, self.ui_h)
    }

    /// Top-left of a `w`-wide, `h`-tall HUD panel centred above the HUD.
    fn hud_panel_pos(&self, w: u32, h: u32) -> (i32, i32) {
        (
            self.hud_center_x - w as i32 / 2,
            self.panel_bottom - h as i32,
        )
    }

    /// Default top-left position of the skills panel.
    pub(super) fn skills_panel_pos(&self) -> (i32, i32) {
        self.hud_panel_pos(SKILLS_PANEL_W, SKILLS_PANEL_H)
    }

    /// Default top-left position of the inventory panel.
    pub(super) fn inventory_panel_pos(&self) -> (i32, i32) {
        self.hud_panel_pos(INV_PANEL_W, INV_PANEL_H)
    }

    /// Default top-left position of the settings panel.
    pub(super) fn settings_panel_pos(&self) -> (i32, i32) {
        self.hud_panel_pos(HUD_PANEL_W, SETTINGS_PANEL_H)
    }

    /// Default top-left position of the talent panel (the standard HUD panel
    /// slot, clamped because the talent panel is larger than that slot).
    pub(super) fn talent_panel_pos(&self) -> (i32, i32) {
        let (x, y) = self.hud_panel_pos(HUD_PANEL_W, HUD_PANEL_H);
        clamp_to_size(x, y, TALENT_PANEL_W, TALENT_PANEL_H, self.size())
    }

    /// Default top-left position of the journal panel.
    pub(super) fn journal_panel_pos(&self) -> (i32, i32) {
        (self.journal_panel_x, self.journal_panel_y)
    }

    /// Default bounds of the chat window.
    pub(super) fn chat_bounds(&self) -> Bounds {
        Bounds::new(self.chatbox_x, self.chatbox_y, CHATBOX_W, CHATBOX_H)
    }

    /// Default top-left position of the compass.
    pub(super) fn compass_pos(&self) -> (i32, i32) {
        let b = *Compass::new(self.compass_cx, self.compass_cy).bounds();
        (b.x, b.y)
    }

    /// Default top-left position of the helper window.
    pub(super) fn helper_window_pos(&self) -> (i32, i32) {
        (self.helper_window_x, self.helper_window_y)
    }

    /// Centre of the collapsed minimap button in the HUD button bar.
    pub(super) fn minimap_button_center(&self) -> (i32, i32) {
        HudButtonBar::panel_center(
            self.hud_btn_cx,
            self.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HudPanel::Minimap,
        )
        .expect("HUD button bar must include the minimap button")
    }

    /// Default top-left position of the expanded minimap window.
    pub(super) fn minimap_window_pos(&self) -> (i32, i32) {
        let (cx, cy) = self.minimap_button_center();
        MinimapWidget::default_expanded_position(cx, cy, HUD_BUTTON_RADIUS, self.ui_w)
    }

    /// Top-left position that centres a `size` window in the viewport.
    pub(super) fn centered_pos(&self, size: (u32, u32)) -> (i32, i32) {
        (
            (self.ui_w as i32 - size.0 as i32) / 2,
            (self.ui_h as i32 - size.1 as i32) / 2,
        )
    }
}

/// How one axis of a panel is pinned to the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AxisAnchor {
    /// Offset of the panel's start edge from the viewport's start edge.
    Start(i32),
    /// Offset of the panel's centre from the viewport's centre.
    Center(i32),
    /// Offset of the panel's end edge from the viewport's end edge.
    End(i32),
}

impl AxisAnchor {
    /// Anchors a span to whichever viewport reference (start, centre, end)
    /// it is closest to.
    ///
    /// # Arguments
    ///
    /// * `pos` - Span start.
    /// * `len` - Span length.
    /// * `extent` - Viewport length on this axis.
    ///
    /// # Returns
    ///
    /// * The anchor; edges win ties with the centre.
    fn from_span(pos: i32, len: u32, extent: u32) -> Self {
        // Saturating: saved profile positions are untrusted and may be huge.
        let (len, extent) = (len as i32, extent as i32);
        let start = pos;
        let end = extent.saturating_sub(pos.saturating_add(len));
        let center = pos.saturating_add(len / 2).saturating_sub(extent / 2);
        if center.unsigned_abs() < start.unsigned_abs().min(end.unsigned_abs()) {
            Self::Center(center)
        } else if end.unsigned_abs() < start.unsigned_abs() {
            Self::End(end)
        } else {
            Self::Start(start)
        }
    }

    /// Resolves the anchor to a span start in a viewport of `extent`.
    ///
    /// # Arguments
    ///
    /// * `len` - Span length.
    /// * `extent` - Viewport length on this axis.
    ///
    /// # Returns
    ///
    /// * The span start (not clamped).
    fn resolve(self, len: u32, extent: u32) -> i32 {
        let (len, extent) = (len as i32, extent as i32);
        match self {
            Self::Start(o) => o,
            Self::Center(o) => (extent / 2).saturating_add(o).saturating_sub(len / 2),
            Self::End(o) => (extent - len).saturating_sub(o),
        }
    }
}

/// A panel position expressed relative to the viewport edges or centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PanelAnchor {
    x: AxisAnchor,
    y: AxisAnchor,
}

impl PanelAnchor {
    /// Anchors a rectangle to its nearest viewport edges/centre.
    ///
    /// # Arguments
    ///
    /// * `pos` - Top-left position.
    /// * `size` - `(width, height)`.
    /// * `ui_size` - Viewport `(width, height)` the position is in.
    ///
    /// # Returns
    ///
    /// * The anchor.
    fn from_rect(pos: (i32, i32), size: (u32, u32), ui_size: (u32, u32)) -> Self {
        Self {
            x: AxisAnchor::from_span(pos.0, size.0, ui_size.0),
            y: AxisAnchor::from_span(pos.1, size.1, ui_size.1),
        }
    }

    /// Resolves the anchor to a top-left position in a viewport.
    ///
    /// # Arguments
    ///
    /// * `size` - `(width, height)` of the panel.
    /// * `ui_size` - Target viewport `(width, height)`.
    ///
    /// # Returns
    ///
    /// * The unclamped top-left position.
    fn resolve(self, size: (u32, u32), ui_size: (u32, u32)) -> (i32, i32) {
        (
            self.x.resolve(size.0, ui_size.0),
            self.y.resolve(size.1, ui_size.1),
        )
    }
}

/// Tracks a movable panel's placement across UI-viewport size changes.
///
/// A panel that sits at its default position follows the default layout.
/// A panel the player moved is anchored to its nearest viewport edge or
/// centre. `placed` is the position last applied by the layout; a differing
/// live position means the player moved the panel since, so the anchor is
/// recomputed. Untouched panels keep their anchor even when they had to be
/// clamped, which makes shrinking and re-growing the UI reversible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PanelPlacement {
    /// `None` while the panel follows its default position.
    anchor: Option<PanelAnchor>,
    /// Position last applied by the layout.
    placed: (i32, i32),
}

impl PanelPlacement {
    /// Creates a placement for a panel sitting at its default position.
    ///
    /// # Arguments
    ///
    /// * `pos` - The panel's default (and current) top-left position.
    ///
    /// # Returns
    ///
    /// * A placement that follows the default layout.
    pub(super) const fn at_default(pos: (i32, i32)) -> Self {
        Self {
            anchor: None,
            placed: pos,
        }
    }

    /// Re-anchors a panel at `pos` in the `from_ui` viewport and resolves it
    /// into the `to_ui` viewport, allowing the panel's size to change between
    /// viewports (for example a resizable chat window clamped to fit).
    ///
    /// # Arguments
    ///
    /// * `pos` - Panel top-left in the `from_ui` viewport.
    /// * `from_size` - Panel `(width, height)` in `from_ui`.
    /// * `to_size` - Panel `(width, height)` in `to_ui`.
    /// * `from_default` - The panel's default position in `from_ui`.
    /// * `from_ui` - Viewport size `pos` is expressed in.
    /// * `to_default` - The panel's default position in `to_ui`.
    /// * `to_ui` - Target viewport size.
    ///
    /// # Returns
    ///
    /// * The clamped top-left position in `to_ui`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_resized(
        &mut self,
        pos: (i32, i32),
        from_size: (u32, u32),
        to_size: (u32, u32),
        from_default: (i32, i32),
        from_ui: (u32, u32),
        to_default: (i32, i32),
        to_ui: (u32, u32),
    ) -> (i32, i32) {
        self.anchor =
            (pos != from_default).then(|| PanelAnchor::from_rect(pos, from_size, from_ui));
        self.resolve(to_size, to_default, to_ui)
    }

    /// Re-anchors a panel at `pos` in the `from_ui` viewport and resolves it
    /// into the `to_ui` viewport.
    ///
    /// # Arguments
    ///
    /// * `pos` - Panel top-left in the `from_ui` viewport.
    /// * `size` - Panel `(width, height)`.
    /// * `from_default` - The panel's default position in `from_ui`.
    /// * `from_ui` - Viewport size `pos` is expressed in.
    /// * `to_default` - The panel's default position in `to_ui`.
    /// * `to_ui` - Target viewport size.
    ///
    /// # Returns
    ///
    /// * The clamped top-left position in `to_ui`.
    pub(super) fn place(
        &mut self,
        pos: (i32, i32),
        size: (u32, u32),
        from_default: (i32, i32),
        from_ui: (u32, u32),
        to_default: (i32, i32),
        to_ui: (u32, u32),
    ) -> (i32, i32) {
        self.place_resized(pos, size, size, from_default, from_ui, to_default, to_ui)
    }

    /// Moves a panel from the `prev_ui` to the `next_ui` viewport, accounting
    /// for a size change between viewports.
    ///
    /// # Arguments
    ///
    /// * `current` - The panel's live top-left position in `prev_ui`.
    /// * `prev_size` - Panel `(width, height)` in `prev_ui`.
    /// * `next_size` - Panel `(width, height)` in `next_ui`.
    /// * `prev_default` - The panel's default position in `prev_ui`.
    /// * `prev_ui` - Current viewport size.
    /// * `next_default` - The panel's default position in `next_ui`.
    /// * `next_ui` - New viewport size.
    ///
    /// # Returns
    ///
    /// * The clamped top-left position in `next_ui`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn relayout_resized(
        &mut self,
        current: (i32, i32),
        prev_size: (u32, u32),
        next_size: (u32, u32),
        prev_default: (i32, i32),
        prev_ui: (u32, u32),
        next_default: (i32, i32),
        next_ui: (u32, u32),
    ) -> (i32, i32) {
        if current != self.placed {
            self.place_resized(
                current,
                prev_size,
                next_size,
                prev_default,
                prev_ui,
                next_default,
                next_ui,
            )
        } else {
            self.resolve(next_size, next_default, next_ui)
        }
    }

    /// Moves a panel from the `prev_ui` to the `next_ui` viewport.
    ///
    /// # Arguments
    ///
    /// * `current` - The panel's live top-left position in `prev_ui`.
    /// * `size` - Panel `(width, height)`.
    /// * `prev_default` - The panel's default position in `prev_ui`.
    /// * `prev_ui` - Current viewport size.
    /// * `next_default` - The panel's default position in `next_ui`.
    /// * `next_ui` - New viewport size.
    ///
    /// # Returns
    ///
    /// * The clamped top-left position in `next_ui`.
    pub(super) fn relayout(
        &mut self,
        current: (i32, i32),
        size: (u32, u32),
        prev_default: (i32, i32),
        prev_ui: (u32, u32),
        next_default: (i32, i32),
        next_ui: (u32, u32),
    ) -> (i32, i32) {
        self.relayout_resized(
            current,
            size,
            size,
            prev_default,
            prev_ui,
            next_default,
            next_ui,
        )
    }

    /// Records the position a widget actually settled at after the layout
    /// applied [`Self::relayout`]'s result (widgets may re-clamp).
    ///
    /// # Arguments
    ///
    /// * `pos` - The widget's live top-left position.
    pub(super) fn settle(&mut self, pos: (i32, i32)) {
        self.placed = pos;
    }

    /// Resolves the current anchor (or default) into a viewport.
    fn resolve(
        &mut self,
        size: (u32, u32),
        default: (i32, i32),
        ui_size: (u32, u32),
    ) -> (i32, i32) {
        let (x, y) = self.anchor.map_or(default, |a| a.resolve(size, ui_size));
        let pos = clamp_to_size(x, y, size.0, size.1, ui_size);
        self.placed = pos;
        pos
    }
}

/// Tracks a resizable panel's preferred `(width, height)` across UI-viewport
/// size changes so temporary viewport clamping is reversible.
///
/// Mirrors [`PanelPlacement`]: `placed` is the `(width, height)` last applied
/// by layout; a differing live size means the player resized the panel since,
/// so `preferred` is updated. Untouched panels retain `preferred` even when
/// clamped to fit a smaller viewport, restoring the original size when the UI
/// grows back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ResizableSize {
    preferred: (u32, u32),
    placed: (u32, u32),
}

impl ResizableSize {
    /// Creates size tracking for a panel at its initial `(width, height)`.
    ///
    /// # Arguments
    ///
    /// * `size` - Initial `(width, height)` in UI pixels.
    ///
    /// # Returns
    ///
    /// * A new [`ResizableSize`].
    pub(super) const fn new(size: (u32, u32)) -> Self {
        Self {
            preferred: size,
            placed: size,
        }
    }

    /// Resolves the preferred `(width, height)` for the next viewport,
    /// adopting `current` first if the user resized the panel since the last
    /// layout pass.
    ///
    /// # Arguments
    ///
    /// * `current` - The widget's live `(width, height)` before relayout.
    ///
    /// # Returns
    ///
    /// * Preferred `(width, height)` before clamping to the target viewport.
    pub(super) fn relayout(&mut self, current: (u32, u32)) -> (u32, u32) {
        if current != self.placed {
            self.preferred = current;
        }
        self.preferred
    }

    /// Records the actual `(width, height)` the widget settled at after
    /// viewport clamping.
    ///
    /// # Arguments
    ///
    /// * `actual` - The widget's live `(width, height)` after relayout.
    pub(super) fn settle(&mut self, actual: (u32, u32)) {
        self.placed = actual;
    }
}

/// Placements of every movable HUD panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PanelPlacements {
    pub skills: PanelPlacement,
    pub inventory: PanelPlacement,
    pub settings: PanelPlacement,
    pub talent: PanelPlacement,
    pub journal: PanelPlacement,
    pub chat: PanelPlacement,
    pub chat_size: ResizableSize,
    pub compass: PanelPlacement,
    pub helper: PanelPlacement,
    pub minimap: PanelPlacement,
    pub announcement: PanelPlacement,
}

impl PanelPlacements {
    /// Placements for every panel at its default position.
    ///
    /// # Arguments
    ///
    /// * `a` - Anchors of the current viewport.
    ///
    /// # Returns
    ///
    /// * Default placements.
    pub(super) fn defaults(a: &UiAnchors) -> Self {
        let chat = a.chat_bounds();
        Self {
            skills: PanelPlacement::at_default(a.skills_panel_pos()),
            inventory: PanelPlacement::at_default(a.inventory_panel_pos()),
            settings: PanelPlacement::at_default(a.settings_panel_pos()),
            talent: PanelPlacement::at_default(a.talent_panel_pos()),
            journal: PanelPlacement::at_default(a.journal_panel_pos()),
            chat: PanelPlacement::at_default((chat.x, chat.y)),
            chat_size: ResizableSize::new((chat.width, chat.height)),
            compass: PanelPlacement::at_default(a.compass_pos()),
            helper: PanelPlacement::at_default(a.helper_window_pos()),
            minimap: PanelPlacement::at_default(a.minimap_window_pos()),
            announcement: PanelPlacement::at_default((0, 0)),
        }
    }
}

/// Top-left position and size of a widget's bounds.
fn pos_size(b: &Bounds) -> ((i32, i32), (u32, u32)) {
    ((b.x, b.y), (b.width, b.height))
}

impl GameScene {
    /// Resolves the effective UI scale from the user's preference and the
    /// current display, and re-lays-out the HUD when it changed.
    ///
    /// Cheap when nothing changed (one comparison), so it is called once per
    /// frame from `update`, on scene entry, after a profile loads and after a
    /// UI-scale setting is applied.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state (settings and display metrics).
    pub(super) fn refresh_ui_viewport(&mut self, app_state: &AppState<'_>) {
        let metrics = app_state.display_metrics;
        let requested = app_state.settings.ui_scale;
        if self.ui_viewport_inputs == Some((requested, metrics)) {
            return;
        }
        self.ui_viewport_inputs = Some((requested, metrics));
        if self.settings_panel.is_visible() {
            self.settings_panel
                .sync_ui_scale(&metrics.allowed_ui_scales(), requested);
        }
        let next = UiViewport::from_scale(metrics.effective_ui_scale(requested));
        self.apply_ui_viewport(next);
    }

    /// Switches the HUD to `next` and repositions every widget.
    ///
    /// Also makes `next` the active viewport for the rest of the current
    /// callback.
    ///
    /// # Arguments
    ///
    /// * `next` - The new UI viewport.
    pub(super) fn apply_ui_viewport(&mut self, next: UiViewport) {
        let prev = self.ui_viewport;
        if next == prev {
            return;
        }
        self.ui_viewport = next;
        ui_viewport::set_active(next);
        log::info!(
            "UI viewport {}x{} -> {}x{} (scale {:.3})",
            prev.width(),
            prev.height(),
            next.width(),
            next.height(),
            next.scale()
        );

        let pa = UiAnchors::for_viewport(prev);
        let na = UiAnchors::for_viewport(next);
        self.layout_fixed_widgets(&na);
        self.relayout_movable_panels(&pa, &na);

        // Transient popups.
        if self.cert_dialog.is_some()
            && let Some(m) = self.certificate_mismatch.as_ref()
        {
            self.cert_dialog = Some(crate::ui::forms::cert_dialog::CertDialog::new(
                &m.host,
                &m.expected_fingerprint,
                &m.received_fingerprint,
            ));
        }
        // The picker is anchored to a skill-bar slot that just moved.
        if self.skill_picker.is_visible() {
            self.skill_picker.hide();
        }
    }

    /// Positions the HUD widgets that are not player-movable.
    ///
    /// # Arguments
    ///
    /// * `a` - Anchors of the target viewport.
    pub(super) fn layout_fixed_widgets(&mut self, a: &UiAnchors) {
        self.skill_bar.set_position(a.skill_bar_x, a.skill_bar_y);
        self.vitality_bars.x = a.vitality_x;
        self.vitality_bars.y = a.vitality_y;
        self.rank_progress_line
            .set_position(a.rank_line_x, a.rank_line_y);
        self.weapon_armor_panel
            .set_position(a.weapon_armor_x, a.weapon_armor_y);
        let wap = *self.weapon_armor_panel.bounds();
        self.spell_effect_icons.set_layout(
            a.positive_icons_x,
            wap.x + wap.width as i32,
            a.vitality_x,
            a.vitality_y,
        );
        self.helper_toggle_button
            .set_position(a.helper_toggle_btn_x, a.helper_toggle_btn_y);
        self.mode_button
            .set_center(a.mode_btn_cx, a.mode_btn_cy, MODE_BTN_RADIUS);
        self.hud_buttons.reposition(
            a.hud_btn_cx,
            a.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HUD_BUTTON_RADIUS,
        );
        let (mcx, mcy) = a.minimap_button_center();
        self.minimap_widget
            .set_button_center(mcx, mcy, HUD_BUTTON_RADIUS);

        let kb = *self.keyboard.bounds();
        self.keyboard.set_position(
            (a.ui_w as i32 - kb.width as i32) / 2,
            a.ui_h as i32 - kb.height as i32 - SkillBar::height() as i32 - 8,
        );
        self.look_panel.set_position(a.look_panel_x, a.look_panel_y);
        self.shop_panel.set_position(a.shop_panel_x, a.shop_panel_y);
    }

    /// Moves every player-movable panel from the `pa` to the `na` viewport.
    ///
    /// # Arguments
    ///
    /// * `pa` - Anchors of the previous viewport.
    /// * `na` - Anchors of the new viewport.
    fn relayout_movable_panels(&mut self, pa: &UiAnchors, na: &UiAnchors) {
        let (pu, nu) = (pa.size(), na.size());

        macro_rules! relayout_widget {
            ($widget:expr, $placement:expr, $prev_def:expr, $next_def:expr) => {{
                let (cur, size) = pos_size($widget.bounds());
                let (x, y) = $placement.relayout(cur, size, $prev_def, pu, $next_def, nu);
                $widget.set_position(x, y);
                let b = *$widget.bounds();
                $placement.settle((b.x, b.y));
            }};
        }

        relayout_widget!(
            self.skills_panel,
            self.panel_placements.skills,
            pa.skills_panel_pos(),
            na.skills_panel_pos()
        );
        relayout_widget!(
            self.inventory_panel,
            self.panel_placements.inventory,
            pa.inventory_panel_pos(),
            na.inventory_panel_pos()
        );
        relayout_widget!(
            self.settings_panel,
            self.panel_placements.settings,
            pa.settings_panel_pos(),
            na.settings_panel_pos()
        );
        relayout_widget!(
            self.talent_panel,
            self.panel_placements.talent,
            pa.talent_panel_pos(),
            na.talent_panel_pos()
        );
        relayout_widget!(
            self.journal_panel,
            self.panel_placements.journal,
            pa.journal_panel_pos(),
            na.journal_panel_pos()
        );
        relayout_widget!(
            self.compass,
            self.panel_placements.compass,
            pa.compass_pos(),
            na.compass_pos()
        );
        relayout_widget!(
            self.helper_window,
            self.panel_placements.helper,
            pa.helper_window_pos(),
            na.helper_window_pos()
        );
        if let Some(window) = self.announcement_window.as_mut() {
            let size = (window.bounds().width, window.bounds().height);
            relayout_widget!(
                window,
                self.panel_placements.announcement,
                pa.centered_pos(size),
                na.centered_pos(size)
            );
        }

        let chat = *self.chat_box.bounds();
        let desired_chat_size = self
            .panel_placements
            .chat_size
            .relayout((chat.width, chat.height));
        let next_chat_size = (
            desired_chat_size
                .0
                .clamp(crate::ui::hud::chat_box::CHAT_MIN_W, nu.0),
            desired_chat_size
                .1
                .clamp(crate::ui::hud::chat_box::CHAT_MIN_H, nu.1),
        );
        let pc = pa.chat_bounds();
        let nc = na.chat_bounds();
        let (x, y) = self.panel_placements.chat.relayout_resized(
            (chat.x, chat.y),
            (chat.width, chat.height),
            next_chat_size,
            (pc.x, pc.y),
            pu,
            (nc.x, nc.y),
            nu,
        );
        self.chat_box
            .set_window_bounds(Bounds::new(x, y, next_chat_size.0, next_chat_size.1));
        let chat = *self.chat_box.bounds();
        self.panel_placements.chat.settle((chat.x, chat.y));
        self.panel_placements
            .chat_size
            .settle((chat.width, chat.height));

        let (mx, my) = self.minimap_widget.expanded_position();
        let size = self.minimap_widget.expanded_size();
        let (x, y) = self.panel_placements.minimap.relayout(
            (mx, my),
            size,
            pa.minimap_window_pos(),
            pu,
            na.minimap_window_pos(),
            nu,
        );
        self.minimap_widget.set_expanded_position(x, y);
        self.panel_placements
            .minimap
            .settle(self.minimap_widget.expanded_position());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::game::{HELPER_WINDOW_W, JOURNAL_PANEL_H, JOURNAL_PANEL_W};

    const SMALL: (u32, u32) = (960, 540);
    const LARGE: (u32, u32) = (1920, 1080);

    #[test]
    fn axis_anchor_picks_nearest_reference_and_round_trips() {
        assert_eq!(AxisAnchor::from_span(10, 100, 960), AxisAnchor::Start(10));
        assert_eq!(AxisAnchor::from_span(850, 100, 960), AxisAnchor::End(10));
        assert_eq!(AxisAnchor::from_span(440, 100, 960), AxisAnchor::Center(10));
        for pos in [-5, 0, 10, 300, 430, 850, 860] {
            let a = AxisAnchor::from_span(pos, 100, 960);
            assert_eq!(a.resolve(100, 960), pos, "{a:?}");
        }
    }

    #[test]
    fn anchored_panel_keeps_edge_distance_when_ui_grows() {
        let mut p = PanelPlacement::at_default((0, 0));
        // Dragged to 10 px from the right/bottom edges of a 960×540 UI.
        let pos = p.relayout((650, 330), (300, 200), (0, 0), SMALL, (0, 0), LARGE);
        assert_eq!(pos, (1920 - 300 - 10, 1080 - 200 - 10));
    }

    #[test]
    fn default_panel_follows_default_position() {
        let mut p = PanelPlacement::at_default((330, 100));
        let pos = p.relayout((330, 100), (300, 200), (330, 100), SMALL, (810, 640), LARGE);
        assert_eq!(pos, (810, 640));
        let back = p.relayout(pos, (300, 200), (810, 640), LARGE, (330, 100), SMALL);
        assert_eq!(back, (330, 100));
    }

    #[test]
    fn shrinking_then_growing_is_reversible() {
        let mut p = PanelPlacement::at_default((0, 0));
        // Player places the panel left of centre at 50% UI scale.
        let placed = (700, 20);
        let small = p.relayout(placed, (300, 200), (0, 0), LARGE, (0, 0), SMALL);
        assert!(small.0 + 300 <= 960 && small.1 + 200 <= 540);
        let large = p.relayout(small, (300, 200), (0, 0), SMALL, (0, 0), LARGE);
        assert_eq!(large, placed);
    }

    #[test]
    fn moving_a_panel_after_relayout_re_anchors_it() {
        let mut p = PanelPlacement::at_default((0, 0));
        let small = p.relayout((1500, 20), (300, 200), (0, 0), LARGE, (0, 0), SMALL);
        // Player drags it to the top-left corner in the small UI.
        assert_ne!(small, (5, 5));
        let large = p.relayout((5, 5), (300, 200), (0, 0), SMALL, (0, 0), LARGE);
        assert_eq!(large, (5, 5));
    }

    #[test]
    fn place_converts_saved_positions_between_ui_sizes() {
        let mut p = PanelPlacement::at_default((0, 0));
        let a_small = UiAnchors::for_size(SMALL.0, SMALL.1);
        let a_large = UiAnchors::for_size(LARGE.0, LARGE.1);
        let size = (INV_PANEL_W, INV_PANEL_H);
        // A panel saved at its 960×540 default lands at the 1920×1080 default.
        let pos = p.place(
            a_small.inventory_panel_pos(),
            size,
            a_small.inventory_panel_pos(),
            SMALL,
            a_large.inventory_panel_pos(),
            LARGE,
        );
        assert_eq!(pos, a_large.inventory_panel_pos());
    }

    #[test]
    fn default_positions_stay_inside_supported_viewports() {
        for (w, h) in [SMALL, (1280, 720), LARGE] {
            let a = UiAnchors::for_size(w, h);
            for (pos, size) in [
                (a.skills_panel_pos(), (SKILLS_PANEL_W, SKILLS_PANEL_H)),
                (a.inventory_panel_pos(), (INV_PANEL_W, INV_PANEL_H)),
                (a.settings_panel_pos(), (HUD_PANEL_W, SETTINGS_PANEL_H)),
                (a.talent_panel_pos(), (TALENT_PANEL_W, TALENT_PANEL_H)),
                (a.journal_panel_pos(), (JOURNAL_PANEL_W, JOURNAL_PANEL_H)),
                (a.helper_window_pos(), (HELPER_WINDOW_W, 1)),
            ] {
                assert!(pos.0 >= 0 && pos.1 >= 0, "{pos:?} in {w}x{h}");
                assert!(pos.0 + size.0 as i32 <= w as i32, "{pos:?} in {w}x{h}");
                assert!(pos.1 + size.1 as i32 <= h as i32, "{pos:?} in {w}x{h}");
            }
        }
    }

    #[test]
    fn chat_box_size_restores_after_temporary_viewport_shrink() {
        let mut scene = GameScene::new();
        let large = UiViewport::from_scale(0.5);
        let small = UiViewport::NATIVE;

        scene.apply_ui_viewport(large);
        scene
            .chat_box
            .set_window_bounds(Bounds::new(20, 20, 1200, 600));
        assert_eq!(
            (
                scene.chat_box.bounds().width,
                scene.chat_box.bounds().height
            ),
            (1200, 600)
        );

        scene.apply_ui_viewport(small);
        assert_eq!(
            (
                scene.chat_box.bounds().width,
                scene.chat_box.bounds().height
            ),
            (960, 540)
        );

        scene.apply_ui_viewport(large);
        assert_eq!(
            (
                scene.chat_box.bounds().width,
                scene.chat_box.bounds().height
            ),
            (1200, 600)
        );
    }
}
