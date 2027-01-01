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

use crate::constants::TARGET_WIDTH_INT;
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

/// Maximum width of the More Info panel so prose lines stay comfortably readable
/// on wider logical resolutions.
const INFO_PANEL_MAX_W: u32 = 340;

/// Width of the More Info panel: fills the space right of the centered form
/// (capped at [`INFO_PANEL_MAX_W`]), leaving an equal gap on both sides.
const INFO_PANEL_W: u32 = {
    let available = (TARGET_WIDTH_INT - PANEL_W) / 2 - 2 * INFO_PANEL_GAP as u32;
    if available < INFO_PANEL_MAX_W {
        available
    } else {
        INFO_PANEL_MAX_W
    }
};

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

/// Shared "Seyan Du'" path description appended to every class's More Info
/// text (see [`wrap_info_text`] for the markup).
macro_rules! seyan_du_info {
    () => {
        "# Seyan Du'\n\
Anyone who has not made the ultimate commitment to their chosen path may choose the way of \
the Seyan Du'. Tied to the elements and spirits in a way the Harakim can never quite \
understand, they fight with the fluid grace of a Warrior and rage of a Forsworn, and are hardy \
like the Faithful. They represent balance in all things, and are perhaps most unique in their \
choice of weapon- each is gifted a sword, infused with the power of their mysterious demi-god \
Ishtar."
    };
}

/// More Info panel text shown when Harakim is selected.
const MORE_INFO_HARAKIM: &str = concat!(
    "## Abilities\n",
    "- Blast: A concussive wave of mental energy to damage enemies.\n",
    "- Magic Shield: A secondary ward of protection, glancing away blows from even the \
deadliest weapons.\n",
    "\n",
    "## Further Grows Into\n",
    "\n",
    "# Elemental Harakim\n",
    "While only interested in the path of the elements and peace, all know a Warlord \
Arch-Harakim is to be feared. The Harakim who ascend are able to raise their skills to levels \
that are only spoken of in legend. The mountains tremble, and oceans call to the Elemental as \
an arbiter of their strength.\n",
    "- Elemental Anguish: Uses the elements to wreak havoc on enemies, changing magic based on \
element.\n",
    "\n",
    "# Spiritwalker Harakim\n",
    "The Spiritwalkers are not necromancers, though it is a common misconception. They allow \
the perception of dark wizards; the truth could not be further- their harmonious alliance \
with the earth results in the ability to draw on spirits, willing to help them in their \
quests. The Spiritwalkers raise fallen Forsworn willing to do their bidding, a fact hidden \
from the Arch-Templar Faithful and celebrated by Forsworn, who relish the chance at fighting \
even beyond death.\n",
    "- Kindred Spirit: Utilize the might of not one terrifying armored ghost, but two- \
leveraging unique powers to destroy your enemies.\n",
    "\n",
    seyan_du_info!()
);

/// More Info panel text shown when Templar is selected.
const MORE_INFO_TEMPLAR: &str = concat!(
    "## Abilities\n",
    "- Weapon Skill: The Templar use a broad variety of weapons, this skill being the primary \
driver for their abilities with a blade.\n",
    "- Surround Hit: Strike at multiple enemies at once through practiced movement over the \
years.\n",
    "\n",
    "## Further Grows Into\n",
    "\n",
    "# Faithful Arch-Templar\n",
    "The Arch-Templar Faithful are descendants of the original mountain clans, who placed their \
faith in the god of thunder and the sky- they don't look to the earth for their power but \
life-giving rains and the lightning of Skua. They can survive even the most desperate of \
situations.\n",
    "- Rains of Renewal: Healing energies course through strained muscles, restoring health at \
the cost of endurance.\n",
    "\n",
    "# Forsworn Arch-Templar\n",
    "The Forsworn are simply that- those who reject and abandon the Skua. The clan swore an \
oath of blood-soaked revenge against the Faithful and Skua after a betrayal. They refuse to \
rely on faith or the elements, and instead channeled their efforts inward. Forsworn are \
capable of pushing themselves beyond the abilities of mortal men, and in the frenzy of battle \
are compared to demi-gods.\n",
    "- Seeing Red: Unstoppable, you plow ahead doing additional damage to enemies, at the risk \
of your own health.\n",
    "\n",
    seyan_du_info!()
);

