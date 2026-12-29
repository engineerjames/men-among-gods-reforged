//! Shop / depot / grave overlay panel.
//!
//! Renders an 8-column grid of up to 62 item slots (shops, depots, and graves
//! all use the same layout). Occupied slots are packed to the front and the
//! panel only shows as many rows as needed, but every cell still maps back to
//! its original server slot index so `CmdShop` packets are unchanged. Shows
//! sell/buy price labels at the bottom. The panel is dragged by its title bar.
//! Clicking outside a grave closes it, while shops and depots remain
//! open so other HUD panels can be used alongside them.

use mag_core::depot::{
    DEPOT_TAB_COUNT, format_gold_with_commas, format_tab_cost_short, tab_unlock_cost_silver,
};
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use super::settings_panel::{btn_bg, btn_border};
use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget, WidgetAction};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::title_bar::{TitleBar, clamp_to_viewport};

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Size of each item cell (sprite slot) in pixels.
const CELL: i32 = 35;

/// Number of item columns in the grid.
const GRID_COLS: usize = 8;

/// Maximum number of item rows in the grid.
const GRID_ROWS: usize = 8;

/// Maximum number of shop item slots.
const SHOP_SLOTS: usize = 62;

/// Inner padding from the panel edge to the item grid.
const PAD_X: i32 = 8;

/// Vertical offset from the panel top to the first grid row (leaves room for
/// the title bar).
const PAD_TOP: i32 = 20;

/// Extra height below the grid for the sell/buy price text.
const PRICE_AREA_H: i32 = 24;

/// Height reserved for the depot tab bar above the item grid.
const DEPOT_TAB_BAR_H: i32 = 22;

/// Width and height of each depot tab button (`7 * 38 + 6 * 2 = 278` inside `280`).
const DEPOT_TAB_BTN_W: u32 = 38;
const DEPOT_TAB_BTN_H: u32 = 18;
/// Horizontal gap between adjacent depot tab buttons.
const DEPOT_TAB_GAP: i32 = 2;

/// Extra height below the grid for the depot footer (bank balance / unlock confirm + Sort button).
const DEPOT_FOOTER_H: i32 = 28;

/// Depot Sort button size (matches `InventoryPanel`'s Sort button).
const DEPOT_SORT_BTN_W: u32 = 48;
const DEPOT_SORT_BTN_H: u32 = 20;

/// Depot unlock-confirmation button sizes.
const DEPOT_CONFIRM_BTN_W: u32 = 38;
const DEPOT_CANCEL_BTN_W: u32 = 46;
const DEPOT_ACTION_BTN_GAP: i32 = 4;

/// Panel width: 8 cells + left/right padding.
pub const SHOP_PANEL_W: u32 = (GRID_COLS as i32 * CELL + PAD_X * 2) as u32;

/// Maximum panel height (all 8 rows visible) for shops/graves.
pub const SHOP_PANEL_H: u32 = panel_height(GRID_ROWS, false);

/// Panel height for a grid showing `rows` rows.
///
/// # Arguments
///
/// * `rows` - Number of visible grid rows.
/// * `is_depot` - `true` when showing a bank depot (includes tab bar + footer).
///
/// # Returns
///
/// * Header + optional tab bar + `rows` cells + footer + bottom padding, in pixels.
const fn panel_height(rows: usize, is_depot: bool) -> u32 {
    let tab_h = if is_depot { DEPOT_TAB_BAR_H } else { 0 };
    let footer_h = if is_depot {
        DEPOT_FOOTER_H
    } else {
        PRICE_AREA_H
    };
    (PAD_TOP + tab_h + rows as i32 * CELL + footer_h + 4) as u32
}

/// Active depot tab fill and border colors.
const DEPOT_TAB_ACTIVE_BG: Color = Color::RGBA(65, 58, 30, 230);
const DEPOT_TAB_ACTIVE_BORDER: Color = Color::RGBA(255, 200, 50, 230);
/// Normal unlocked depot tab fill and border colors.
const DEPOT_TAB_BG: Color = Color::RGBA(32, 32, 52, 210);
const DEPOT_TAB_BORDER: Color = Color::RGBA(110, 110, 135, 200);
/// Next purchasable depot tab fill and border colors.
const DEPOT_TAB_UNLOCK_BG: Color = Color::RGBA(30, 48, 36, 220);
const DEPOT_TAB_UNLOCK_BORDER: Color = Color::RGBA(120, 200, 130, 220);
/// Locked / unaffordable depot tab fill and border colors.
const DEPOT_TAB_LOCKED_BG: Color = Color::RGBA(20, 20, 30, 170);
const DEPOT_TAB_LOCKED_BORDER: Color = Color::RGBA(70, 70, 85, 160);

/// Border color matching the other HUD panels.
const BORDER_COLOR: Color = Color::RGBA(120, 120, 140, 200);

/// Color for slot grid outlines, aligned with inventory/equipment panels.
const CELL_GRID_COLOR: Color = Color::RGBA(80, 80, 100, 180);

/// Subtle fill for non-interactive tail cells (indices 62 and 63).
const DISABLED_CELL_FILL: Color = Color::RGBA(20, 20, 30, 120);

/// Golden highlight color for controller-selected item slot.
const CONTROLLER_SELECT_COLOR: Color = Color::RGBA(255, 200, 50, 220);

/// Bitmap font index (yellow, sprite 701).
const UI_FONT: usize = 1;

/// High-bit flag in `shop_nr` indicating the panel is showing a depot view.
const SHOP_NR_DEPOT_FLAG: u16 = 0x8000;

// ---------------------------------------------------------------------------
// Data snapshot
// ---------------------------------------------------------------------------

