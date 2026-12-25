//! Money / inventory / equipment panel.
//!
//! Renders a scrollable 2-column inventory backpack grid (left) and a
//! 2×6 labeled equipment grid (right). When the player carries an item
//! (`citem > 0`), invalid equipment slots are overlaid with a blocking
//! sprite and the carried item follows the mouse cursor.

use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use mag_core::constants::{
    INV_DESTROY_CITEM, INV_SORT, INV_SPLIT, MONEY_CURSOR_SPRITES, PL_ARMS, PL_BELT, PL_BODY,
    PL_CLOAK, PL_FEET, PL_HEAD, PL_LEGS, PL_NECK, PL_RING, PL_SHIELD, PL_TWOHAND, PL_WEAPON,
    WN_ARMS, WN_BELT, WN_BODY, WN_CLOAK, WN_FEET, WN_HEAD, WN_LEGS, WN_LHAND, WN_LRING, WN_NECK,
    WN_RHAND, WN_RRING,
};

use super::settings_panel::{btn_bg, btn_border};
use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::widget::{
    Bounds, EventResponse, HudPanel, MouseButton, UiEvent, Widget, WidgetAction,
};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Size of each item cell (sprite slot) in pixels.
const CELL: i32 = 35;

/// Visible inventory rows (2 columns × 5 rows = 10 visible slots).
const INV_VISIBLE_ROWS: usize = 5;
/// Total inventory capacity.
const INV_TOTAL_SLOTS: usize = 40;
/// Maximum scroll value (in item-index units; must be even).
const INV_SCROLL_MAX: usize = INV_TOTAL_SLOTS - INV_VISIBLE_ROWS * 2;

/// Padding from the panel's left edge to the inventory grid.
const INV_GRID_PAD_X: i32 = 10;
/// Vertical offset from panel top to the first inventory row.
const INV_GRID_PAD_Y: i32 = 36;

/// Horizontal gap between the inventory grid and the equipment grid.
const GRID_GAP: i32 = 20;

/// Horizontal gap between the two equipment columns.
const EQUIP_COL_GAP: i32 = 8;

/// Equipment grid rows (2 columns × 6 rows = 12 slots).
const EQUIP_ROWS: usize = 6;

/// Scrollbar track dimensions and colors.
const SCROLL_TRACK_W: u32 = 8;
const SCROLL_KNOB_H: u32 = 14;
const SCROLL_TRACK_COLOR: Color = Color::RGBA(40, 40, 60, 160);
const SCROLL_KNOB_COLOR: Color = Color::RGB(8, 77, 23);

/// Dimmed label color for empty equipment slots.
const SLOT_LABEL_COLOR: Color = Color::RGBA(110, 110, 130, 200);

/// Color for the grid lines drawn around each inventory/equipment cell.
const CELL_GRID_COLOR: Color = Color::RGBA(80, 80, 100, 180);

/// Bitmap font index (yellow, sprite 701).
const UI_FONT: usize = 1;

/// Golden highlight color for controller-selected slots.
const CONTROLLER_SELECT_COLOR: Color = Color::RGBA(255, 200, 50, 220);

/// Gap between the bottom of the inventory grid and the sort/trash row.
const TOOLS_GAP_Y: i32 = 8;
/// Sort button size.
const SORT_BTN_W: u32 = 48;
const SORT_BTN_H: u32 = 20;
/// Horizontal gap between the sort button and the trash can.
const SORT_TRASH_GAP: i32 = 4;

/// Trash can sprite shown normally.
const TRASH_SPRITE: usize = 16969;
/// Flaming trash can sprite shown while Shift is held over it with a
/// destroyable item in hand.
const TRASH_FLAMING_SPRITE: usize = 16977;
/// Opaque region shared by both trash sprites (the 32×64 source images are
/// mostly transparent padding): `(x, y, w, h)`.
const TRASH_SRC: (i32, i32, u32, u32) = (3, 27, 25, 37);
/// On-screen size of the scaled trash can (≈1.2× the cropped sprite).
const TRASH_DRAW_W: u32 = 30;
const TRASH_DRAW_H: u32 = 44;

/// Maps the 12 equipment grid positions (row-major, 2 cols × 6 rows) to
/// `WN_*` wear-slot indices.  Matches the original C `wntab[]` order.
/// TODO: Refactor this to put this logic all in one place.
const EQUIP_WNTAB: [usize; 12] = [
    WN_HEAD, WN_CLOAK, WN_BODY, WN_ARMS, WN_NECK, WN_BELT, WN_RHAND, WN_LHAND, WN_LRING, WN_RRING,
    WN_LEGS, WN_FEET,
];

/// Human-readable labels drawn inside empty equipment cells, indexed the same
/// as `EQUIP_WNTAB`.
///
const EQUIP_LABELS: [&str; 12] = [
    "Head", "Cloak", "Body", "Arms", "Neck", "Belt", "Weapon", "Shield", "Ring", "Ring", "Legs",
    "Feet",
];

// ---------------------------------------------------------------------------
// Controller selection
// ---------------------------------------------------------------------------

/// Identifies which slot is currently selected by the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvSlotKind {
    /// A backpack slot (absolute index 0..39).
    Backpack(usize),
    /// An equipment grid position (0..11, row-major 2 cols × 6 rows).
    Equipment(usize),
}

// ---------------------------------------------------------------------------
// Data snapshot
// ---------------------------------------------------------------------------

/// Immutable per-frame snapshot of inventory/equipment state, pushed into
/// the panel by `GameScene` each render cycle.
pub struct InventoryPanelData {
    /// Inventory item sprite IDs (40 slots).
    pub items: [i32; 40],
    /// Inventory item placement flags.
    pub items_p: [i32; 40],
    /// Stack size per inventory slot (`0`/`1` = single item).
    pub item_counts: [u16; 40],
    /// Equipped item sprite IDs (indices 0-11 used, 20 reserved).
    pub worn: [i32; 20],
    /// Equipped item placement flags.
    pub worn_p: [i32; 20],
    /// Currently carried/held item sprite ID (0 = none).
    pub citem: i32,
    /// Placement bitmask of the carried item.
    pub citem_p: i32,
    /// Total gold (gold = val/100, silver = val%100).
    pub gold: i32,
    /// Currently selected/targeted character (0 = self).
    pub selected_char: u16,
    /// Whether Shift (or its mouse/controller equivalent) is currently held.
    pub shift_held: bool,
}