/// More Info panel text shown when Mercenary is selected.
const MORE_INFO_MERCENARY: &str = concat!(
    "## Abilities\n",
    "- Curse: Weaken your enemies, lowering their capabilities in combat.\n",
    "- Stun: Immobilizes a foe, rendering them harmless... for a time.\n",
    "\n",
    "## Further Grows Into\n",
    "\n",
    "# Sorcerer\n",
    "Having more interest in raw power than study of the earth, sorcerers draw their magic \
from pestilence, disease, and rot. They embrace magics they've learned as a mercenary, to \
manipulate the blood of their enemies to drain them of their strength while restoring \
themselves, and while not as versatile as Spiritwalkers or Elementals have an intense \
strength in their own right.\n",
    "- Parasite: Infests enemies with a magic parasite, siphoning health from victim to \
caster.\n",
    "\n",
    "# Warrior\n",
    "While not as furious as the Forsworn, pious as the Faithful, or mysterious as the Seyan \
Du', the Warrior is a skilled fighter in their own right. Warriors align most strongly with a \
Mercenary lifestyle, masters of twin blades that can leave an enemy bleeding dry before they \
realize they've been wounded. However, only the most ignorant would assume a Warrior \
incapable of taking up a spear and shield as well. Versatile and deadly, underestimating the \
Warrior has sent many to an early grave.\n",
    "- Gunpowder Flash: An improvised explosive slows and weakens nearby enemies, providing a \
window to speed up your attack in the confusion. Also teaches Parry, letting you deflect \
part of incoming blows.\n",
    "\n",
    seyan_du_info!()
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

/// Visual role of one wrapped line in the More Info panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InfoLineKind {
    /// Plain descriptive prose (also used for blank spacer lines).
    Body,
    /// Centered section heading, e.g. "Abilities".
    Section,
    /// Heading naming an advanced class path, e.g. "Elemental Harakim".
    Path,
    /// Bulleted ability description.
    Ability,
}

impl InfoLineKind {
    /// Text tint used when drawing a line of this kind.
    ///
    /// # Returns
    ///
    /// * The color the line is modulated with.
    fn tint(self) -> Color {
        match self {
            InfoLineKind::Body => Color::RGBA(200, 200, 230, 255),
            InfoLineKind::Section => Color::RGBA(235, 195, 95, 255),
            InfoLineKind::Path => Color::RGBA(240, 150, 90, 255),
            InfoLineKind::Ability => Color::RGBA(150, 215, 165, 255),
        }
    }
}

/// One wrapped, styled line of More Info text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InfoLine {
    /// Line text, already wrapped to the text box width.
    text: String,
    /// How the line is styled.
    kind: InfoLineKind,
}

/// Bullet prefix for ability lines; continuation lines are indented to match.
const INFO_BULLET: &str = "- ";