/// A lightweight snapshot of shop data, copied from `PlayerState` each frame.
///
/// Decouples the widget from the borrow of `PlayerState` so that rendering
/// and event handling can proceed without lifetime issues.
#[derive(Clone)]
pub struct ShopPanelData {
    /// Item sprite IDs for each of the 62 shop slots (0 = empty).
    pub items: [u16; SHOP_SLOTS],
    /// Sell prices for each slot (0 = not for sale).
    pub prices: [u32; SHOP_SLOTS],
    /// Stack size for each slot (`0`/`1` = single item).
    pub counts: [u16; SHOP_SLOTS],
    /// The price the server would charge for the player's currently carried
    /// item (buy price). 0 when no item is carried or the item cannot be sold.
    pub pl_price: u32,
    /// The NPC/shop number used in `CmdShop` packets.
    pub shop_nr: u16,
    /// The player's currently carried item sprite ID (0 = none).
    pub citem: i32,
    /// Whether the shop overlay should be visible.
    pub visible: bool,
    /// `true` when this overlay represents a corpse/grave rather than a merchant.
    /// Controls the title text displayed in the panel header.
    pub is_grave: bool,
    /// Currently active 0-based bank depot tab (`0..7`).
    pub depot_active_tab: u8,
    /// Total number of unlocked bank depot tabs (`1..=7`).
    pub depot_unlocked_tabs: u8,
    /// Character's latest known bank balance in silver (`100` = 1g).
    pub depot_bank_balance: i32,
    /// Character's carried inventory gold in silver (`100` = 1g).
    pub player_gold: i32,
}

// ---------------------------------------------------------------------------
// ShopPanel widget
// ---------------------------------------------------------------------------

/// Shop/depot/grave overlay widget.
///
/// Displays a compacted 8-column grid of item slots with hover highlighting and
/// sell/buy price labels, under a draggable title bar. A click outside a visible grave produces a
/// [`WidgetAction::CloseShop`] action; shops and depots ignore outside clicks.
pub struct ShopPanel {
    bounds: Bounds,
    bg_color: Color,
    data: Option<ShopPanelData>,
    mouse_x: i32,
    mouse_y: i32,
    actions: Vec<WidgetAction>,
    /// Controller-selected display cell index, or `None` when mouse is active.
    controller_selected: Option<usize>,
    /// Draggable header with the panel title and close button.
    title_bar: TitleBar,
    /// Display cell → original server slot index (occupied slots first, then empty).
    order: [usize; SHOP_SLOTS],
    /// Number of occupied slots (prefix length of `order`).
    filled: usize,
    /// Number of visible grid rows (1..=`GRID_ROWS`).
    rows: usize,
    /// `true` when the latest snapshot represents a bank depot.
    is_depot: bool,
    /// Next locked tab awaiting inline purchase confirmation, if any.
    pending_unlock_tab: Option<u8>,
    /// "Sort" button shown in the depot footer.
    sort_button: RectButton,
    /// "Buy" confirmation button shown when unlocking a depot tab.
    confirm_unlock_button: RectButton,
    /// "Cancel" button shown when unlocking a depot tab.
    cancel_unlock_button: RectButton,
}

impl ShopPanel {
    /// Create a new shop panel at the given position.
    ///
    /// # Arguments
    ///
    /// * `bounds` - The panel's bounding rectangle (should be centered on screen).
    /// * `bg_color` - Semi-transparent background fill color.
    ///
    /// # Returns
    ///
    /// A new `ShopPanel` in the hidden state.
    pub fn new(bounds: Bounds, bg_color: Color) -> Self {
        let mut panel = Self {
            bounds,
            bg_color,
            data: None,
            mouse_x: 0,
            mouse_y: 0,
            actions: Vec::new(),
            controller_selected: None,
            title_bar: TitleBar::new("Shop", bounds.x, bounds.y, bounds.width),
            order: std::array::from_fn(|i| i),
            filled: 0,
            rows: GRID_ROWS,
            is_depot: false,
            pending_unlock_tab: None,
            sort_button: RectButton::new(
                Bounds::new(0, 0, DEPOT_SORT_BTN_W, DEPOT_SORT_BTN_H),
                btn_bg(),
            )
            .with_label("Sort", 0)
            .with_border(btn_border()),
            confirm_unlock_button: RectButton::new(
                Bounds::new(0, 0, DEPOT_CONFIRM_BTN_W, DEPOT_SORT_BTN_H),
                btn_bg(),
            )
            .with_label("Buy", 0)
            .with_border(btn_border()),
            cancel_unlock_button: RectButton::new(
                Bounds::new(0, 0, DEPOT_CANCEL_BTN_W, DEPOT_SORT_BTN_H),
                btn_bg(),
            )
            .with_label("Cancel", 0)
            .with_border(btn_border()),
        };
        panel.sync_depot_button_positions();
        panel
    }

    /// Top Y coordinate of the item grid in logical viewport pixels.
    fn grid_top_y(&self) -> i32 {
        self.bounds.y + PAD_TOP + if self.is_depot { DEPOT_TAB_BAR_H } else { 0 }
    }

    /// Bounding box for depot tab button `tab` (`0..DEPOT_TAB_COUNT`).
    fn depot_tab_bounds(&self, tab: usize) -> Bounds {
        let grid_w = GRID_COLS as i32 * CELL;
        let total_tabs_w = DEPOT_TAB_COUNT as i32 * DEPOT_TAB_BTN_W as i32
            + (DEPOT_TAB_COUNT as i32 - 1) * DEPOT_TAB_GAP;
        let start_x = self.bounds.x + PAD_X + (grid_w - total_tabs_w) / 2;
        let x = start_x + tab as i32 * (DEPOT_TAB_BTN_W as i32 + DEPOT_TAB_GAP);
        Bounds::new(x, self.bounds.y + PAD_TOP, DEPOT_TAB_BTN_W, DEPOT_TAB_BTN_H)
    }

    /// Repositions the depot footer buttons to match the current panel bounds.
    fn sync_depot_button_positions(&mut self) {
        let grid_right = self.bounds.x + PAD_X + GRID_COLS as i32 * CELL;
        let footer_y = self.grid_top_y() + self.rows as i32 * CELL + 4;
        self.sort_button
            .set_position(grid_right - DEPOT_SORT_BTN_W as i32, footer_y);
        let cancel_x = grid_right - DEPOT_CANCEL_BTN_W as i32;
        let confirm_x = cancel_x - DEPOT_ACTION_BTN_GAP - DEPOT_CONFIRM_BTN_W as i32;
        self.confirm_unlock_button.set_position(confirm_x, footer_y);
        self.cancel_unlock_button.set_position(cancel_x, footer_y);
    }

    /// Returns whether the character has enough combined bank + inventory gold
    /// to unlock `tab`.
    fn can_afford_depot_tab(data: &ShopPanelData, tab: u8) -> bool {
        let Some(cost) = tab_unlock_cost_silver(tab) else {
            return false;
        };
        let total = i64::from(data.depot_bank_balance.max(0)) + i64::from(data.player_gold.max(0));
        total >= i64::from(cost)
    }

