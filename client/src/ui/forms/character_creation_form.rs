//! Composite character-creation form widget.
//!
//! Contains text inputs for name and description, radio groups for class
//! (race) and sex selection, plus Create, More Info, Random Name, and Back
//! buttons. More Info toggles a scrollable text panel to the right of the
//! form. The owning scene reads pending [`CharacterCreationFormAction`]s via
//! [`CharacterCreationForm::take_actions`].

use std::time::Duration;

use sdl2::keyboard::Keycode;
use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use mag_core::types::{Class, Sex};

use crate::constants::{TARGET_HEIGHT_INT, TARGET_WIDTH_INT};
use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::style::{Background, Border};
use crate::ui::widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget};
use crate::ui::widgets::button::RectButton;
use crate::ui::widgets::radio_group::RadioGroup;
use crate::ui::widgets::text_input::TextInput;

// ---------------------------------------------------------------------------
// Layout constants
// ---------------------------------------------------------------------------

/// Panel dimensions.
const PANEL_W: u32 = 360;
const PANEL_H: u32 = 500;

/// Horizontal padding inside the panel.
const PAD_X: i32 = 20;

/// Width of text input fields.
const INPUT_W: u32 = PANEL_W - (PAD_X as u32) * 2;

/// Width of each class selection column (three columns share INPUT_W).
const CLASS_COL_W: u32 = INPUT_W / 3;

/// Size of the portrait sprite inside each class column.
const CLASS_COL_SPRITE_SIZE: u32 = 64;

/// Total height of each class column: 4px top pad + sprite + 4px gap + label + 4px bottom pad.
const CLASS_COL_H: u32 = 4 + CLASS_COL_SPRITE_SIZE + 4 + 10 + 4;

/// Height of the class description flavor text box shown below the action buttons.
const FLAVOR_BOX_H: u32 = 120;

/// Interior horizontal and vertical padding of the flavor text box.
const FLAVOR_BOX_PAD: i32 = 6;

/// Height of each text input field.
const INPUT_H: u32 = 16;

/// Vertical gap between a label and the control beneath it.
const LABEL_INPUT_GAP: i32 = 2;

/// Vertical gap between field groups.
const FIELD_GAP: i32 = 10;

/// Button height.
const BTN_H: u32 = 22;

/// Gap between buttons.
const BTN_GAP: i32 = 6;

/// Bitmap font index.
const FONT: usize = 1;

/// Width of each of the three Create / More Info / Back buttons.
const ACTION_BTN_W: u32 = (INPUT_W - 2 * BTN_GAP as u32) / 3;

/// Width of the More Info panel shown to the right of the form.
const INFO_PANEL_W: u32 = 300;

/// Horizontal gap between the form and the More Info panel.
const INFO_PANEL_GAP: i32 = 10;

/// Inset of the More Info text box from the info panel edges.
const INFO_PAD: i32 = 12;

/// Offset from the info panel top to its text box (leaves room for the title).
const INFO_BOX_TOP: i32 = 30;

/// Width of the More Info scrollbar track.
const INFO_SCROLLBAR_W: u32 = 4;

/// Pixels scrolled per mouse-wheel notch in the More Info text box.
const INFO_SCROLL_STEP_PX: i32 = 3 * font_cache::BITMAP_GLYPH_H as i32;

/// Placeholder body shared by the per-class More Info texts until real
/// descriptions are written. Paragraphs are separated by blank lines.
// TODO: replace with real class / ability descriptions, then delete this macro.
macro_rules! more_info_placeholder {
    () => {
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut \
labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco \
laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in \
voluptate velit esse cillum dolore eu fugiat nulla pariatur.

Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim \
id est laborum. Sed ut perspiciatis unde omnis iste natus error sit voluptatem accusantium \
doloremque laudantium, totam rem aperiam, eaque ipsa quae ab illo inventore veritatis et quasi \
architecto beatae vitae dicta sunt explicabo.

Nemo enim ipsam voluptatem quia voluptas sit aspernatur aut odit aut fugit, sed quia \
consequuntur magni dolores eos qui ratione voluptatem sequi nesciunt. Neque porro quisquam est, \
qui dolorem ipsum quia dolor sit amet, consectetur, adipisci velit, sed quia non numquam eius \
modi tempora incidunt ut labore et dolore magnam aliquam quaerat voluptatem.

Ut enim ad minima veniam, quis nostrum exercitationem ullam corporis suscipit laboriosam, nisi \
ut aliquid ex ea commodi consequatur. Quis autem vel eum iure reprehenderit qui in ea voluptate \
velit esse quam nihil molestiae consequatur, vel illum qui dolorem eum fugiat quo voluptas \
nulla pariatur.

At vero eos et accusamus et iusto odio dignissimos ducimus qui blanditiis praesentium \
voluptatum deleniti atque corrupti quos dolores et quas molestias excepturi sint occaecati \
cupiditate non provident, similique sunt in culpa qui officia deserunt mollitia animi, id est \
laborum et dolorum fuga.

Et harum quidem rerum facilis est et expedita distinctio. Nam libero tempore, cum soluta nobis \
est eligendi optio cumque nihil impedit quo minus id quod maxime placeat facere possimus, omnis \
voluptas assumenda est, omnis dolor repellendus.

Temporibus autem quibusdam et aut officiis debitis aut rerum necessitatibus saepe eveniet ut et \
voluptates repudiandae sint et molestiae non recusandae. Itaque earum rerum hic tenetur a \
sapiente delectus, ut aut reiciendis voluptatibus maiores alias consequatur aut perferendis \
doloribus asperiores repellat."
    };
}