// ---------------------------------------------------------------------------
// Panel struct
// ---------------------------------------------------------------------------

/// The money / inventory / equipment HUD panel.
///
/// Toggleable via the HUD button bar. When visible, draws two side-by-side
/// grids: a scrollable inventory backpack (left) and a labeled equipment
/// grid (right). Consumes clicks and scroll-wheel events inside its bounds
/// to prevent them from passing through to the game world.
pub struct InventoryPanel {
    bounds: Bounds,
    bg_color: Color,
    border_color: Color,
    visible: bool,
    data: Option<InventoryPanelData>,
    inv_scroll: usize,
    mouse_x: i32,
    mouse_y: i32,
    actions: Vec<WidgetAction>,
    /// Draggable title bar with pin and close buttons.
    title_bar: TitleBar,
    /// Controller-selected slot (persisted across toggle cycles).
    controller_selected: Option<InvSlotKind>,
    /// "Sort" button below the backpack grid (sends the `INV_SORT` inventory command).
    sort_button: RectButton,
}

impl InventoryPanel {
    /// Creates a new inventory panel.
    ///
    /// # Arguments
    ///
    /// * `bounds` - Position and size.
    /// * `bg_color` - Semi-transparent background color.
    ///
    /// # Returns
    ///
    /// A new `InventoryPanel`, initially hidden.
    pub fn new(bounds: Bounds, bg_color: Color) -> Self {
        let title_bar = TitleBar::new("Inventory", bounds.x, bounds.y, bounds.width);
        let (sort_x, sort_y) = Self::sort_button_origin(bounds.x, bounds.y);
        let sort_button = RectButton::new(
            Bounds::new(sort_x, sort_y, SORT_BTN_W, SORT_BTN_H),
            btn_bg(),
        )
        .with_label("Sort", 0)
        .with_border(btn_border());
        Self {
            bounds,
            bg_color,
            border_color: Color::RGBA(120, 120, 140, 200),
            visible: false,
            data: None,
            inv_scroll: 0,
            mouse_x: 0,
            mouse_y: 0,
            actions: Vec::new(),
            title_bar,
            controller_selected: None,
            sort_button,
        }
    }

    /// Push a fresh data snapshot for this frame.
    ///
    /// # Arguments
    ///
    /// * `data` - Current inventory/equipment state from `PlayerState`.
    pub fn update_data(&mut self, data: InventoryPanelData) {
        self.data = Some(data);
    }

    /// Toggles the panel's visibility.
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    /// Returns whether the panel is currently visible.
    ///
    /// # Returns
    ///
    /// * `true` when `is_visible` succeeds or the condition is met, otherwise `false`.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    // -----------------------------------------------------------------------
    // Layout helpers
    // -----------------------------------------------------------------------

    /// Top-left corner of the inventory grid (absolute pixel coords).
    fn inv_origin(&self) -> (i32, i32) {
        (
            self.bounds.x + INV_GRID_PAD_X,
            self.bounds.y + INV_GRID_PAD_Y,
        )
    }

    /// Top-left corner of the equipment grid (absolute pixel coords).
    fn equip_origin(&self) -> (i32, i32) {
        let (ix, iy) = self.inv_origin();
        (ix + 2 * CELL + GRID_GAP, iy)
    }

    /// Pixel rect of the inventory scroll track.
    fn scroll_track_rect(&self) -> sdl2::rect::Rect {
        let (ix, iy) = self.inv_origin();
        let x = ix + 2 * CELL + 4;
        let h = (INV_VISIBLE_ROWS as i32) * CELL;
        sdl2::rect::Rect::new(x, iy, SCROLL_TRACK_W, h as u32)
    }

    /// Top-left corner of the trash can drop zone for a panel at the given
    /// position. The trash can sits right of the sort button, below the
    /// backpack grid.
    ///
    /// # Arguments
    ///
    /// * `panel_x` - Panel left edge.
    /// * `panel_y` - Panel top edge.
    ///
    /// # Returns
    ///
    /// * `(x, y)` absolute pixel coordinates.
    fn trash_origin(panel_x: i32, panel_y: i32) -> (i32, i32) {
        (
            panel_x + INV_GRID_PAD_X + SORT_BTN_W as i32 + SORT_TRASH_GAP,
            panel_y + INV_GRID_PAD_Y + INV_VISIBLE_ROWS as i32 * CELL + TOOLS_GAP_Y,
        )
    }

    /// Top-left corner of the sort button for a panel at the given position,
    /// vertically centered on the trash can.
    ///
    /// # Arguments
    ///
    /// * `panel_x` - Panel left edge.
    /// * `panel_y` - Panel top edge.
    ///
    /// # Returns
    ///
    /// * `(x, y)` absolute pixel coordinates.
    fn sort_button_origin(panel_x: i32, panel_y: i32) -> (i32, i32) {
        let (_, trash_y) = Self::trash_origin(panel_x, panel_y);
        (
            panel_x + INV_GRID_PAD_X,
            trash_y + (TRASH_DRAW_H as i32 - SORT_BTN_H as i32) / 2,
        )
    }

    /// Pixel rect of the trash can drop zone.
    fn trash_rect(&self) -> sdl2::rect::Rect {
        let (x, y) = Self::trash_origin(self.bounds.x, self.bounds.y);
        sdl2::rect::Rect::new(x, y, TRASH_DRAW_W, TRASH_DRAW_H)
    }

    /// Returns `true` when the mouse is over the trash can.
    fn is_trash_hovered(&self) -> bool {
        self.trash_rect()
            .contains_point((self.mouse_x, self.mouse_y))
    }

    /// Returns `true` when the carried item may be destroyed in the trash
    /// can: something is held and it is not a gold stack.
    ///
    /// # Arguments
    ///
    /// * `data` - Current inventory snapshot.
    fn can_trash_citem(data: &InventoryPanelData) -> bool {
        data.citem > 0 && !MONEY_CURSOR_SPRITES.contains(&data.citem)
    }