    /// Recompute the compacted cell layout and panel height from slot contents.
    ///
    /// Depots always show the full grid; shops and graves shrink to fit.
    ///
    /// # Arguments
    ///
    /// * `items` - Item sprite per original server slot (0 = empty).
    /// * `is_depot` - `true` when the panel is showing a depot.
    fn set_layout(&mut self, items: &[u16; SHOP_SLOTS], is_depot: bool) {
        self.is_depot = is_depot;
        let filled = items.iter().filter(|&&it| it != 0).count();
        let (mut f, mut e) = (0, filled);
        for (i, &it) in items.iter().enumerate() {
            if it != 0 {
                self.order[f] = i;
                f += 1;
            } else {
                self.order[e] = i;
                e += 1;
            }
        }
        self.filled = filled;
        // Always keep one row so a carried item can be dropped into an empty shop/depot.
        self.rows = if is_depot {
            GRID_ROWS
        } else {
            filled.div_ceil(GRID_COLS).max(1)
        };
        self.bounds.height = panel_height(self.rows, is_depot);
        let cells = self.cell_count();
        if let Some(sel) = self.controller_selected.as_mut() {
            *sel = (*sel).min(cells - 1);
        }
        self.sync_depot_button_positions();
    }

    /// Number of interactive display cells in the current layout.
    ///
    /// # Returns
    ///
    /// * `rows * GRID_COLS`, capped at `SHOP_SLOTS`.
    fn cell_count(&self) -> usize {
        (self.rows * GRID_COLS).min(SHOP_SLOTS)
    }

    /// Push a new data snapshot into the widget.
    ///
    /// Called each frame from `render_world` so the panel always has
    /// up-to-date shop contents and visibility.
    ///
    /// # Arguments
    ///
    /// * `data` - The latest shop state from `PlayerState`.
    pub fn update_data(&mut self, data: ShopPanelData) {
        let is_depot = (data.shop_nr & SHOP_NR_DEPOT_FLAG) != 0;
        if !is_depot || !data.visible {
            self.pending_unlock_tab = None;
        } else if let Some(pending) = self.pending_unlock_tab
            && pending != data.depot_unlocked_tabs
        {
            self.pending_unlock_tab = None;
        }
        self.set_layout(&data.items, is_depot);
        // The height follows the item count, so keep the moved panel on screen.
        let (x, y) = clamp_to_viewport(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        self.set_position(x, y);
        self.title_bar.set_title(if is_depot {
            "Depot"
        } else if data.is_grave {
            "Grave"
        } else {
            "Shop"
        });
        if let Some(pending) = self.pending_unlock_tab {
            self.confirm_unlock_button
                .set_enabled(Self::can_afford_depot_tab(&data, pending));
        }
        self.data = Some(data);
    }

    /// Returns whether the panel is currently visible.
    ///
    /// # Returns
    ///
    /// * `true` when `is_visible` succeeds or the condition is met, otherwise `false`.
    pub fn is_visible(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.visible)
    }

    /// Toggle the panel's visibility.
    ///
    /// If no data snapshot has been set yet, a default (empty) snapshot is
    /// created with `visible = true`.
    pub fn toggle(&mut self) {
        self.pending_unlock_tab = None;
        match &mut self.data {
            Some(d) => d.visible = !d.visible,
            None => {
                self.set_layout(&[0; SHOP_SLOTS], false);
                self.data = Some(ShopPanelData {
                    items: [0; SHOP_SLOTS],
                    prices: [0; SHOP_SLOTS],
                    counts: [0; SHOP_SLOTS],
                    pl_price: 0,
                    shop_nr: 0,
                    citem: 0,
                    visible: true,
                    is_grave: false,
                    depot_active_tab: 0,
                    depot_unlocked_tabs: 1,
                    depot_bank_balance: 0,
                    player_gold: 0,
                });
            }
        }
    }

    /// Returns a hover tooltip for depot tab/sort buttons when the cursor is
    /// over one of them, or `None` otherwise.
    ///
    /// # Returns
    ///
    /// * Contextual tooltip string for depot tabs or the sort button.
    pub fn hovered_depot_tooltip(&self) -> Option<String> {
        if !self.is_visible() || !self.is_depot {
            return None;
        }
        let data = self.data.as_ref()?;
        let unlocked = data.depot_unlocked_tabs.clamp(1, DEPOT_TAB_COUNT as u8);

        for tab in 0..DEPOT_TAB_COUNT {
            if self
                .depot_tab_bounds(tab)
                .contains_point(self.mouse_x, self.mouse_y)
            {
                let tab_u8 = tab as u8;
                return if tab_u8 < unlocked {
                    Some(format!("Depot Tab {}", tab + 1))
                } else if tab_u8 == unlocked {
                    tab_unlock_cost_silver(tab_u8).map(|cost| {
                        format!("Unlock Tab {} ({})", tab + 1, format_gold_with_commas(cost))
                    })
                } else {
                    Some(format!("Unlock Tab {} first", unlocked + 1))
                };
            }
        }

        if self.pending_unlock_tab.is_none()
            && self
                .sort_button
                .bounds()
                .contains_point(self.mouse_x, self.mouse_y)
        {
            return Some("Sort Depot Tab".to_owned());
        }

        None
    }

    // ── Hit-testing helpers ─────────────────────────────────────────────

    /// Returns the context-sensitive helper text label for the item slot
    /// currently under the cursor.
    ///
    /// For depot overlays, returns `"PLACE"` while carrying an item, or
    /// `"REMOVE"` when hovering a filled depot slot while empty-handed.
    /// For grave overlays, returns `"TAKE"` on filled slots. For merchant
    /// overlays, returns `"BUY"` on filled slots.
    ///
    /// # Arguments
    ///
    /// * `shop_nr` - Shop/depot identifier used by the panel actions.
    /// * `is_grave` - `true` when this overlay represents a corpse/grave.
    /// * `citem` - Carried item id (`> 0` means the player is carrying an item).
    ///
    /// # Returns
    ///
    /// * `Some("PLACE")`, `Some("REMOVE")`, `Some("TAKE")`, or `Some("BUY")`
    ///   when the corresponding action is available under the cursor.
    /// * `None` when no context action applies.
    pub fn hovered_item_label(
        &self,
        shop_nr: u16,
        is_grave: bool,
        citem: i32,
    ) -> Option<&'static str> {
        if !self.is_visible() {
            return None;
        }
        let data = self.data.as_ref()?;
        let idx = self.hovered_slot()?;