/// More Info panel text shown when Harakim is selected.
const MORE_INFO_HARAKIM: &str = concat!(
    "Harakim - TBD: detailed ability descriptions will go here.\n\n",
    more_info_placeholder!()
);

/// More Info panel text shown when Templar is selected.
const MORE_INFO_TEMPLAR: &str = concat!(
    "Templar - TBD: detailed ability descriptions will go here.\n\n",
    more_info_placeholder!()
);

/// More Info panel text shown when Mercenary is selected.
const MORE_INFO_MERCENARY: &str = concat!(
    "Mercenary - TBD: detailed ability descriptions will go here.\n\n",
    more_info_placeholder!()
);

/// Flavor text shown when Harakim is selected.
const CLASS_DESC_HARAKIM: &str = "Harakims draw their magical prowess from nature. They can use the elements to create \
brutal attacks or draw spirits from the very earth, creating armored spirits to tirelessly \
fight at their side. Harakims devote their life to the study of the elements and magic \
within them, and as such are pitiful fighters. Fortunately, there is rarely a foe capable \
of placing even a scratch on the Harakim.";

/// Flavor text shown when Templar is selected.
const CLASS_DESC_TEMPLAR: &str = "The Templar are a singular clan from an inaccessible mountainous region, trained as \
children to fight and die for their calling. For centuries they have honed their craft of \
carving through their enemies with massive blades. Templar know only the most rudimentary \
magic, powered not through the earth but faith or frenzy.";

/// Flavor text shown when Mercenary is selected.
const CLASS_DESC_MERCENARY: &str = "The Mercenary is not easily defined - they come from many walks of life, some more \
skilled with spells and poisons, others fighters who've honed their skills not with holy \
vengeance or bloodlust, but deceit and understanding of a quick blade into soft flesh. As \
they grow in experience, they can choose to become more skilled with blades, assassination \
and stealth or choose to forgo elemental magic, and embrace dark arts to spread disease and \
decay.";

// ---------------------------------------------------------------------------
// Layout helpers
// ---------------------------------------------------------------------------

/// Returns the x position of the `index`-th Create / More Info / Back button.
///
/// # Arguments
///
/// * `panel_x` - Left edge of the form panel.
/// * `index` - Button index, left to right (0 = Create, 1 = More Info, 2 = Back).
///
/// # Returns
///
/// * Left edge of the button in logical pixels.
fn action_button_x(panel_x: i32, index: i32) -> i32 {
    let total_w = 3 * ACTION_BTN_W as i32 + 2 * BTN_GAP;
    panel_x + (PANEL_W as i32 - total_w) / 2 + index * (ACTION_BTN_W as i32 + BTN_GAP)
}

/// Word-wraps `text` to `max_width`, keeping blank lines between paragraphs.
///
/// # Arguments
///
/// * `text` - Newline-separated text; empty lines become blank lines.
/// * `max_width` - Maximum pixel width of a line.
///
/// # Returns
///
/// * The wrapped lines, top to bottom.
fn wrap_paragraphs(text: &str, max_width: u32) -> Vec<String> {
    text.split('\n')
        .flat_map(|para| {
            if para.is_empty() {
                vec![String::new()]
            } else {
                font_cache::wrap_lines_bitmap(para, max_width)
            }
        })
        .collect()
}