/// Parses and word-wraps More Info markup into styled lines.
///
/// Each `\n`-separated source line is one paragraph. A `## ` prefix marks a
/// section heading, `# ` a class path heading, and `- ` an ability bullet
/// (wrapped with a hanging indent). Empty lines become blank spacer lines;
/// anything else is body text.
///
/// # Arguments
///
/// * `text` - Newline-separated More Info markup.
/// * `max_width` - Maximum pixel width of a line.
///
/// # Returns
///
/// * The wrapped, styled lines, top to bottom.
fn wrap_info_text(text: &str, max_width: u32) -> Vec<InfoLine> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let (kind, body) = if let Some(rest) = para.strip_prefix("## ") {
            (InfoLineKind::Section, rest)
        } else if let Some(rest) = para.strip_prefix("# ") {
            (InfoLineKind::Path, rest)
        } else if let Some(rest) = para.strip_prefix(INFO_BULLET) {
            (InfoLineKind::Ability, rest)
        } else {
            (InfoLineKind::Body, para)
        };
        if body.is_empty() {
            lines.push(InfoLine {
                text: String::new(),
                kind,
            });
            continue;
        }
        if kind == InfoLineKind::Ability {
            let indent = font_cache::text_width(INFO_BULLET);
            let wrapped = font_cache::wrap_lines_bitmap(body, max_width.saturating_sub(indent));
            for (i, line) in wrapped.into_iter().enumerate() {
                let prefix = if i == 0 { INFO_BULLET } else { "  " };
                lines.push(InfoLine {
                    text: format!("{prefix}{line}"),
                    kind,
                });
            }
        } else {
            lines.extend(
                font_cache::wrap_lines_bitmap(body, max_width)
                    .into_iter()
                    .map(|text| InfoLine { text, kind }),
            );
        }
    }
    lines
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
        let panel_x = (crate::constants::logical_width() as i32 - PANEL_W as i32) / 2;
        let panel_y = (crate::constants::logical_height() as i32 - PANEL_H as i32) / 2;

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

    /// Shows or hides the More Info panel. Opening it scrolls it to the top.
    fn toggle_info(&mut self) {
        self.info_visible = !self.info_visible;
        self.info_scroll = 0;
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
    /// * The class-specific, styled More Info lines, wrapped to the text box width.
    fn more_info_lines(&self) -> Vec<InfoLine> {
        let text = match self.selected_class {
            Class::Harakim => MORE_INFO_HARAKIM,
            Class::Templar => MORE_INFO_TEMPLAR,
            _ => MORE_INFO_MERCENARY,
        };
        wrap_info_text(text, INFO_TEXT_W)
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
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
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
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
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
            ctx.canvas.set_blend_mode(BlendMode::BLEND);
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
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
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
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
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
        let text_center_x = text_box.x + (text_box.width as i32 - INFO_SCROLLBAR_W as i32 - 3) / 2;
        for (i, line) in self.more_info_lines().iter().enumerate() {
            let y = view.y() + i as i32 * line_h - self.info_scroll;
            if y + line_h < view.y() || y > view.bottom() {
                continue;
            }
            let (x, style) = match line.kind {
                InfoLineKind::Section => (
                    text_center_x,
                    font_cache::TextStyle::centered().with_tint(line.kind.tint()),
                ),
                kind => (
                    text_box.x + FLAVOR_BOX_PAD,
                    font_cache::TextStyle::tinted(kind.tint()),
                ),
            };
            font_cache::draw_text(ctx.canvas, ctx.gfx, FONT, &line.text, x, y, style)?;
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
    use crate::ui::KeyModifiers;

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
        // The form stays put; the panel fits on screen to its right.
        assert_eq!(form.bounds.x, centered_x);
        let info = form.info_bounds();
        assert!(info.x >= form.bounds.x + form.bounds.width as i32);
        assert!(info.x + info.width as i32 <= TARGET_WIDTH_INT as i32);

        let text_box = form.info_text_box();
        let wheel = |delta| UiEvent::MouseWheel {
            x: text_box.x + 5,
            y: text_box.y + 5,
            delta,
        };
        let max = form.info_max_scroll();
        assert!(max > 0, "More Info text should overflow the box");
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

    #[test]
    fn wrap_info_text_parses_markup_and_indents_bullets() {
        let width = 20 * font_cache::BITMAP_GLYPH_ADVANCE;
        let lines = wrap_info_text(
            "## Abilities\n- Blast: a very long ability description\n\n# Path\nBody",
            width,
        );
        let kinds: Vec<_> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(kinds[0], InfoLineKind::Section);
        assert_eq!(lines[0].text, "Abilities");
        assert_eq!(lines[1].text, "- Blast: a very long");
        assert!(lines[2].text.starts_with("  "));
        assert!(
            lines[1..]
                .iter()
                .take_while(|l| !l.text.is_empty())
                .all(|l| {
                    l.kind == InfoLineKind::Ability && font_cache::text_width(&l.text) <= width
                })
        );
        let path = lines
            .iter()
            .position(|l| l.kind == InfoLineKind::Path)
            .unwrap();
        assert!(lines[path - 1].text.is_empty());
        assert_eq!(lines[path].text, "Path");
        assert_eq!(lines.last().unwrap().kind, InfoLineKind::Body);
    }

    #[test]
    fn more_info_texts_are_bitmap_font_safe() {
        for text in [MORE_INFO_HARAKIM, MORE_INFO_TEMPLAR, MORE_INFO_MERCENARY] {
            assert!(text.is_ascii(), "bitmap font only renders ASCII");
        }
    }
}