        let is_depot = (shop_nr & SHOP_NR_DEPOT_FLAG) != 0;
        if is_depot {
            if citem > 0 {
                return Some("PLACE");
            }
            if data.items[idx] != 0 {
                return Some("REMOVE");
            }
            return None;
        }

        if data.items[idx] == 0 {
            return None;
        }

        Some(if is_grave { "TAKE" } else { "BUY" })
    }

    /// Returns the original server slot index (0–61) under the mouse cursor.
    ///
    /// # Returns
    ///
    /// * `Some(slot)` for an interactive cell, `None` otherwise.
    fn hovered_slot(&self) -> Option<usize> {
        self.hovered_cell().map(|c| self.order[c])
    }

    /// Returns the display cell index under the current mouse position,
    /// or `None` if the mouse is outside the visible interactive cells.
    fn hovered_cell(&self) -> Option<usize> {
        let grid_x = self.bounds.x + PAD_X;
        let grid_y = self.grid_top_y();

        let mx = self.mouse_x - grid_x;
        let my = self.mouse_y - grid_y;

        if mx < 0 || my < 0 {
            return None;
        }

        let col = mx / CELL;
        let row = my / CELL;

        if col >= GRID_COLS as i32 || row >= self.rows as i32 {
            return None;
        }

        let idx = row as usize * GRID_COLS + col as usize;
        (idx < self.cell_count()).then_some(idx)
    }

    // ── Controller navigation ───────────────────────────────────────────

    /// Ensures a controller selection exists; defaults to slot 0.
    pub fn ensure_controller_selection(&mut self) {
        if self.controller_selected.is_none() {
            self.controller_selected = Some(0);
        }
    }

    /// Clears the controller selection (e.g. when mouse takes over).
    pub fn clear_controller_selection(&mut self) {
        self.controller_selected = None;
    }

    /// Returns the currently controller-selected slot, if any.
    ///
    /// # Returns
    ///
    /// * `Some` value when `controller_selected` produces one, otherwise `None`.
    pub fn controller_selected(&self) -> Option<usize> {
        self.controller_selected
    }

    /// Move controller selection right within the grid.
    pub fn controller_nav_right(&mut self) {
        let idx = self.controller_selected.unwrap_or(0);
        let next = if idx + 1 >= self.cell_count() {
            0
        } else {
            idx + 1
        };
        self.controller_selected = Some(next);
    }

    /// Move controller selection left within the grid.
    pub fn controller_nav_left(&mut self) {
        let idx = self.controller_selected.unwrap_or(0);
        let next = if idx == 0 {
            self.cell_count() - 1
        } else {
            idx - 1
        };
        self.controller_selected = Some(next);
    }

    /// Move controller selection down one row.
    pub fn controller_nav_down(&mut self) {
        let idx = self.controller_selected.unwrap_or(0);
        let next = idx + GRID_COLS;
        self.controller_selected = Some(if next >= self.cell_count() {
            idx % GRID_COLS
        } else {
            next
        });
    }

    /// Move controller selection up one row.
    pub fn controller_nav_up(&mut self) {
        let idx = self.controller_selected.unwrap_or(0);
        self.controller_selected = Some(if idx < GRID_COLS {
            // Wrap to last row, same column (or last valid cell if that row is short).
            ((self.rows - 1) * GRID_COLS + idx % GRID_COLS).min(self.cell_count() - 1)
        } else {
            idx - GRID_COLS
        });
    }

    /// Activate the controller-selected slot (left-click equivalent).
    pub fn controller_activate(&mut self) {
        if let (Some(cell), Some(data)) = (self.controller_selected, self.data.as_ref()) {
            self.actions.push(WidgetAction::ShopAction {
                shop_nr: data.shop_nr as i16,
                action: self.order[cell] as i32,
            });
        }
    }
}