/// Width available for wrapped text inside the More Info text box.
const INFO_TEXT_W: u32 =
    INFO_PANEL_W - 2 * INFO_PAD as u32 - 2 * FLAVOR_BOX_PAD as u32 - INFO_SCROLLBAR_W;

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// A side-effect produced by the character creation form.
#[derive(Clone, Debug)]
pub enum CharacterCreationFormAction {
    /// User pressed Create (or hit Enter).
    Create {
        /// Character name.
        name: String,
        /// Character description (may be empty).
        description: String,
        /// Selected character class.
        class: Class,
        /// Selected sex.
        sex: Sex,
    },
    /// User pressed the Random Name button.
    RandomName,
    /// User pressed Back.
    Back,
    /// Controller wants to open the on-screen keyboard for a text field.
    /// The `usize` is the text-field index (0 = name, 1 = description).
    OpenKeyboard(usize),
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// The character creation form panel.
pub struct CharacterCreationForm {
    bounds: Bounds,
    /// Character name input.
    name_input: TextInput,
    /// Description input.
    description_input: TextInput,
    /// Currently selected class.
    selected_class: Class,
    /// Precomputed hit-boxes for the three class columns (Harakim, Templar, Mercenary).
    /// Updated each render call so hit-testing matches the rendered layout.
    class_col_bounds: [Bounds; 3],
    /// Body type selection.
    sex_group: RadioGroup<Sex>,
    /// Create character button.
    create_button: RectButton,
    /// Toggles the More Info panel.
    more_info_button: RectButton,
    /// Random name button.
    random_name_button: RectButton,
    /// Back button.
    back_button: RectButton,
    /// Whether the More Info panel is shown to the right of the form.
    info_visible: bool,
    /// Vertical scroll offset of the More Info text, in pixels (0 = top).
    info_scroll: i32,
    /// Index of the currently focused text field (0 = name, 1 = description).
    focused_field: usize,
    /// Pending actions for the scene to drain.
    actions: Vec<CharacterCreationFormAction>,
    /// Whether to show the "Creating..." status.
    show_busy: bool,
    /// Optional error message text.
    error_text: Option<String>,
    /// Controller focus index, if any.
    /// 0=name, 1=description, 2..4=class columns, 5..6=body type options,
    /// 7=random_name, 8=create, 9=more_info, 10=back.
    controller_focused: Option<usize>,
}

impl Default for CharacterCreationForm {
    fn default() -> Self {
        Self::new()
    }
}

impl CharacterCreationForm {
    /// Creates a new character creation form centered on screen.
    ///
    /// # Returns
    ///
    /// A fully-initialised `CharacterCreationForm`.
    pub fn new() -> Self {
        let panel_x = (TARGET_WIDTH_INT as i32 - PANEL_W as i32) / 2;
        let panel_y = (TARGET_HEIGHT_INT as i32 - PANEL_H as i32) / 2;

        let bounds = Bounds::new(panel_x, panel_y, PANEL_W, PANEL_H);

        let border_normal = Color::RGBA(100, 100, 140, 200);
        let border_focused = Color::RGBA(180, 180, 255, 255);

        let btn_bg = Background::SolidColor(Color::RGBA(50, 50, 80, 200));
        let btn_border = Border {
            color: Color::RGBA(120, 120, 180, 200),
            width: 1,
        };

        // --- Name field ---
        let mut cursor_y = panel_y + 30; // title room
        let name_y = cursor_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let name_input = TextInput::new(
            Bounds::new(panel_x + PAD_X, name_y, INPUT_W, INPUT_H),
            "",
            FONT,
            40,
            false,
            border_normal,
            border_focused,
        );

        // Random name button (right-aligned after input)
        let rand_btn_w: u32 = 100;
        let random_name_button = RectButton::new(
            Bounds::new(
                panel_x + PAD_X + INPUT_W as i32 - rand_btn_w as i32,
                name_y + INPUT_H as i32 + 2,
                rand_btn_w,
                BTN_H,
            ),
            btn_bg,
        )
        .with_border(btn_border)
        .with_label("Random name", FONT);

        cursor_y = name_y + INPUT_H as i32 + BTN_H as i32 + 4 + FIELD_GAP;

        // --- Description field ---
        let desc_y = cursor_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let description_input = TextInput::new(
            Bounds::new(panel_x + PAD_X, desc_y, INPUT_W, INPUT_H),
            "",
            FONT,
            200,
            false,
            border_normal,
            border_focused,
        );
        cursor_y = desc_y + INPUT_H as i32 + FIELD_GAP;

        // --- Class columns ---
        // Positions are placeholders; render() writes exact positions each frame.
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let class_col_bounds = [
            Bounds::new(0, 0, CLASS_COL_W, CLASS_COL_H),
            Bounds::new(0, 0, CLASS_COL_W, CLASS_COL_H),
            Bounds::new(0, 0, CLASS_COL_W, CLASS_COL_H),
        ];
        cursor_y += CLASS_COL_H as i32 + FIELD_GAP;

        // --- Sex radio group ---
        let sex_label_y = cursor_y;
        cursor_y = sex_label_y + font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        let sex_group = RadioGroup::horizontal(
            Bounds::new(panel_x + PAD_X, cursor_y, INPUT_W, 20),
            &[(Sex::Male, "Type 1"), (Sex::Female, "Type 2")],
            Sex::Male,
        );
        cursor_y += 20 + FIELD_GAP + 4;

        // --- Create / More Info / Back buttons ---
        let action_button = |i: i32, label: &str| {
            RectButton::new(
                Bounds::new(action_button_x(panel_x, i), cursor_y, ACTION_BTN_W, BTN_H),
                btn_bg,
            )
            .with_border(btn_border)
            .with_label(label, FONT)
        };
        let create_button = action_button(0, "Create");
        let more_info_button = action_button(1, "More Info");
        let back_button = action_button(2, "Back");

        let mut form = Self {
            bounds,
            name_input,
            description_input,
            selected_class: Class::Mercenary,
            class_col_bounds,
            sex_group,
            create_button,
            more_info_button,
            random_name_button,
            back_button,
            info_visible: false,
            info_scroll: 0,
            focused_field: 0,
            actions: Vec::new(),
            show_busy: false,
            error_text: None,
            controller_focused: None,
        };
        form.apply_focus();
        form
    }

    /// Returns the currently selected class.
    ///
    /// # Returns
    ///
    /// * Value returned by `selected_class`.
    pub fn selected_class(&self) -> Class {
        self.selected_class
    }

    /// Returns the currently selected sex.
    ///
    /// # Returns
    ///
    /// * Value returned by `selected_sex`.
    pub fn selected_sex(&self) -> Sex {
        self.sex_group.selected()
    }