    /// Named automation targets for the visible inventory panel.
    ///
    /// Exposes `inventory_sort`, `inventory_trash`, `inventory_slot_<n>` for
    /// the ten visible backpack cells (row-major, relative to the current
    /// scroll), and `inventory_worn_<n>` for the twelve equipment cells
    /// (row-major, 2 columns × 6 rows).
    ///
    /// # Returns
    ///
    /// * `(name, bounds)` pairs; empty while the panel is hidden.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        const SLOT_NAMES: [&str; INV_VISIBLE_ROWS * 2] = [
            "inventory_slot_0",
            "inventory_slot_1",
            "inventory_slot_2",
            "inventory_slot_3",
            "inventory_slot_4",
            "inventory_slot_5",
            "inventory_slot_6",
            "inventory_slot_7",
            "inventory_slot_8",
            "inventory_slot_9",
        ];
        const WORN_NAMES: [&str; EQUIP_ROWS * 2] = [
            "inventory_worn_0",
            "inventory_worn_1",
            "inventory_worn_2",
            "inventory_worn_3",
            "inventory_worn_4",
            "inventory_worn_5",
            "inventory_worn_6",
            "inventory_worn_7",
            "inventory_worn_8",
            "inventory_worn_9",
            "inventory_worn_10",
            "inventory_worn_11",
        ];
        if !self.visible {
            return Vec::new();
        }
        let trash = self.trash_rect();
        let mut targets = vec![
            ("inventory_sort", *self.sort_button.bounds()),
            (
                "inventory_trash",
                Bounds::new(trash.x(), trash.y(), trash.width(), trash.height()),
            ),
        ];
        let (ix, iy) = self.inv_origin();
        targets.extend(SLOT_NAMES.iter().enumerate().map(|(n, &name)| {
            let (col, row) = ((n % 2) as i32, (n / 2) as i32);
            let bounds = Bounds::new(ix + col * CELL, iy + row * CELL, CELL as u32, CELL as u32);
            (name, bounds)
        }));
        let (ex, ey) = self.equip_origin();
        targets.extend(WORN_NAMES.iter().enumerate().map(|(n, &name)| {
            let (col, row) = ((n % 2) as i32, (n / 2) as i32);
            let x = ex + col * (CELL + EQUIP_COL_GAP);
            (
                name,
                Bounds::new(x, ey + row * CELL, CELL as u32, CELL as u32),
            )
        }));
        targets
    }

    /// Returns which inventory slot index the mouse is hovering, if any.
    fn hovered_inv_slot(&self) -> Option<usize> {
        let (ox, oy) = self.inv_origin();
        let mx = self.mouse_x - ox;
        let my = self.mouse_y - oy;
        if mx < 0 || my < 0 {
            return None;
        }
        let col = (mx / CELL) as usize;
        let row = (my / CELL) as usize;
        if col < 2
            && row < INV_VISIBLE_ROWS
            && mx < 2 * CELL
            && my < (INV_VISIBLE_ROWS as i32) * CELL
        {
            let idx = self.inv_scroll + row * 2 + col;
            if idx < INV_TOTAL_SLOTS {
                Some(idx)
            } else {
                None
            }
        } else {
            None
        }
    }

    /// Returns which equipment grid position (0..11) the mouse is hovering.
    ///
    /// Accounts for `EQUIP_COL_GAP` between the two columns: clicks in the
    /// gap region return `None`.
    fn hovered_equip_pos(&self) -> Option<usize> {
        let (ox, oy) = self.equip_origin();
        let mx = self.mouse_x - ox;
        let my = self.mouse_y - oy;
        if mx < 0 || my < 0 {
            return None;
        }
        let col = if mx < CELL {
            0usize
        } else if (CELL + EQUIP_COL_GAP..2 * CELL + EQUIP_COL_GAP).contains(&mx) {
            1usize
        } else {
            return None;
        };
        let row = (my / CELL) as usize;
        if row < EQUIP_ROWS && my < (EQUIP_ROWS as i32) * CELL {
            Some(row * 2 + col)
        } else {
            None
        }
    }

    /// Returns `true` when the tracked mouse position is within the panel's bounds.
    ///
    /// Used by the helper-text renderer to suppress world-label logic while
    /// the cursor is anywhere over the panel.
    ///
    /// # Returns
    ///
    /// * `true` when `is_cursor_over_panel` succeeds or the condition is met, otherwise `false`.
    pub fn is_cursor_over_panel(&self) -> bool {
        self.bounds.contains_point(self.mouse_x, self.mouse_y)
    }

    /// Returns the context-sensitive helper text label for whatever slot the
    /// cursor is currently over, or `None` when no label should be shown.
    ///
    /// **Backpack slots:**
    /// - Shift not held, non-empty slot --> `"USE"`
    /// - Shift held, non-empty slot, hand empty --> `"PICK UP"`
    /// - Shift held, non-empty slot, hand has item --> `"SWAP"`
    /// - Empty slot, hand has item --> `"DROP"`
    /// - Empty slot, hand empty --> `None`
    ///
    /// **Equipment slots:**
    /// - Shift not held, slot occupied --> `"USE"`
    /// - Shift held, hand has item, slot occupied --> `"SWAP"`
    /// - Shift held, hand has item, slot empty --> `"EQUIP"`
    /// - Otherwise --> `None`
    ///
    /// **Trash can:**
    /// - Shift held, hand has a non-gold item --> `"DESTROY"`
    /// - Otherwise --> `None`
    ///
    /// # Arguments
    ///
    /// * `shift` - `true` when the Shift modifier key is currently held.
    ///
    /// # Returns
    ///
    /// * `Some(&'static str)` with the action label, or `None`.
    pub fn hovered_label(&self, shift: bool) -> Option<&'static str> {
        let data = self.data.as_ref()?;

        if self.is_trash_hovered() {
            return (shift && Self::can_trash_citem(data)).then_some("DESTROY");
        }

        // ── Backpack grid ──────────────────────────────────────────────────
        if let Some(idx) = self.hovered_inv_slot() {
            if data.items[idx] <= 0 {
                return if data.citem > 0 { Some("DROP") } else { None };
            }
            return Some(if shift {
                if data.citem > 0 { "SWAP" } else { "PICK UP" }
            } else {
                "USE"
            });
        }

        // ── Equipment grid ─────────────────────────────────────────────────
        if let Some(pos) = self.hovered_equip_pos() {
            let wn_slot = EQUIP_WNTAB[pos];
            let slot_has_item = data.worn[wn_slot] > 0;
            if shift && data.citem > 0 {
                return Some(if slot_has_item { "SWAP" } else { "EQUIP" });
            }
            if !shift && slot_has_item {
                return Some("USE");
            }
        }

        None
    }

    // -----------------------------------------------------------------------
    // Controller navigation
    // -----------------------------------------------------------------------

    /// Returns the current controller-selected slot, if any.
    ///
    /// # Returns
    ///
    /// * `Some` value when `controller_selected` produces one, otherwise `None`.
    pub fn controller_selected(&self) -> Option<InvSlotKind> {
        self.controller_selected
    }

    /// Sets the controller-selected slot.
    ///
    /// # Arguments
    ///
    /// * `slot` - Slot index used by this function.
    pub fn set_controller_selected(&mut self, slot: Option<InvSlotKind>) {
        self.controller_selected = slot;
    }

    /// Clears the controller selection.
    pub fn clear_controller_selection(&mut self) {
        self.controller_selected = None;
    }

    /// Ensures a controller selection exists; if `None`, initialises to
    /// `Backpack(0)`.  Called when the panel is opened via D-PAD.
    pub fn ensure_controller_selection(&mut self) {
        if self.controller_selected.is_none() {
            self.controller_selected = Some(InvSlotKind::Backpack(self.inv_scroll));
        }
    }

    /// Navigate the controller selection upward.
    pub fn controller_nav_up(&mut self) {
        match self.controller_selected {
            None => self.ensure_controller_selection(),
            Some(InvSlotKind::Backpack(idx)) => {
                let col = (idx - self.inv_scroll) % 2;
                if idx >= self.inv_scroll + 2 {
                    // Move up one row within visible area.
                    self.controller_selected = Some(InvSlotKind::Backpack(idx - 2));
                } else if self.inv_scroll >= 2 {
                    // Scroll up and keep top row selected.
                    self.inv_scroll -= 2;
                    self.inv_scroll &= !1usize;
                    self.controller_selected = Some(InvSlotKind::Backpack(self.inv_scroll + col));
                }
                // else: already at top, do nothing
            }
            Some(InvSlotKind::Equipment(pos)) => {
                let col = pos % 2;
                let row = pos / 2;
                if row > 0 {
                    self.controller_selected = Some(InvSlotKind::Equipment((row - 1) * 2 + col));
                }
            }
        }
    }

    /// Navigate the controller selection downward.
    pub fn controller_nav_down(&mut self) {
        match self.controller_selected {
            None => self.ensure_controller_selection(),
            Some(InvSlotKind::Backpack(idx)) => {
                let col = (idx - self.inv_scroll) % 2;
                let vis_row = (idx - self.inv_scroll) / 2;
                if vis_row + 1 < INV_VISIBLE_ROWS {
                    // Move down within visible area.
                    let new = idx + 2;
                    if new < INV_TOTAL_SLOTS {
                        self.controller_selected = Some(InvSlotKind::Backpack(new));
                    }
                } else if self.inv_scroll + 2 <= INV_SCROLL_MAX {
                    // Scroll down and keep bottom row selected.
                    self.inv_scroll += 2;
                    self.inv_scroll &= !1usize;
                    let new = self.inv_scroll + (INV_VISIBLE_ROWS - 1) * 2 + col;
                    if new < INV_TOTAL_SLOTS {
                        self.controller_selected = Some(InvSlotKind::Backpack(new));
                    }
                }
            }
            Some(InvSlotKind::Equipment(pos)) => {
                let col = pos % 2;
                let row = pos / 2;
                if row + 1 < EQUIP_ROWS {
                    self.controller_selected = Some(InvSlotKind::Equipment((row + 1) * 2 + col));
                }
            }
        }
    }

    /// Navigate the controller selection left.
    pub fn controller_nav_left(&mut self) {
        match self.controller_selected {
            None => self.ensure_controller_selection(),
            Some(InvSlotKind::Backpack(idx)) => {
                let col = (idx - self.inv_scroll) % 2;
                if col > 0 {
                    self.controller_selected = Some(InvSlotKind::Backpack(idx - 1));
                }
            }
            Some(InvSlotKind::Equipment(pos)) => {
                let col = pos % 2;
                let row = pos / 2;
                if col > 0 {
                    self.controller_selected = Some(InvSlotKind::Equipment(row * 2 + col - 1));
                } else {
                    // Jump from equipment col 0 → backpack col 1 (same row,
                    // clamped to the backpack's visible area).
                    let bp_row = row.min(INV_VISIBLE_ROWS - 1);
                    let bp_idx = self.inv_scroll + bp_row * 2 + 1;
                    if bp_idx < INV_TOTAL_SLOTS {
                        self.controller_selected = Some(InvSlotKind::Backpack(bp_idx));
                    }
                }
            }
        }
    }

    /// Navigate the controller selection right.
    pub fn controller_nav_right(&mut self) {
        match self.controller_selected {
            None => self.ensure_controller_selection(),
            Some(InvSlotKind::Backpack(idx)) => {
                let col = (idx - self.inv_scroll) % 2;
                if col == 0 {
                    // Move to col 1 in backpack.
                    let new = idx + 1;
                    if new < INV_TOTAL_SLOTS {
                        self.controller_selected = Some(InvSlotKind::Backpack(new));
                    }
                } else {
                    // Jump from backpack col 1 → equipment col 0 (same row,
                    // clamped to equipment grid height).
                    let vis_row = (idx - self.inv_scroll) / 2;
                    let eq_row = vis_row.min(EQUIP_ROWS - 1);
                    self.controller_selected = Some(InvSlotKind::Equipment(eq_row * 2));
                }
            }
            Some(InvSlotKind::Equipment(pos)) => {
                let col = pos % 2;
                let row = pos / 2;
                if col == 0 {
                    self.controller_selected = Some(InvSlotKind::Equipment(row * 2 + 1));
                }
                // col 1 is rightmost in equipment grid — do nothing
            }
        }
    }

    /// Activate (use / pick up / equip) the given controller-selected slot.
    ///
    /// Emits the same `WidgetAction::InvAction` as a mouse click would.
    ///
    /// # Arguments
    ///
    /// * `slot` - Which slot to interact with.
    /// * `shift` - `true` when LB (shift-equivalent) is held.
    pub fn controller_activate(&mut self, slot: InvSlotKind, shift: bool) {
        let data = match self.data.as_ref() {
            Some(d) => d,
            None => return,
        };
        let selected_char = u32::from(data.selected_char);

        match slot {
            InvSlotKind::Backpack(idx) => {
                if idx >= INV_TOTAL_SLOTS {
                    return;
                }
                let a = if shift { 0u32 } else { 6u32 };
                self.actions.push(WidgetAction::InvAction {
                    a,
                    b: idx as u32,
                    selected_char,
                });
            }
            InvSlotKind::Equipment(pos) => {
                if pos >= 12 {
                    return;
                }
                let wn_slot = EQUIP_WNTAB[pos];
                let a = if shift { 1u32 } else { 5u32 };
                self.actions.push(WidgetAction::InvAction {
                    a,
                    b: wn_slot as u32,
                    selected_char,
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // Slot-acceptance / blocking helpers
    // -----------------------------------------------------------------------

    /// Returns `true` if a carried item with placement flags `citem_p` can
    /// be placed into the given `WN_*` wear slot.
    fn slot_accepts(slot: usize, citem_p: u16) -> bool {
        match slot {
            WN_HEAD => (citem_p & PL_HEAD) != 0,
            WN_NECK => (citem_p & PL_NECK) != 0,
            WN_BODY => (citem_p & PL_BODY) != 0,
            WN_ARMS => (citem_p & PL_ARMS) != 0,
            WN_BELT => (citem_p & PL_BELT) != 0,
            WN_LEGS => (citem_p & PL_LEGS) != 0,
            WN_FEET => (citem_p & PL_FEET) != 0,
            WN_RHAND => (citem_p & PL_WEAPON) != 0,
            WN_LHAND => (citem_p & PL_SHIELD) != 0,
            WN_CLOAK => (citem_p & PL_CLOAK) != 0,
            WN_LRING | WN_RRING => (citem_p & PL_RING) != 0,
            _ => true,
        }
    }

    /// Compute which of the 20 wear slots are blocked given carried-item
    /// placement flags and the currently-equipped right-hand placement.
    fn compute_blocked(citem_p: u16, worn_p: &[i32; 20]) -> [bool; 20] {
        let mut blocked = [false; 20];
        for (slot, is_blocked) in blocked.iter_mut().enumerate() {
            *is_blocked = !Self::slot_accepts(slot, citem_p);
        }
        if (worn_p[WN_RHAND] as u16 & PL_TWOHAND) != 0 {
            blocked[WN_LHAND] = true;
        }
        blocked
    }

    // -----------------------------------------------------------------------
    // Rendering helpers
    // -----------------------------------------------------------------------

    /// Draw a single item sprite with an optional additive hover highlight.
    fn draw_item(
        ctx: &mut RenderContext,
        sprite_id: i32,
        x: i32,
        y: i32,
        hovered: bool,
    ) -> Result<(), String> {
        if sprite_id <= 0 {
            return Ok(());
        }
        let tex = ctx.gfx.get_texture(sprite_id as usize);
        let q = tex.query();
        ctx.canvas.copy(
            tex,
            None,
            Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
        )?;

        if hovered {
            tex.set_blend_mode(sdl2::render::BlendMode::Add);
            tex.set_alpha_mod(96);
            let result = ctx.canvas.copy(
                tex,
                None,
                Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
            );
            tex.set_alpha_mod(255);
            tex.set_blend_mode(sdl2::render::BlendMode::Blend);
            result?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Widget trait impl
// ---------------------------------------------------------------------------

impl Widget for InventoryPanel {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);
        let (sort_x, sort_y) = Self::sort_button_origin(x, y);
        self.sort_button.set_position(sort_x, sort_y);
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if !self.visible {
            return EventResponse::Ignored;
        }

        // --- Title bar gets first crack at all events ---
        let (tb_resp, drag_pos) = self.title_bar.handle_event(event);
        if let Some((new_x, new_y)) = drag_pos {
            let (cx, cy) = clamp_to_viewport(new_x, new_y, self.bounds.width, self.bounds.height);
            self.set_position(cx, cy);
        }
        if self.title_bar.was_close_requested() {
            self.visible = false;
            self.actions
                .push(WidgetAction::TogglePanel(HudPanel::Inventory));
            return EventResponse::Consumed;
        }
        if tb_resp == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        match event {
            UiEvent::MouseMove { x, y } => {
                self.mouse_x = *x;
                self.mouse_y = *y;
                self.sort_button.handle_event(event);
                // Don't consume — other widgets and GameScene also track mouse.
                EventResponse::Ignored
            }
            UiEvent::MouseWheel { x, y, delta } => {
                if !self.bounds.contains_point(*x, *y) {
                    return EventResponse::Ignored;
                }
                // Scroll inventory by one row (2 slots) per wheel tick.
                if *delta < 0 {
                    self.inv_scroll = (self.inv_scroll + 2).min(INV_SCROLL_MAX);
                } else if *delta > 0 {
                    self.inv_scroll = self.inv_scroll.saturating_sub(2);
                }
                // Keep scroll aligned to full rows.
                self.inv_scroll &= !1usize;
                EventResponse::Consumed
            }
            UiEvent::MouseClick {
                x,
                y,
                button,
                modifiers,
            } => {
                if !self.bounds.contains_point(*x, *y) {
                    return EventResponse::Ignored;
                }
                // Sync stored coords so hovered_inv_slot / hovered_equip_pos
                // use the click position even if no MouseMove preceded it.
                self.mouse_x = *x;
                self.mouse_y = *y;

                let data = match self.data.as_ref() {
                    Some(d) => d,
                    None => return EventResponse::Consumed,
                };
                let selected_char = u32::from(data.selected_char);

                if self.sort_button.handle_event(event) == EventResponse::Consumed {
                    self.actions.push(WidgetAction::InvAction {
                        a: INV_SORT,
                        b: 0,
                        selected_char,
                    });
                    return EventResponse::Consumed;
                }

                if self.is_trash_hovered() {
                    if *button == MouseButton::Left
                        && modifiers.shift
                        && Self::can_trash_citem(data)
                    {
                        self.actions.push(WidgetAction::InvAction {
                            a: INV_DESTROY_CITEM,
                            b: 0,
                            selected_char,
                        });
                    }
                    return EventResponse::Consumed;
                }

                // Check inventory grid hit.
                if let Some(idx) = self.hovered_inv_slot() {
                    match button {
                        MouseButton::Right => {
                            self.actions.push(WidgetAction::InvLookAction {
                                a: idx as u32,
                                b: 0,
                                c: selected_char,
                            });
                        }
                        MouseButton::Left if modifiers.ctrl && data.citem == 0 => {
                            // Ctrl splits one off a stack; Ctrl+Shift splits half.
                            let count = u32::from(data.item_counts[idx]);
                            if count >= 2 {
                                let amount = if modifiers.shift { count / 2 } else { 1 };
                                self.actions.push(WidgetAction::InvAction {
                                    a: INV_SPLIT,
                                    b: idx as u32,
                                    selected_char: amount,
                                });
                            }
                        }
                        MouseButton::Left => {
                            let a = if modifiers.shift { 0u32 } else { 6u32 };
                            self.actions.push(WidgetAction::InvAction {
                                a,
                                b: idx as u32,
                                selected_char,
                            });
                        }
                        _ => {}
                    }
                    return EventResponse::Consumed;
                }

                // Check equipment grid hit.
                if let Some(pos) = self.hovered_equip_pos() {
                    let wn_slot = EQUIP_WNTAB[pos];
                    match button {
                        MouseButton::Right => {
                            self.actions.push(WidgetAction::InvAction {
                                a: 7,
                                b: wn_slot as u32,
                                selected_char,
                            });
                        }
                        MouseButton::Left => {
                            let a = if modifiers.shift { 1u32 } else { 5u32 };
                            self.actions.push(WidgetAction::InvAction {
                                a,
                                b: wn_slot as u32,
                                selected_char,
                            });
                        }
                        _ => {}
                    }
                    return EventResponse::Consumed;
                }

                EventResponse::Consumed
            }
            _ => EventResponse::Ignored,
        }
    }

    fn take_actions(&mut self) -> Vec<WidgetAction> {
        std::mem::take(&mut self.actions)
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.visible {
            return Ok(());
        }
        let data = match self.data.as_ref() {
            Some(d) => d,
            None => return Ok(()),
        };

        // --- Background + border ---
        let rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(self.bg_color);
        ctx.canvas.fill_rect(rect)?;
        ctx.canvas.set_draw_color(self.border_color);
        ctx.canvas.draw_rect(rect)?;

        // --- Title bar (draggable, with pin/close) ---
        self.title_bar.render(ctx)?;

        // --- Money line ---
        let money_cx = self.bounds.x + self.bounds.width as i32 / 2;
        let money_y = self.bounds.y + TITLE_BAR_H + 2;
        let gold = data.gold / 100;
        let silver = data.gold % 100;
        let money_text = format!("{}G {}S", gold, silver);
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            UI_FONT,
            &money_text,
            money_cx,
            money_y,
            font_cache::TextStyle::centered(),
        )?;

        // --- Inventory grid (left, scrollable) ---
        let (inv_x, inv_y) = self.inv_origin();
        let hovered_inv = self.hovered_inv_slot();

        // Draw inventory cell grid.
        ctx.canvas.set_draw_color(CELL_GRID_COLOR);
        for n in 0..(INV_VISIBLE_ROWS * 2) {
            let col = (n % 2) as i32;
            let row = (n / 2) as i32;
            ctx.canvas.draw_rect(sdl2::rect::Rect::new(
                inv_x + col * CELL,
                inv_y + row * CELL,
                CELL as u32,
                CELL as u32,
            ))?;
        }

        for n in 0..(INV_VISIBLE_ROWS * 2) {
            let idx = self.inv_scroll + n;
            if idx >= INV_TOTAL_SLOTS {
                break;
            }
            let sprite = data.items[idx];
            let col = (n % 2) as i32;
            let row = (n / 2) as i32;
            let x = inv_x + col * CELL;
            let y = inv_y + row * CELL;
            let hovered = hovered_inv == Some(idx);
            Self::draw_item(ctx, sprite, x, y, hovered)?;
            if sprite > 0 {
                font_cache::draw_stack_count(
                    ctx.canvas,
                    ctx.gfx,
                    data.item_counts[idx],
                    x,
                    y,
                    CELL,
                )?;
            }
        }

        // --- Inventory scrollbar ---
        let track = self.scroll_track_rect();
        ctx.canvas.set_draw_color(SCROLL_TRACK_COLOR);
        ctx.canvas.fill_rect(track)?;

        if INV_SCROLL_MAX > 0 {
            let track_h = track.height() as i32 - SCROLL_KNOB_H as i32;
            let knob_y = track.y() + (self.inv_scroll as i32 * track_h) / (INV_SCROLL_MAX as i32);
            ctx.canvas.set_draw_color(SCROLL_KNOB_COLOR);
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                track.x(),
                knob_y,
                SCROLL_TRACK_W,
                SCROLL_KNOB_H,
            ))?;
        }

        // --- Sort button + trash can (below the backpack grid) ---
        self.sort_button.render(ctx)?;

        let trash_dst = self.trash_rect();
        let trash_hovered = self.is_trash_hovered();
        let trash_armed = trash_hovered && Self::can_trash_citem(data);
        let trash_sprite = if trash_armed && data.shift_held {
            TRASH_FLAMING_SPRITE
        } else {
            TRASH_SPRITE
        };
        let (sx, sy, sw, sh) = TRASH_SRC;
        let trash_src = sdl2::rect::Rect::new(sx, sy, sw, sh);
        let tex = ctx.gfx.get_texture(trash_sprite);
        ctx.canvas.copy(tex, Some(trash_src), Some(trash_dst))?;
        if trash_armed {
            tex.set_blend_mode(BlendMode::Add);
            tex.set_alpha_mod(64);
            let result = ctx.canvas.copy(tex, Some(trash_src), Some(trash_dst));
            tex.set_alpha_mod(255);
            tex.set_blend_mode(BlendMode::Blend);
            result?;
        }

        // --- Equipment grid (right, with slot labels) ---
        let (eq_x, eq_y) = self.equip_origin();
        let hovered_eq = self.hovered_equip_pos();

        // Draw equipment cell grid.
        ctx.canvas.set_draw_color(CELL_GRID_COLOR);
        for n in 0..12usize {
            let col = (n % 2) as i32;
            let row = (n / 2) as i32;
            ctx.canvas.draw_rect(sdl2::rect::Rect::new(
                eq_x + col * (CELL + EQUIP_COL_GAP),
                eq_y + row * CELL,
                CELL as u32,
                CELL as u32,
            ))?;
        }

        // Pre-compute blocked slots if carrying an item.
        let blocked = if data.citem > 0 {
            Some(Self::compute_blocked(data.citem_p as u16, &data.worn_p))
        } else {
            None
        };

        for n in 0..12usize {
            let worn_index = EQUIP_WNTAB[n];
            let sprite = data.worn[worn_index];
            let col = (n % 2) as i32;
            let row = (n / 2) as i32;
            let x = eq_x + col * (CELL + EQUIP_COL_GAP);
            let y = eq_y + row * CELL;

            if sprite > 0 {
                let hovered = hovered_eq == Some(n);
                Self::draw_item(ctx, sprite, x, y, hovered)?;
            } else {
                // Draw a label inside the empty slot.
                let cx = x + CELL / 2;
                let cy = y + CELL / 2 - 5;
                ctx.canvas.set_draw_color(SLOT_LABEL_COLOR);
                font_cache::draw_text(
                    ctx.canvas,
                    ctx.gfx,
                    UI_FONT,
                    EQUIP_LABELS[n],
                    cx,
                    cy,
                    font_cache::TextStyle::centered(),
                )?;
            }

            // Blocked-slot overlay (sprite 4) when carrying an incompatible item.
            if let Some(ref bl) = blocked
                && bl[worn_index]
            {
                let tex = ctx.gfx.get_texture(4);
                let q = tex.query();
                ctx.canvas.copy(
                    tex,
                    None,
                    Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
                )?;
            }
        }

        // --- Controller selection highlight (golden stroke) ---
        if let Some(sel) = self.controller_selected {
            let sel_rect = match sel {
                InvSlotKind::Backpack(idx) => {
                    // Only draw if the slot is in the visible scroll window.
                    if idx >= self.inv_scroll && idx < self.inv_scroll + INV_VISIBLE_ROWS * 2 {
                        let vis = idx - self.inv_scroll;
                        let col = (vis % 2) as i32;
                        let row = (vis / 2) as i32;
                        Some(sdl2::rect::Rect::new(
                            inv_x + col * CELL,
                            inv_y + row * CELL,
                            CELL as u32,
                            CELL as u32,
                        ))
                    } else {
                        None
                    }
                }
                InvSlotKind::Equipment(pos) if pos < 12 => {
                    let col = (pos % 2) as i32;
                    let row = (pos / 2) as i32;
                    Some(sdl2::rect::Rect::new(
                        eq_x + col * (CELL + EQUIP_COL_GAP),
                        eq_y + row * CELL,
                        CELL as u32,
                        CELL as u32,
                    ))
                }
                _ => None,
            };

            if let Some(r) = sel_rect {
                ctx.canvas.set_blend_mode(BlendMode::Blend);
                ctx.canvas.set_draw_color(CONTROLLER_SELECT_COLOR);
                ctx.canvas.draw_rect(r)?;
                // Inner rect for 2px-thick border effect.
                if CELL > 2 {
                    let inner = sdl2::rect::Rect::new(
                        r.x() + 1,
                        r.y() + 1,
                        (CELL - 2) as u32,
                        (CELL - 2) as u32,
                    );
                    ctx.canvas.draw_rect(inner)?;
                }
            }
        }

        Ok(())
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

    /// Helper to create a default data snapshot for testing.
    fn test_data() -> InventoryPanelData {
        InventoryPanelData {
            items: [0; 40],
            items_p: [0; 40],
            item_counts: [0; 40],
            worn: [0; 20],
            worn_p: [0; 20],
            citem: 0,
            citem_p: 0,
            gold: 0,
            selected_char: 0,
            shift_held: false,
        }
    }

    #[test]
    fn starts_hidden() {
        let panel = InventoryPanel::new(Bounds::new(0, 0, 100, 100), Color::RGBA(0, 0, 0, 180));
        assert!(!panel.is_visible());
    }

    #[test]
    fn toggle_flips_visibility() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 100, 100), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        assert!(panel.is_visible());
        panel.toggle();
        assert!(!panel.is_visible());
    }

    #[test]
    fn hidden_panel_ignores_clicks() {
        let mut panel =
            InventoryPanel::new(Bounds::new(10, 10, 100, 100), Color::RGBA(0, 0, 0, 180));
        let resp = panel.handle_event(&UiEvent::MouseClick {
            x: 50,
            y: 50,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
    }

    #[test]
    fn visible_panel_consumes_clicks_inside() {
        let mut panel =
            InventoryPanel::new(Bounds::new(10, 10, 100, 100), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        let resp = panel.handle_event(&UiEvent::MouseClick {
            x: 50,
            y: 50,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Consumed);
    }

    #[test]
    fn visible_panel_ignores_clicks_outside() {
        let mut panel =
            InventoryPanel::new(Bounds::new(10, 10, 100, 100), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        let resp = panel.handle_event(&UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        });
        assert_eq!(resp, EventResponse::Ignored);
    }

    #[test]
    fn scroll_clamps_to_max() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        // Scroll down many times — must not exceed INV_SCROLL_MAX.
        for _ in 0..100 {
            panel.handle_event(&UiEvent::MouseWheel {
                x: 50,
                y: 50,
                delta: -1,
            });
        }
        assert!(panel.inv_scroll <= INV_SCROLL_MAX);
        assert_eq!(panel.inv_scroll % 2, 0);
    }

    #[test]
    fn scroll_clamps_to_zero() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        // Scroll up from zero — must stay at 0.
        panel.handle_event(&UiEvent::MouseWheel {
            x: 50,
            y: 50,
            delta: 1,
        });
        assert_eq!(panel.inv_scroll, 0);
    }

    #[test]
    fn hidden_panel_ignores_wheel() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        let resp = panel.handle_event(&UiEvent::MouseWheel {
            x: 50,
            y: 50,
            delta: -1,
        });
        assert_eq!(resp, EventResponse::Ignored);
        assert_eq!(panel.inv_scroll, 0);
    }

    #[test]
    fn slot_accepts_head() {
        assert!(InventoryPanel::slot_accepts(WN_HEAD, PL_HEAD));
        assert!(!InventoryPanel::slot_accepts(WN_HEAD, PL_NECK));
    }

    #[test]
    fn slot_accepts_weapon_shield() {
        assert!(InventoryPanel::slot_accepts(WN_RHAND, PL_WEAPON));
        assert!(!InventoryPanel::slot_accepts(WN_RHAND, PL_SHIELD));
        assert!(InventoryPanel::slot_accepts(WN_LHAND, PL_SHIELD));
        assert!(!InventoryPanel::slot_accepts(WN_LHAND, PL_WEAPON));
    }

    #[test]
    fn slot_accepts_ring_both_hands() {
        assert!(InventoryPanel::slot_accepts(WN_LRING, PL_RING));
        assert!(InventoryPanel::slot_accepts(WN_RRING, PL_RING));
        assert!(!InventoryPanel::slot_accepts(WN_LRING, PL_HEAD));
    }

    #[test]
    fn twohand_blocks_lhand() {
        let mut worn_p = [0i32; 20];
        worn_p[WN_RHAND] = i32::from(PL_TWOHAND);
        let blocked = InventoryPanel::compute_blocked(PL_WEAPON, &worn_p);
        assert!(blocked[WN_LHAND]);
    }

    #[test]
    fn blocked_array_size() {
        let worn_p = [0i32; 20];
        let blocked = InventoryPanel::compute_blocked(PL_HEAD, &worn_p);
        assert_eq!(blocked.len(), 20);
        // Head item should only be accepted in HEAD slot.
        assert!(!blocked[WN_HEAD]);
        assert!(blocked[WN_NECK]);
        assert!(blocked[WN_BODY]);
    }

    #[test]
    fn update_data_stores_snapshot() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        assert!(panel.data.is_none());
        panel.update_data(test_data());
        assert!(panel.data.is_some());
    }

    #[test]
    fn hovered_label_drop_on_empty_slot_with_item_in_hand() {
        // Panel bounds chosen so that the first inventory slot falls under
        // the simulated cursor position used below.
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        let mut data = test_data();
        // Slot 0 is empty; player is carrying an item.
        data.citem = 42;
        panel.update_data(data);
        // Move cursor over the first inventory slot (INV_GRID_PAD_X + 1, INV_GRID_PAD_Y + 1).
        let mx = INV_GRID_PAD_X + 1;
        let my = INV_GRID_PAD_Y + 1;
        panel.handle_event(&UiEvent::MouseMove { x: mx, y: my });
        assert_eq!(panel.hovered_label(false), Some("DROP"));
        assert_eq!(panel.hovered_label(true), Some("DROP"));
    }

    #[test]
    fn hovered_label_none_on_empty_slot_without_item_in_hand() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 400, 300), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        panel.update_data(test_data()); // citem == 0, slot 0 empty
        let mx = INV_GRID_PAD_X + 1;
        let my = INV_GRID_PAD_Y + 1;
        panel.handle_event(&UiEvent::MouseMove { x: mx, y: my });
        assert_eq!(panel.hovered_label(false), None);
        assert_eq!(panel.hovered_label(true), None);
    }

    /// Builds a visible panel at the origin carrying `citem`, with the
    /// cursor over the trash can.
    fn panel_over_trash(citem: i32) -> (InventoryPanel, i32, i32) {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 190, 280), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        let mut data = test_data();
        data.citem = citem;
        panel.update_data(data);
        let r = panel.trash_rect();
        let (x, y) = (r.x() + 2, r.y() + 2);
        panel.handle_event(&UiEvent::MouseMove { x, y });
        (panel, x, y)
    }

    fn left_click(x: i32, y: i32, shift: bool) -> UiEvent {
        UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            modifiers: KeyModifiers {
                shift,
                ..KeyModifiers::default()
            },
        }
    }

    #[test]
    fn trash_label_destroy_only_with_shift_and_non_gold_item() {
        let (panel, _, _) = panel_over_trash(42);
        assert_eq!(panel.hovered_label(true), Some("DESTROY"));
        assert_eq!(panel.hovered_label(false), None);

        let (gold_panel, _, _) = panel_over_trash(MONEY_CURSOR_SPRITES[0]);
        assert_eq!(gold_panel.hovered_label(true), None);

        let (empty_panel, _, _) = panel_over_trash(0);
        assert_eq!(empty_panel.hovered_label(true), None);
    }

    #[test]
    fn shift_click_trash_emits_destroy_action() {
        let (mut panel, x, y) = panel_over_trash(42);
        assert_eq!(
            panel.handle_event(&left_click(x, y, true)),
            EventResponse::Consumed
        );
        let actions = panel.take_actions();
        assert!(matches!(
            actions.as_slice(),
            [WidgetAction::InvAction {
                a: INV_DESTROY_CITEM,
                ..
            }]
        ));
    }

    #[test]
    fn trash_click_without_shift_or_with_gold_does_nothing() {
        let (mut panel, x, y) = panel_over_trash(42);
        assert_eq!(
            panel.handle_event(&left_click(x, y, false)),
            EventResponse::Consumed
        );
        assert!(panel.take_actions().is_empty());

        let (mut gold_panel, x, y) = panel_over_trash(MONEY_CURSOR_SPRITES[6]);
        gold_panel.handle_event(&left_click(x, y, true));
        assert!(gold_panel.take_actions().is_empty());
    }

    #[test]
    fn sort_button_sends_sort_command() {
        let mut panel = InventoryPanel::new(Bounds::new(0, 0, 190, 280), Color::RGBA(0, 0, 0, 180));
        panel.toggle();
        panel.update_data(test_data());
        panel.set_position(30, 40);
        let b = *panel.sort_button.bounds();
        panel.handle_event(&left_click(b.x + 1, b.y + 1, false));
        let actions = panel.take_actions();
        assert!(matches!(
            actions.as_slice(),
            [WidgetAction::InvAction { a: INV_SORT, .. }]
        ));
    }
}