impl Widget for ShopPanel {
    /// Returns the panel's bounding rectangle.
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// Moves the panel's top-left corner.
    ///
    /// # Arguments
    ///
    /// * `x` - New X position.
    /// * `y` - New Y position.
    fn set_position(&mut self, x: i32, y: i32) {
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);
        self.sync_depot_button_positions();
    }

    /// Process an input event.
    ///
    /// When the shop is visible:
    /// - The title bar drags the panel and its close button closes the shop.
    /// - Clicks inside the grid produce [`WidgetAction::ShopAction`].
    /// - Clicks outside a grave produce [`WidgetAction::CloseShop`].
    /// - Clicks outside a shop or depot return [`EventResponse::Ignored`] so
    ///   other HUD panels can handle them.
    ///
    /// When the shop is hidden all events pass through as `Ignored`.
    ///
    /// # Arguments
    ///
    /// * `event` - The UI event to process.
    ///
    /// # Returns
    ///
    /// `EventResponse::Consumed` if the event was handled, `Ignored` otherwise.
    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.is_visible() {
            // A drag interrupted by the panel closing still has to see the release.
            if self.title_bar.is_dragging() {
                self.title_bar.handle_event(event);
            }
            return EventResponse::Ignored;
        }

        if let UiEvent::MouseMove { x, y } = event {
            self.mouse_x = *x;
            self.mouse_y = *y;
            if self.is_depot {
                self.sort_button.handle_event(event);
                self.confirm_unlock_button.handle_event(event);
                self.cancel_unlock_button.handle_event(event);
            }
        }

        let (tb_resp, drag_pos) = self.title_bar.handle_event(event);
        if let Some((new_x, new_y)) = drag_pos {
            let (x, y) = clamp_to_viewport(new_x, new_y, self.bounds.width, self.bounds.height);
            self.set_position(x, y);
        }
        if self.title_bar.was_close_requested() {
            self.pending_unlock_tab = None;
            self.actions.push(WidgetAction::CloseShop);
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        match event {
            UiEvent::MouseMove { .. } => {
                // Don't consume moves — let other widgets track the cursor too.
                EventResponse::Ignored
            }
            UiEvent::MouseDown { x, y, .. } => {
                if self.bounds.contains_point(*x, *y) {
                    EventResponse::Consumed
                } else {
                    EventResponse::Ignored
                }
            }
            UiEvent::MouseClick { x, y, button, .. } => {
                self.mouse_x = *x;
                self.mouse_y = *y;

                // Graves dismiss on outside clicks. Shops and depots stay open
                // so the same click can reach inventory or another HUD panel.
                if !self.bounds.contains_point(*x, *y) {
                    if self.data.as_ref().is_some_and(|data| data.is_grave) {
                        self.actions.push(WidgetAction::CloseShop);
                        return EventResponse::Consumed;
                    }
                    return EventResponse::Ignored;
                }

                // Hit-test depot controls before the item grid.
                let data = match self.data.as_ref() {
                    Some(d) => d,
                    None => return EventResponse::Consumed,
                };

                if self.is_depot && *button == MouseButton::Left {
                    let unlocked = data.depot_unlocked_tabs.clamp(1, DEPOT_TAB_COUNT as u8);
                    let active_tab = data.depot_active_tab.min(unlocked - 1);

                    // Inline unlock confirmation buttons.
                    if let Some(pending_tab) = self.pending_unlock_tab {
                        if self.confirm_unlock_button.handle_event(event) == EventResponse::Consumed
                        {
                            self.pending_unlock_tab = None;
                            self.actions.push(WidgetAction::DepotUnlockTab(pending_tab));
                            return EventResponse::Consumed;
                        }
                        if self.cancel_unlock_button.handle_event(event) == EventResponse::Consumed
                        {
                            self.pending_unlock_tab = None;
                            return EventResponse::Consumed;
                        }
                    } else if self.sort_button.handle_event(event) == EventResponse::Consumed {
                        self.actions.push(WidgetAction::DepotSortTab(active_tab));
                        return EventResponse::Consumed;
                    }

                    // Tab bar buttons.
                    for tab in 0..DEPOT_TAB_COUNT {
                        if self.depot_tab_bounds(tab).contains_point(*x, *y) {
                            let tab_u8 = tab as u8;
                            if tab_u8 < unlocked {
                                self.pending_unlock_tab = None;
                                if tab_u8 != active_tab {
                                    self.actions.push(WidgetAction::DepotSelectTab(tab_u8));
                                }
                            } else if tab_u8 == unlocked {
                                if self.pending_unlock_tab == Some(tab_u8) {
                                    self.pending_unlock_tab = None;
                                } else {
                                    self.pending_unlock_tab = Some(tab_u8);
                                    self.confirm_unlock_button
                                        .set_enabled(Self::can_afford_depot_tab(data, tab_u8));
                                }
                            }
                            return EventResponse::Consumed;
                        }
                    }
                }

                if let Some(idx) = self.hovered_slot() {
                    let shop_nr = data.shop_nr as i16;
                    match button {
                        MouseButton::Left => {
                            self.actions.push(WidgetAction::ShopAction {
                                shop_nr,
                                action: idx as i32,
                            });
                        }
                        MouseButton::Right => {
                            self.actions.push(WidgetAction::ShopAction {
                                shop_nr,
                                action: (idx + SHOP_SLOTS) as i32,
                            });
                        }
                        _ => {}
                    }
                }

                EventResponse::Consumed
            }
            UiEvent::MouseWheel { x, y, .. } => {
                // Consume wheel events over the panel to prevent world scroll.
                if self.bounds.contains_point(*x, *y) {
                    EventResponse::Consumed
                } else {
                    EventResponse::Ignored
                }
            }
            // Controller navigation events.
            UiEvent::NavConfirm => {
                self.controller_activate();
                EventResponse::Consumed
            }
            UiEvent::NavBack => {
                self.actions.push(WidgetAction::CloseShop);
                EventResponse::Consumed
            }
            UiEvent::NavNext => {
                self.controller_nav_right();
                EventResponse::Consumed
            }
            UiEvent::NavPrev => {
                self.controller_nav_left();
                EventResponse::Consumed
            }
            _ => EventResponse::Ignored,
        }
    }

    /// Draw the shop overlay.
    ///
    /// Renders a semi-transparent background with a border, the compacted grid of
    /// item sprites with additive hover highlights, and sell/buy price
    /// labels at the bottom.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Mutable render context (canvas + graphics cache).
    ///
    /// # Returns
    ///
    /// `Ok(())` on success, or an SDL2 error string.
    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        let data = match self.data.as_ref() {
            Some(d) if d.visible => d,
            _ => return Ok(()),
        };

        let rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );

        // Background fill.
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(self.bg_color);
        ctx.canvas.fill_rect(rect)?;

        // Border.
        ctx.canvas.set_draw_color(BORDER_COLOR);
        ctx.canvas.draw_rect(rect)?;

        self.title_bar.render(ctx)?;

        let is_depot = (data.shop_nr & SHOP_NR_DEPOT_FLAG) != 0;

        // Depot tab bar above the item grid.
        if is_depot {
            let unlocked = data.depot_unlocked_tabs.clamp(1, DEPOT_TAB_COUNT as u8);
            let active_tab = data.depot_active_tab.min(unlocked - 1);
            ctx.canvas.set_blend_mode(BlendMode::BLEND);

            for tab in 0..DEPOT_TAB_COUNT {
                let tb = self.depot_tab_bounds(tab);
                let rect = sdl2::rect::Rect::new(tb.x, tb.y, tb.width, tb.height);
                let tab_u8 = tab as u8;
                let hovered = tb.contains_point(self.mouse_x, self.mouse_y);

                let (fill, border, label, style) = if tab_u8 < unlocked {
                    let is_active = tab_u8 == active_tab;
                    let (fill, border) = if is_active {
                        (DEPOT_TAB_ACTIVE_BG, DEPOT_TAB_ACTIVE_BORDER)
                    } else {
                        (DEPOT_TAB_BG, DEPOT_TAB_BORDER)
                    };
                    (
                        fill,
                        border,
                        (tab + 1).to_string(),
                        font_cache::TextStyle::centered(),
                    )
                } else if tab_u8 == unlocked {
                    let affordable = Self::can_afford_depot_tab(data, tab_u8);
                    let cost_label = tab_unlock_cost_silver(tab_u8)
                        .map(format_tab_cost_short)
                        .unwrap_or_else(|| "+".to_owned());
                    let (fill, border, style) = if affordable {
                        (
                            DEPOT_TAB_UNLOCK_BG,
                            DEPOT_TAB_UNLOCK_BORDER,
                            font_cache::TextStyle::centered(),
                        )
                    } else {
                        (
                            DEPOT_TAB_LOCKED_BG,
                            DEPOT_TAB_LOCKED_BORDER,
                            font_cache::TextStyle {
                                tint: Some(Color::RGB(150, 140, 140)),
                                ..font_cache::TextStyle::centered()
                            },
                        )
                    };
                    (fill, border, cost_label, style)
                } else {
                    (
                        DEPOT_TAB_LOCKED_BG,
                        DEPOT_TAB_LOCKED_BORDER,
                        (tab + 1).to_string(),
                        font_cache::TextStyle {
                            tint: Some(Color::RGB(100, 100, 115)),
                            ..font_cache::TextStyle::centered()
                        },
                    )
                };

                ctx.canvas.set_draw_color(fill);
                ctx.canvas.fill_rect(rect)?;
                ctx.canvas.set_draw_color(border);
                ctx.canvas.draw_rect(rect)?;

                if hovered && tab_u8 <= unlocked {
                    ctx.canvas.set_blend_mode(BlendMode::ADD);
                    ctx.canvas.set_draw_color(Color::RGBA(255, 255, 255, 48));
                    ctx.canvas.fill_rect(rect)?;
                    ctx.canvas.set_blend_mode(BlendMode::BLEND);
                }

                let cx = tb.x + tb.width as i32 / 2;
                let cy = tb.y + (tb.height as i32 - font_cache::BITMAP_GLYPH_H as i32) / 2;
                font_cache::draw_text(ctx.canvas, ctx.gfx, UI_FONT, &label, cx, cy, style)?;
            }
        }

        let grid_x = self.bounds.x + PAD_X;
        let grid_y = self.grid_top_y();
        let hovered_cell = self.hovered_cell();
        let hovered = self.hovered_slot();

        // Cells past slot 61 (only possible with all 8 rows shown) are disabled.
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        for i in 0..(self.rows * GRID_COLS) {
            let col = (i % GRID_COLS) as i32;
            let row = (i / GRID_COLS) as i32;
            let cell_rect = sdl2::rect::Rect::new(
                grid_x + col * CELL,
                grid_y + row * CELL,
                CELL as u32,
                CELL as u32,
            );

            if i >= SHOP_SLOTS {
                ctx.canvas.set_draw_color(DISABLED_CELL_FILL);
                ctx.canvas.fill_rect(cell_rect)?;
            }

            ctx.canvas.set_draw_color(CELL_GRID_COLOR);
            ctx.canvas.draw_rect(cell_rect)?;
        }

        // Draw occupied slots packed into the leading cells.
        for i in 0..self.filled {
            let slot = self.order[i];
            let item = data.items[slot];

            let col = (i % GRID_COLS) as i32;
            let row = (i / GRID_COLS) as i32;
            let x = grid_x + col * CELL + 2;
            let y = grid_y + row * CELL + 1;
            let is_hovered = hovered_cell == Some(i);

            // Draw item sprite.
            let texture = ctx.gfx.get_texture(item as usize);
            let q = texture.query();
            ctx.canvas.copy(
                texture,
                None,
                Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
            )?;

            // Additive hover highlight.
            if is_hovered {
                texture.set_blend_mode(BlendMode::ADD);
                texture.set_alpha_mod(96);
                let result = ctx.canvas.copy(
                    texture,
                    None,
                    Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
                );
                texture.set_alpha_mod(255);
                texture.set_blend_mode(BlendMode::BLEND);
                result?;
            }

            font_cache::draw_stack_count(
                ctx.canvas,
                ctx.gfx,
                data.counts[slot],
                x - 2,
                y - 1,
                CELL,
            )?;
        }

        // Controller selection highlight (gold box).
        if let Some(sel) = self.controller_selected {
            let col = (sel % GRID_COLS) as i32;
            let row = (sel / GRID_COLS) as i32;
            let sx = grid_x + col * CELL;
            let sy = grid_y + row * CELL;
            let sel_rect = sdl2::rect::Rect::new(sx, sy, CELL as u32, CELL as u32);
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
            ctx.canvas.set_draw_color(CONTROLLER_SELECT_COLOR);
            ctx.canvas.draw_rect(sel_rect)?;
            // Inner rect for 2px-thick border effect.
            if CELL > 2 {
                let inner = sdl2::rect::Rect::new(sx + 1, sy + 1, CELL as u32 - 2, CELL as u32 - 2);
                ctx.canvas.draw_rect(inner)?;
            }
        }

        // Footer area below the grid.
        let price_y = grid_y + self.rows as i32 * CELL + 2;
        if is_depot {
            if let Some(pending_tab) = self.pending_unlock_tab {
                let cost = tab_unlock_cost_silver(pending_tab).unwrap_or(0);
                let affordable = Self::can_afford_depot_tab(data, pending_tab);
                let prompt = if affordable {
                    format!(
                        "Unlock Tab {} ({})?",
                        pending_tab + 1,
                        format_gold_with_commas(cost)
                    )
                } else {
                    format!(
                        "Need {} (T{})",
                        format_gold_with_commas(cost),
                        pending_tab + 1
                    )
                };
                let style = if affordable {
                    font_cache::TextStyle::PLAIN
                } else {
                    font_cache::TextStyle::tinted(Color::RGB(255, 120, 120))
                };
                font_cache::draw_text(
                    ctx.canvas,
                    ctx.gfx,
                    UI_FONT,
                    &prompt,
                    grid_x,
                    price_y + 7,
                    style,
                )?;
                self.confirm_unlock_button.render(ctx)?;
                self.cancel_unlock_button.render(ctx)?;
            } else {
                let bank = data.depot_bank_balance.max(0);
                let bank_text = format!("Bank: {}G {}S", bank / 100, bank % 100);
                font_cache::draw_text(
                    ctx.canvas,
                    ctx.gfx,
                    UI_FONT,
                    &bank_text,
                    grid_x,
                    price_y + 7,
                    font_cache::TextStyle::PLAIN,
                )?;
                self.sort_button.render(ctx)?;
            }
        } else {
            // Slot price label (shown when hovering a slot that has a price).
            if let Some(idx) = hovered {
                let price = data.prices[idx];
                if price != 0 {
                    let sell_text = format!("Sell: {}G {}S", price / 100, price % 100);
                    font_cache::draw_text(
                        ctx.canvas,
                        ctx.gfx,
                        UI_FONT,
                        &sell_text,
                        grid_x,
                        price_y,
                        font_cache::TextStyle::PLAIN,
                    )?;
                }
            }

            // Carried-item price label (shown when carrying an item the shop will accept).
            if data.citem > 0 && data.pl_price > 0 {
                let buy_text = format!("Buy:  {}G {}S", data.pl_price / 100, data.pl_price % 100);
                font_cache::draw_text(
                    ctx.canvas,
                    ctx.gfx,
                    UI_FONT,
                    &buy_text,
                    grid_x,
                    price_y + 10,
                    font_cache::TextStyle::PLAIN,
                )?;
            }
        }

        Ok(())
    }

    /// Drain any pending shop actions.
    ///
    /// # Returns
    ///
    /// A `Vec` of [`WidgetAction`]s produced since the last drain.
    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_panel() -> ShopPanel {
        ShopPanel::new(
            Bounds::new(100, 100, SHOP_PANEL_W, SHOP_PANEL_H),
            Color::RGBA(10, 10, 30, 180),
        )
    }

    fn make_visible_data() -> ShopPanelData {
        let mut data = ShopPanelData {
            items: [0; SHOP_SLOTS],
            prices: [0; SHOP_SLOTS],
            counts: [0; SHOP_SLOTS],
            pl_price: 0,
            shop_nr: 42,
            citem: 0,
            visible: true,
            is_grave: false,
            depot_active_tab: 0,
            depot_unlocked_tabs: 1,
            depot_bank_balance: 0,
            player_gold: 0,
        };
        data.items[0] = 100; // put an item in slot 0
        data.prices[0] = 500;
        data
    }

    #[test]
    fn click_close_button_closes_shop() {
        let mut panel = make_panel();
        panel.update_data(make_visible_data());

        // The close button is in the top-right corner of the title bar.
        let cx = 100 + SHOP_PANEL_W as i32 - 9;
        let cy = 100 + 9;
        let click = UiEvent::MouseClick {
            x: cx,
            y: cy,
            button: MouseButton::Left,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Consumed);
        let actions = panel.take_actions();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], WidgetAction::CloseShop));
    }

    #[test]
    fn title_bar_drag_moves_depot_and_grid_hit_testing() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.shop_nr = SHOP_NR_DEPOT_FLAG | 1;
        panel.update_data(data);
        let modifiers = crate::ui::KeyModifiers::default();

        panel.handle_event(&UiEvent::MouseDown {
            x: 150,
            y: 105,
            button: MouseButton::Left,
            modifiers,
        });
        assert_eq!(
            panel.handle_event(&UiEvent::MouseMove { x: 250, y: 155 }),
            EventResponse::Consumed
        );
        panel.handle_event(&UiEvent::MouseClick {
            x: 250,
            y: 155,
            button: MouseButton::Left,
            modifiers,
        });
        assert_eq!((panel.bounds.x, panel.bounds.y), (200, 150));
        assert!(panel.take_actions().is_empty());

        panel.handle_event(&UiEvent::MouseMove {
            x: 200 + PAD_X + 5,
            y: 150 + PAD_TOP + DEPOT_TAB_BAR_H + 5,
        });
        panel.handle_event(&UiEvent::MouseClick {
            x: 200 + PAD_X + 5,
            y: 150 + PAD_TOP + DEPOT_TAB_BAR_H + 5,
            button: MouseButton::Left,
            modifiers,
        });
        assert!(matches!(
            panel.take_actions().as_slice(),
            [WidgetAction::ShopAction { action: 0, .. }]
        ));
    }

    #[test]
    fn hidden_panel_ignores_events() {
        let mut panel = make_panel();
        let click = UiEvent::MouseClick {
            x: 150,
            y: 150,
            button: MouseButton::Left,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Ignored);
        assert!(panel.take_actions().is_empty());
    }

    #[test]
    fn click_outside_shop_is_ignored() {
        let mut panel = make_panel();
        panel.update_data(make_visible_data());

        // Click well outside the panel bounds.
        let click = UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Ignored);
        assert!(panel.take_actions().is_empty());
    }

    #[test]
    fn click_outside_grave_closes_shop() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.is_grave = true;
        panel.update_data(data);

        let click = UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Consumed);
        let actions = panel.take_actions();
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], WidgetAction::CloseShop));
    }

    #[test]
    fn left_click_grid_produces_shop_action() {
        let mut panel = make_panel();
        panel.update_data(make_visible_data());

        // Click on slot 0 (top-left of grid).
        let grid_x = 100 + PAD_X + 5;
        let grid_y = 100 + PAD_TOP + 5;
        let click = UiEvent::MouseClick {
            x: grid_x,
            y: grid_y,
            button: MouseButton::Left,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Consumed);
        let actions = panel.take_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            WidgetAction::ShopAction { shop_nr, action } => {
                assert_eq!(*shop_nr, 42);
                assert_eq!(*action, 0);
            }
            other => panic!("Expected ShopAction, got {:?}", other),
        }
    }

    #[test]
    fn right_click_grid_produces_offset_action() {
        let mut panel = make_panel();
        panel.update_data(make_visible_data());

        // Click on slot 0 with right button.
        let grid_x = 100 + PAD_X + 5;
        let grid_y = 100 + PAD_TOP + 5;
        let click = UiEvent::MouseClick {
            x: grid_x,
            y: grid_y,
            button: MouseButton::Right,
            modifiers: crate::ui::KeyModifiers {
                ctrl: false,
                shift: false,
                alt: false,
            },
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Consumed);
        let actions = panel.take_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            WidgetAction::ShopAction { shop_nr, action } => {
                assert_eq!(*shop_nr, 42);
                assert_eq!(*action, SHOP_SLOTS as i32); // 0 + 62
            }
            other => panic!("Expected ShopAction, got {:?}", other),
        }
    }

    #[test]
    fn hovered_slot_clamps_to_max() {
        let mut panel = make_panel();
        // Place mouse on the disabled tail cells in the last row.
        // Row 7, col 6 = index 62 and row 7, col 7 = index 63. Both are
        // non-interactive because valid indices stop at 61.
        panel.mouse_x = 100 + PAD_X + 6 * CELL + 5;
        panel.mouse_y = 100 + PAD_TOP + 7 * CELL + 5;
        assert_eq!(panel.hovered_slot(), None);

        panel.mouse_x = 100 + PAD_X + 7 * CELL + 5;
        panel.mouse_y = 100 + PAD_TOP + 7 * CELL + 5;
        assert_eq!(panel.hovered_slot(), None);

        // Slot 61 (row 7, col 5) should be valid.
        panel.mouse_x = 100 + PAD_X + 5 * CELL + 5;
        panel.mouse_y = 100 + PAD_TOP + 7 * CELL + 5;
        assert_eq!(panel.hovered_slot(), Some(61));
    }

    #[test]
    fn compacted_cells_send_original_slot_indices() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.items = [0; SHOP_SLOTS];
        data.is_grave = true;
        for slot in [5, 45, 61] {
            data.items[slot] = 1;
        }
        panel.update_data(data);

        assert_eq!(panel.rows, 1);
        assert_eq!(panel.bounds.height, panel_height(1, false));

        let click = |panel: &mut ShopPanel, col: i32, row: i32, button| {
            panel.handle_event(&UiEvent::MouseClick {
                x: 100 + PAD_X + col * CELL + 5,
                y: 100 + PAD_TOP + row * CELL + 5,
                button,
                modifiers: crate::ui::KeyModifiers {
                    ctrl: false,
                    shift: false,
                    alt: false,
                },
            });
            panel.take_actions()
        };
        let action_of = |actions: Vec<WidgetAction>| match actions.as_slice() {
            [WidgetAction::ShopAction { action, .. }] => *action,
            other => panic!("Expected one ShopAction, got {:?}", other),
        };

        assert_eq!(action_of(click(&mut panel, 0, 0, MouseButton::Left)), 5);
        assert_eq!(action_of(click(&mut panel, 1, 0, MouseButton::Left)), 45);
        assert_eq!(action_of(click(&mut panel, 2, 0, MouseButton::Left)), 61);
        assert_eq!(
            action_of(click(&mut panel, 1, 0, MouseButton::Right)),
            45 + SHOP_SLOTS as i32
        );
        // Padding cell maps to the first empty slot, exactly like clicking it in the old grid.
        assert_eq!(action_of(click(&mut panel, 3, 0, MouseButton::Left)), 0);
        // Second row is no longer part of the grid.
        assert!(click(&mut panel, 0, 1, MouseButton::Left).is_empty());

        panel.controller_selected = Some(2);
        panel.controller_activate();
        assert_eq!(action_of(panel.take_actions()), 61);
    }

    #[test]
    fn full_shop_shows_all_rows() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.items = [1; SHOP_SLOTS];
        panel.update_data(data);
        assert_eq!(panel.rows, GRID_ROWS);
        assert_eq!(panel.bounds.height, SHOP_PANEL_H);
        assert_eq!(panel.order, std::array::from_fn(|i| i));
    }

    #[test]
    fn sparse_depot_shows_all_rows() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.items = [0; SHOP_SLOTS];
        data.items[3] = 1;
        data.shop_nr = SHOP_NR_DEPOT_FLAG | 1;
        panel.update_data(data);
        assert_eq!(panel.rows, GRID_ROWS);
        assert_eq!(panel.bounds.height, panel_height(GRID_ROWS, true));
    }

    #[test]
    fn depot_tabs_switch_unlock_and_sort_emit_actions() {
        let mut panel = make_panel();
        let mut data = make_visible_data();
        data.shop_nr = SHOP_NR_DEPOT_FLAG | 1;
        data.depot_active_tab = 0;
        data.depot_unlocked_tabs = 2;
        data.depot_bank_balance = 500; // 5g, enough for Tab 3
        panel.update_data(data);
        let modifiers = crate::ui::KeyModifiers::default();

        // Click unlocked Tab 2 (index 1) -> DepotSelectTab(1).
        let tab1 = panel.depot_tab_bounds(1);
        assert_eq!(
            panel.handle_event(&UiEvent::MouseClick {
                x: tab1.x + 5,
                y: tab1.y + 5,
                button: MouseButton::Left,
                modifiers,
            }),
            EventResponse::Consumed
        );
        assert!(matches!(
            panel.take_actions().as_slice(),
            [WidgetAction::DepotSelectTab(1)]
        ));

        // Click Sort button -> DepotSortTab(0).
        let sort_b = *panel.sort_button.bounds();
        assert_eq!(
            panel.handle_event(&UiEvent::MouseClick {
                x: sort_b.x + 5,
                y: sort_b.y + 5,
                button: MouseButton::Left,
                modifiers,
            }),
            EventResponse::Consumed
        );
        assert!(matches!(
            panel.take_actions().as_slice(),
            [WidgetAction::DepotSortTab(0)]
        ));

        // Click locked Tab 4 (index 3, beyond sequential next) -> ignored / no action.
        let tab3 = panel.depot_tab_bounds(3);
        panel.handle_event(&UiEvent::MouseClick {
            x: tab3.x + 5,
            y: tab3.y + 5,
            button: MouseButton::Left,
            modifiers,
        });
        assert!(panel.take_actions().is_empty());
        assert_eq!(panel.pending_unlock_tab, None);

        // Click next sequential locked Tab 3 (index 2) -> opens inline confirmation.
        let tab2 = panel.depot_tab_bounds(2);
        panel.handle_event(&UiEvent::MouseClick {
            x: tab2.x + 5,
            y: tab2.y + 5,
            button: MouseButton::Left,
            modifiers,
        });
        assert_eq!(panel.pending_unlock_tab, Some(2));
        assert!(panel.take_actions().is_empty());

        // Click Buy confirmation button -> emits DepotUnlockTab(2).
        let buy_b = *panel.confirm_unlock_button.bounds();
        panel.handle_event(&UiEvent::MouseClick {
            x: buy_b.x + 5,
            y: buy_b.y + 5,
            button: MouseButton::Left,
            modifiers,
        });
        assert_eq!(panel.pending_unlock_tab, None);
        assert!(matches!(
            panel.take_actions().as_slice(),
            [WidgetAction::DepotUnlockTab(2)]
        ));
    }
}