    /// Returns a reference to the current name input value.
    ///
    /// # Returns
    ///
    /// * Value returned by `name_input_value`.
    pub fn name_input_value(&self) -> &str {
        self.name_input.value()
    }

    /// Returns a reference to the current description input value.
    ///
    /// # Returns
    ///
    /// * Value returned by `description_input_value`.
    pub fn description_input_value(&self) -> &str {
        self.description_input.value()
    }

    /// Sets the name field value (used by RandomName action handler).
    ///
    /// # Arguments
    ///
    /// * `name` - The name to set.
    pub fn set_name(&mut self, name: &str) {
        self.name_input.set_value(name);
    }

    /// Sets the busy / creating indicator. While busy the form ignores input
    /// and renders its controls dimmed.
    ///
    /// # Arguments
    ///
    /// * `busy` - `true` to show "Creating..." and disable input, `false` to re-enable.
    pub fn set_busy(&mut self, busy: bool) {
        self.show_busy = busy;
        if busy {
            self.error_text = None;
            self.controller_focused = None;
            self.apply_controller_focus();
            self.name_input.set_focused(false);
            self.description_input.set_focused(false);
        } else {
            self.apply_focus();
        }
    }

    /// Sets or clears the error message.
    ///
    /// # Arguments
    ///
    /// * `msg` - Error text, or `None` to clear.
    pub fn set_error(&mut self, msg: Option<String>) {
        self.error_text = msg;
    }

    /// Drains pending [`CharacterCreationFormAction`]s.
    ///
    /// # Returns
    ///
    /// A vector of actions produced since the last call.
    pub fn take_actions(&mut self) -> Vec<CharacterCreationFormAction> {
        std::mem::take(&mut self.actions)
    }

    /// Named clickable regions for the UI automation driver.
    ///
    /// Class column bounds are only valid after the form has rendered once.
    ///
    /// # Returns
    ///
    /// * `(name, bounds)` pairs for every interactive element of the form.
    pub fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        let mut targets = vec![
            ("name", *self.name_input.bounds()),
            ("description", *self.description_input.bounds()),
            ("random_name", *self.random_name_button.bounds()),
            ("class_harakim", self.class_col_bounds[0]),
            ("class_templar", self.class_col_bounds[1]),
            ("class_mercenary", self.class_col_bounds[2]),
            ("create", *self.create_button.bounds()),
            ("more_info", *self.more_info_button.bounds()),
            ("back", *self.back_button.bounds()),
        ];
        if self.info_visible {
            targets.push(("info_text", self.info_text_box()));
        }
        targets
    }

    /// Shows or hides the More Info panel, re-centering the form (plus the
    /// panel, when shown) horizontally. Opening the panel scrolls it to the top.
    fn toggle_info(&mut self) {
        self.info_visible = !self.info_visible;
        self.info_scroll = 0;
        let group_w = if self.info_visible {
            PANEL_W as i32 + INFO_PANEL_GAP + INFO_PANEL_W as i32
        } else {
            PANEL_W as i32
        };
        // Children are re-laid out from `bounds` on the next render.
        self.bounds.x = (TARGET_WIDTH_INT as i32 - group_w) / 2;
    }

    /// Bounds of the More Info panel (only meaningful while it is visible).
    ///
    /// # Returns
    ///
    /// * The panel rectangle directly to the right of the form.
    fn info_bounds(&self) -> Bounds {
        Bounds::new(
            self.bounds.x + self.bounds.width as i32 + INFO_PANEL_GAP,
            self.bounds.y,
            INFO_PANEL_W,
            self.bounds.height,
        )
    }

    /// Bounds of the scrollable text box inside the More Info panel.
    ///
    /// # Returns
    ///
    /// * The text box rectangle, inset from [`Self::info_bounds`].
    fn info_text_box(&self) -> Bounds {
        let panel = self.info_bounds();
        Bounds::new(
            panel.x + INFO_PAD,
            panel.y + INFO_BOX_TOP,
            panel.width - 2 * INFO_PAD as u32,
            panel.height - INFO_BOX_TOP as u32 - INFO_PAD as u32,
        )
    }

    /// Selects `class`, scrolling the More Info text back to the top when the
    /// class actually changes.
    ///
    /// # Arguments
    ///
    /// * `class` - The newly selected class.
    fn select_class(&mut self, class: Class) {
        if class != self.selected_class {
            self.selected_class = class;
            self.info_scroll = 0;
        }
    }

    /// Wrapped More Info text for the currently selected class.
    ///
    /// # Returns
    ///
    /// * The class-specific More Info lines, wrapped to the text box width.
    fn more_info_lines(&self) -> Vec<String> {
        let text = match self.selected_class {
            Class::Harakim => MORE_INFO_HARAKIM,
            Class::Templar => MORE_INFO_TEMPLAR,
            _ => MORE_INFO_MERCENARY,
        };
        wrap_paragraphs(text, INFO_TEXT_W)
    }

    /// Maximum scroll offset of the More Info text, in pixels.
    ///
    /// # Returns
    ///
    /// * How far the selected class's text overflows its box (0 when it fits).
    fn info_max_scroll(&self) -> i32 {
        let content_h = self.more_info_lines().len() as i32 * font_cache::BITMAP_GLYPH_H as i32;
        let view_h = self.info_text_box().height as i32 - 2 * FLAVOR_BOX_PAD;
        (content_h - view_h).max(0)
    }

    /// Pushes a Create action with the current field values.
    fn push_create_action(&mut self) {
        self.actions.push(CharacterCreationFormAction::Create {
            name: self.name_input.value().to_owned(),
            description: self.description_input.value().to_owned(),
            class: self.selected_class,
            sex: self.sex_group.selected(),
        });
    }

    /// Advances keyboard focus to the next text field.
    fn cycle_focus_forward(&mut self) {
        self.focused_field = (self.focused_field + 1) % 2;
        self.apply_focus();
    }

    /// Moves keyboard focus to the previous text field.
    fn cycle_focus_backward(&mut self) {
        self.focused_field = if self.focused_field == 0 { 1 } else { 0 };
        self.apply_focus();
    }

    /// Synchronises `set_focused` on all text inputs.
    fn apply_focus(&mut self) {
        self.name_input.set_focused(self.focused_field == 0);
        self.description_input.set_focused(self.focused_field == 1);
    }

    /// Returns the field index (0–1) that contains the given point, if any.
    fn field_index_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.name_input.bounds().contains_point(x, y) {
            Some(0)
        } else if self.description_input.bounds().contains_point(x, y) {
            Some(1)
        } else {
            None
        }
    }

    /// Total number of controller-focusable elements.
    /// 0=name, 1=description, 2..4=class options, 5..6=sex options,
    /// 7=random_name, 8=create, 9=more_info, 10=back.
    const FOCUSABLE_COUNT: usize = 11;

    /// Applies controller focus highlights to the appropriate child widgets.
    fn apply_controller_focus(&mut self) {
        let focused = self.controller_focused;

        // Text inputs (slots 0..1).
        self.name_input.set_hovered(focused == Some(0));
        self.description_input.set_hovered(focused == Some(1));

        // Class columns (slots 2..4) — highlight applied in render() via controller_focused.

        // Body type options (slots 5..6).
        match focused {
            Some(i) if (5..7).contains(&i) => self.sex_group.set_controller_focused(Some(i - 5)),
            _ => self.sex_group.set_controller_focused(None),
        }

        // Buttons.
        self.random_name_button.set_hovered(focused == Some(7));
        self.create_button.set_hovered(focused == Some(8));
        self.more_info_button.set_hovered(focused == Some(9));
        self.back_button.set_hovered(focused == Some(10));
    }

    /// Injects a character into the currently focused text field.
    ///
    /// # Arguments
    ///
    /// * `ch` - The character to inject.
    pub fn inject_char(&mut self, ch: char) {
        match self.focused_field {
            0 => self.name_input.inject_char(ch),
            1 => self.description_input.inject_char(ch),
            _ => {}
        }
    }

    /// Injects a backspace into the currently focused text field.
    pub fn inject_backspace(&mut self) {
        match self.focused_field {
            0 => self.name_input.inject_backspace(),
            1 => self.description_input.inject_backspace(),
            _ => {}
        }
    }

    /// Sets the focused text field by index and opens it for editing.
    ///
    /// # Arguments
    ///
    /// * `field_index` - Text field index (0 = name, 1 = description).
    pub fn set_text_focus(&mut self, field_index: usize) {
        if field_index < 2 {
            self.focused_field = field_index;
            self.apply_focus();
        }
    }
}

impl Widget for CharacterCreationForm {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, _x: i32, _y: i32) {
        // Fixed layout — repositioning not supported.
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        if self.show_busy {
            return EventResponse::Consumed;
        }

        // ── Controller navigation ────────────────────────────────────────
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
                    Some(i @ 0..=1) => {
                        self.focused_field = i;
                        self.apply_focus();
                        self.actions
                            .push(CharacterCreationFormAction::OpenKeyboard(i));
                    }
                    Some(i) if (2..5).contains(&i) => {
                        const CLASS_ORDER: [Class; 3] =
                            [Class::Harakim, Class::Templar, Class::Mercenary];
                        self.select_class(CLASS_ORDER[i - 2]);
                    }
                    Some(i) if (5..7).contains(&i) => self.sex_group.select_by_index(i - 5),
                    Some(7) => self.actions.push(CharacterCreationFormAction::RandomName),
                    Some(8) => self.push_create_action(),
                    Some(9) => self.toggle_info(),
                    Some(10) => self.actions.push(CharacterCreationFormAction::Back),
                    _ => {}
                }
                return EventResponse::Consumed;
            }
            UiEvent::MouseMove { .. } if self.controller_focused.is_some() => {
                self.controller_focused = None;
                self.apply_controller_focus();
            }
            _ => {}
        }

        // More Info panel: wheel scrolls its text; clicks inside are swallowed.
        if self.info_visible {
            match event {
                UiEvent::MouseWheel { x, y, delta }
                    if self.info_text_box().contains_point(*x, *y) =>
                {
                    self.info_scroll = (self.info_scroll - delta * INFO_SCROLL_STEP_PX)
                        .clamp(0, self.info_max_scroll());
                    return EventResponse::Consumed;
                }
                UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. }
                    if self.info_bounds().contains_point(*x, *y) =>
                {
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        // Tab / Enter key handling.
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
                    self.push_create_action();
                    return EventResponse::Consumed;
                }
                _ => {}
            }
        }

        // Mouse click: detect field focus.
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

        // Class column click handling.
        if let UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            ..
        } = event
        {
            const CLASS_ORDER: [Class; 3] = [Class::Harakim, Class::Templar, Class::Mercenary];
            if let Some(i) = self
                .class_col_bounds
                .iter()
                .position(|b| b.contains_point(*x, *y))
            {
                self.select_class(CLASS_ORDER[i]);
                return EventResponse::Consumed;
            }
        }

        // Forward to body type group.
        if self.sex_group.handle_event(event) == EventResponse::Consumed {
            return EventResponse::Consumed;
        }

        // Forward to buttons.
        if self.create_button.handle_event(event) == EventResponse::Consumed {
            self.push_create_action();
            return EventResponse::Consumed;
        }
        if self.more_info_button.handle_event(event) == EventResponse::Consumed {
            self.toggle_info();
            return EventResponse::Consumed;
        }
        if self.random_name_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(CharacterCreationFormAction::RandomName);
            return EventResponse::Consumed;
        }
        if self.back_button.handle_event(event) == EventResponse::Consumed {
            self.actions.push(CharacterCreationFormAction::Back);
            return EventResponse::Consumed;
        }

        // Forward to text inputs.
        self.name_input.handle_event(event);
        self.description_input.handle_event(event);

        // Consume if inside panel.
        if let UiEvent::MouseClick { x, y, .. } | UiEvent::MouseDown { x, y, .. } = event
            && self.bounds.contains_point(*x, *y)
        {
            return EventResponse::Consumed;
        }

        match event {
            UiEvent::TextInput { .. } | UiEvent::KeyDown { .. } => EventResponse::Consumed,
            _ => EventResponse::Ignored,
        }
    }

    fn update(&mut self, dt: Duration) {
        self.name_input.update(dt);
        self.description_input.update(dt);
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        // Panel background.
        let panel_rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(Color::RGBA(15, 15, 30, 210));
        ctx.canvas.fill_rect(panel_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(100, 100, 160, 200));
        ctx.canvas.draw_rect(panel_rect)?;

        // Title.
        let title = "Create Character";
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
        let controls_top = cursor_y;

        // Name field.
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Name",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        self.name_input
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.name_input.render(ctx)?;

        // Random name button (below name input, right-aligned).
        let rand_btn_y = cursor_y + INPUT_H as i32 + 2;
        let rand_btn_x =
            self.bounds.x + PAD_X + INPUT_W as i32 - self.random_name_button.bounds().width as i32;
        self.random_name_button.set_position(rand_btn_x, rand_btn_y);
        self.random_name_button.render(ctx)?;
        cursor_y = rand_btn_y + BTN_H as i32 + 2 + FIELD_GAP;

        // Description field.
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Description",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        self.description_input
            .set_position(self.bounds.x + PAD_X, cursor_y);
        self.description_input.render(ctx)?;
        cursor_y += INPUT_H as i32 + FIELD_GAP;

        // Class selection — three columns (Harakim | Templar | Mercenary).
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Class",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;

        const CLASS_ORDER: [(Class, &str); 3] = [
            (Class::Harakim, "Harakim"),
            (Class::Templar, "Templar"),
            (Class::Mercenary, "Mercenary"),
        ];
        let class_col_y = cursor_y;
        for (i, (class, name)) in CLASS_ORDER.iter().enumerate() {
            let col_x = self.bounds.x + PAD_X + i as i32 * CLASS_COL_W as i32;
            // Keep bounds in sync for hit-testing.
            self.class_col_bounds[i] = Bounds::new(col_x, class_col_y, CLASS_COL_W, CLASS_COL_H);

            let col_rect = sdl2::rect::Rect::new(col_x, class_col_y, CLASS_COL_W, CLASS_COL_H);
            ctx.canvas.set_blend_mode(BlendMode::Blend);
            ctx.canvas.set_draw_color(Color::RGBA(20, 20, 40, 200));
            ctx.canvas.fill_rect(col_rect)?;

            let border_color = if *class == self.selected_class {
                Color::RGBA(180, 180, 255, 255)
            } else if self.controller_focused == Some(i + 2) {
                Color::RGBA(120, 120, 200, 200)
            } else {
                Color::RGBA(80, 80, 120, 180)
            };
            ctx.canvas.set_draw_color(border_color);
            ctx.canvas.draw_rect(col_rect)?;

            let sprite_id = mag_core::traits::get_sprite_id_for_class_and_sex(
                *class,
                self.sex_group.selected(),
            );
            let sprite_x = col_x + (CLASS_COL_W as i32 - CLASS_COL_SPRITE_SIZE as i32) / 2;
            let sprite_rect = sdl2::rect::Rect::new(
                sprite_x,
                class_col_y + 4,
                CLASS_COL_SPRITE_SIZE,
                CLASS_COL_SPRITE_SIZE,
            );
            let texture = ctx.gfx.get_texture(sprite_id);
            let _ = ctx.canvas.copy(texture, None, sprite_rect);

            let name_y = class_col_y + 4 + CLASS_COL_SPRITE_SIZE as i32 + 4;
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                name,
                col_x + CLASS_COL_W as i32 / 2,
                name_y,
                font_cache::TextStyle::centered(),
            )?;
        }
        cursor_y += CLASS_COL_H as i32 + FIELD_GAP;

        // Body type selection.
        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "Body Type",
            self.bounds.x + PAD_X,
            cursor_y,
            font_cache::TextStyle::PLAIN,
        )?;
        cursor_y += font_cache::BITMAP_GLYPH_H as i32 + LABEL_INPUT_GAP;
        self.sex_group.set_position(self.bounds.x + PAD_X, cursor_y);
        self.sex_group.render(ctx)?;
        cursor_y += 20 + FIELD_GAP + 4;

        // Create / More Info / Back buttons.
        self.create_button
            .set_position(action_button_x(self.bounds.x, 0), cursor_y);
        self.more_info_button
            .set_position(action_button_x(self.bounds.x, 1), cursor_y);
        self.back_button
            .set_position(action_button_x(self.bounds.x, 2), cursor_y);
        self.create_button.render(ctx)?;
        self.more_info_button.render(ctx)?;
        self.back_button.render(ctx)?;
        cursor_y += BTN_H as i32 + 8;

        if self.show_busy {
            ctx.canvas.set_blend_mode(BlendMode::Blend);
            ctx.canvas.set_draw_color(Color::RGBA(15, 15, 30, 170));
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                self.bounds.x + 1,
                controls_top,
                self.bounds.width - 2,
                (cursor_y - controls_top) as u32,
            ))?;
        }

        // Class description flavor text box.
        let flavor_desc = match self.selected_class {
            Class::Harakim => CLASS_DESC_HARAKIM,
            Class::Templar => CLASS_DESC_TEMPLAR,
            _ => CLASS_DESC_MERCENARY,
        };
        let box_x = self.bounds.x + PAD_X;
        let box_rect = sdl2::rect::Rect::new(box_x, cursor_y, INPUT_W, FLAVOR_BOX_H);
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(Color::RGBA(10, 10, 25, 200));
        ctx.canvas.fill_rect(box_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(80, 80, 120, 180));
        ctx.canvas.draw_rect(box_rect)?;
        font_cache::draw_wrapped_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            flavor_desc,
            box_x + FLAVOR_BOX_PAD,
            cursor_y + FLAVOR_BOX_PAD,
            INPUT_W - (FLAVOR_BOX_PAD as u32) * 2,
            font_cache::TextStyle::tinted(Color::RGBA(200, 200, 230, 255)),
        )?;
        cursor_y += FLAVOR_BOX_H as i32 + 4;

        // Status / error labels.
        if self.show_busy {
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                "Creating character...",
                self.bounds.x + PAD_X,
                cursor_y,
                font_cache::TextStyle::tinted(Color::RGB(180, 180, 255)),
            )?;
        }

        if let Some(ref err) = self.error_text {
            // Server-side validation messages can be long, so wrap them inside
            // the panel instead of letting them run past the right edge.
            font_cache::draw_wrapped_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                err,
                self.bounds.x + PAD_X,
                cursor_y,
                INPUT_W,
                font_cache::TextStyle::tinted(Color::RGB(255, 80, 80)),
            )?;
        }

        if self.info_visible {
            self.render_info_panel(ctx)?;
        }

        Ok(())
    }
}

impl CharacterCreationForm {
    /// Draws the More Info panel and its clipped, scrolled text box.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Render context to draw into.
    ///
    /// # Returns
    ///
    /// * `Err` with the SDL error message if drawing fails.
    fn render_info_panel(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        let panel = self.info_bounds();
        let panel_rect = sdl2::rect::Rect::new(panel.x, panel.y, panel.width, panel.height);
        ctx.canvas.set_blend_mode(BlendMode::Blend);
        ctx.canvas.set_draw_color(Color::RGBA(15, 15, 30, 210));
        ctx.canvas.fill_rect(panel_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(100, 100, 160, 200));
        ctx.canvas.draw_rect(panel_rect)?;

        font_cache::draw_text(
            ctx.canvas,
            ctx.gfx,
            FONT,
            "More Info",
            panel.x + panel.width as i32 / 2,
            panel.y + 10,
            font_cache::TextStyle::centered(),
        )?;

        let text_box = self.info_text_box();
        let box_rect =
            sdl2::rect::Rect::new(text_box.x, text_box.y, text_box.width, text_box.height);
        ctx.canvas.set_draw_color(Color::RGBA(10, 10, 25, 200));
        ctx.canvas.fill_rect(box_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(80, 80, 120, 180));
        ctx.canvas.draw_rect(box_rect)?;

        let view = sdl2::rect::Rect::new(
            text_box.x + 1,
            text_box.y + FLAVOR_BOX_PAD,
            text_box.width - 2,
            text_box.height - 2 * FLAVOR_BOX_PAD as u32,
        );
        let max_scroll = self.info_max_scroll();
        self.info_scroll = self.info_scroll.clamp(0, max_scroll);

        let previous_clip = ctx.canvas.clip_rect();
        ctx.canvas.set_clip_rect(view);
        let line_h = font_cache::BITMAP_GLYPH_H as i32;
        let style = font_cache::TextStyle::tinted(Color::RGBA(200, 200, 230, 255));
        for (i, line) in self.more_info_lines().iter().enumerate() {
            let y = view.y() + i as i32 * line_h - self.info_scroll;
            if y + line_h < view.y() || y > view.bottom() {
                continue;
            }
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                FONT,
                line,
                text_box.x + FLAVOR_BOX_PAD,
                y,
                style,
            )?;
        }
        ctx.canvas.set_clip_rect(previous_clip);

        // Scrollbar knob, sized by the visible fraction of the text.
        if max_scroll > 0 {
            let track_h = view.height() as i32;
            let content_h = track_h + max_scroll;
            let knob_h = (track_h * track_h / content_h).max(12);
            let knob_y = view.y() + (track_h - knob_h) * self.info_scroll / max_scroll;
            let track_x = text_box.x + text_box.width as i32 - INFO_SCROLLBAR_W as i32 - 3;
            ctx.canvas.set_draw_color(Color::RGBA(40, 40, 70, 200));
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                track_x,
                view.y(),
                INFO_SCROLLBAR_W,
                track_h as u32,
            ))?;
            ctx.canvas.set_draw_color(Color::RGBA(140, 140, 200, 220));
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                track_x,
                knob_y,
                INFO_SCROLLBAR_W,
                knob_h as u32,
            ))?;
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
    use crate::ui::widget::KeyModifiers;

    fn make_form() -> CharacterCreationForm {
        CharacterCreationForm::new()
    }

    #[test]
    fn default_selections() {
        let form = make_form();
        assert_eq!(form.selected_class(), Class::Mercenary);
        assert_eq!(form.selected_sex(), Sex::Male);
    }

    #[test]
    fn set_name_updates_value() {
        let mut form = make_form();
        form.set_name("Tester");
        assert_eq!(form.name_input.value(), "Tester");
    }

    #[test]
    fn tab_cycles_focus() {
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
    fn shift_tab_cycles_backward() {
        let mut form = make_form();
        assert_eq!(form.focused_field, 0);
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
    fn enter_pushes_create_action() {
        let mut form = make_form();
        form.set_name("Hero");
        form.handle_event(&UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        });
        let actions = form.take_actions();
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            CharacterCreationFormAction::Create { name, .. } => {
                assert_eq!(name, "Hero");
            }
            _ => panic!("Expected Create action"),
        }
    }

    #[test]
    fn set_busy_clears_error() {
        let mut form = make_form();
        form.set_error(Some("fail".into()));
        assert!(form.error_text.is_some());
        form.set_busy(true);
        assert!(form.error_text.is_none());
    }

    #[test]
    fn busy_form_ignores_input_until_cleared() {
        let mut form = make_form();
        form.set_name("Hero");
        form.set_busy(true);
        let enter = UiEvent::KeyDown {
            keycode: Keycode::Return,
            modifiers: KeyModifiers::default(),
        };
        form.handle_event(&enter);
        form.handle_event(&UiEvent::NavNext);
        assert!(form.take_actions().is_empty());
        assert!(form.controller_focused.is_none());

        form.set_busy(false);
        form.handle_event(&enter);
        assert_eq!(form.take_actions().len(), 1);
    }

    #[test]
    fn more_info_toggles_panel_and_wheel_scroll_is_clamped() {
        let mut form = make_form();
        let centered_x = form.bounds.x;
        let btn = *form.more_info_button.bounds();
        let click = UiEvent::MouseClick {
            x: btn.x + 1,
            y: btn.y + 1,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        };
        form.handle_event(&click);
        assert!(form.info_visible);
        assert!(form.take_actions().is_empty());
        // Form + info panel are centered as a group, so the form shifts left
        // and the panel stays on screen.
        assert!(form.bounds.x < centered_x);
        let info = form.info_bounds();
        assert!(info.x + info.width as i32 <= TARGET_WIDTH_INT as i32);

        let text_box = form.info_text_box();
        let wheel = |delta| UiEvent::MouseWheel {
            x: text_box.x + 5,
            y: text_box.y + 5,
            delta,
        };
        let max = form.info_max_scroll();
        assert!(max > 0, "placeholder text should overflow the box");
        form.handle_event(&wheel(1));
        assert_eq!(form.info_scroll, 0);
        form.handle_event(&wheel(-1));
        assert_eq!(form.info_scroll, INFO_SCROLL_STEP_PX.min(max));
        for _ in 0..1000 {
            form.handle_event(&wheel(-1));
        }
        assert_eq!(form.info_scroll, max);

        // Each class has its own text; switching class scrolls back to the top.
        let mercenary_lines = form.more_info_lines();
        form.select_class(Class::Harakim);
        assert_eq!(form.info_scroll, 0);
        assert_ne!(form.more_info_lines(), mercenary_lines);
        form.select_class(Class::Templar);
        assert_ne!(form.more_info_lines(), mercenary_lines);

        // Controller slot 9 is More Info; confirming it closes the panel.
        form.controller_focused = Some(9);
        form.handle_event(&UiEvent::NavConfirm);
        assert!(!form.info_visible);
        assert_eq!(form.bounds.x, centered_x);
    }
}
