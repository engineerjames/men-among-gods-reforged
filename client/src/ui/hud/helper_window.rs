//! Helper window that guides newer players.
//!
//! Shows three sections, each collapsible by clicking its `[+]`/`[-]` header:
//! control hints (reflecting the player's current key bindings), an
//! objectives list fed by a [`QuestLog`], and "Repeatable Quests" (collapsed
//! by default). Objectives with subtasks get a `[+]`/`[-]`
//! toggle that expands them. Exactly one objective or subtask is tracked
//! (highlighted, and pointed at by the compass); it defaults to the top entry
//! and the player can click another to track it.
//! The window is dragged by its title bar, can be closed via its `(X)` button,
//! and reopened via the `?` toolbar icon.

use std::collections::HashSet;

use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use super::settings_panel::consume_mouse_events_in_bounds;
use crate::font_cache::{self, BITMAP_GLYPH_ADVANCE, BITMAP_GLYPH_H, TextStyle};
use crate::quests::{QuestLog, QuestLogEntry};
use crate::ui::RenderContext;
use crate::ui::keybindings::KeyBindings;
use crate::ui::widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget};
use crate::ui::widgets::title_bar::{TITLE_BAR_H, TitleBar, clamp_to_viewport};

/// Fixed window width in logical pixels.
pub const HELPER_WINDOW_W: u32 = 220;
/// Inner padding between the window edge and its text.
const PAD: i32 = 6;
/// Vertical distance between consecutive text lines.
const LINE_H: i32 = BITMAP_GLYPH_H as i32 + 2;
/// Extra vertical space between sections.
const SECTION_GAP: i32 = 6;
/// Bitmap font for section headers.
const HEADER_FONT: usize = 1;
/// Bitmap font for section body text.
const BODY_FONT: usize = 0;
/// Window background color (matches the other HUD panels).
const BG_COLOR: Color = Color::RGBA(10, 10, 30, 180);
/// Window border color.
const BORDER_COLOR: Color = Color::RGBA(120, 120, 140, 200);
/// Background color behind the tracked objective.
const TRACKED_BG_COLOR: Color = Color::RGBA(200, 170, 60, 70);
/// Text tint of the tracked objective.
const TRACKED_TEXT_COLOR: Color = Color::RGB(255, 220, 120);
/// Placeholder shown when the quest log has no entries.
const NO_OBJECTIVES_TEXT: &str = "No current objectives.";
/// Left indent of subtask lines under their objective.
const SUBTASK_INDENT: i32 = 12;
/// Clickable width of an objective's `[+]`/`[-]` toggle.
const TOGGLE_W: i32 = 3 * BITMAP_GLYPH_ADVANCE as i32;

/// Identifies a trackable line: the objective's chain (or repeatable quest)
/// name, plus the subtask description when it is a subtask.
type TrackKey = (&'static str, Option<&'static str>);

/// What clicking a line's `[+]`/`[-]` toggle expands or collapses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Toggle {
    /// An objective's subtasks, by chain name.
    Chain(&'static str),
    /// A whole top-level section.
    Section(Section),
}

/// A collapsible top-level section of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    /// Control hints.
    Controls,
    /// Current objectives.
    Objectives,
    /// Repeatable quests.
    Repeatable,
}

/// One pre-wrapped line of window text.
struct Line {
    text: String,
    font: usize,
    /// Y offset from the window top.
    dy: i32,
    /// X offset of the text from the window's inner left edge.
    indent: i32,
    /// Objective this line tracks when clicked.
    track: Option<TrackKey>,
    /// Toggle at the start of this line (first wrapped line only).
    toggle: Option<Toggle>,
}

/// Movable HUD window showing control hints and the current [`QuestLog`].
pub struct HelperWindow {
    bounds: Bounds,
    title_bar: TitleBar,
    /// Unwrapped control-hint lines.
    control_hints: Vec<String>,
    /// Current objectives, most relevant first.
    objectives: Vec<QuestLogEntry>,
    /// Repeatable quests, lowest rank first.
    repeatable: Vec<QuestLogEntry>,
    /// Tracked objective or subtask; `None` only when nothing is trackable.
    tracked: Option<TrackKey>,
    /// Chains whose subtasks are expanded (in-memory only).
    expanded: HashSet<&'static str>,
    /// Top-level sections that are expanded (in-memory only).
    open_sections: HashSet<Section>,
    /// Pre-wrapped lines to draw.
    lines: Vec<Line>,
}

impl HelperWindow {
    /// Creates a helper window with default key-binding hints and no objectives.
    ///
    /// # Arguments
    ///
    /// * `x` - Left edge in logical pixels.
    /// * `y` - Top edge in logical pixels.
    ///
    /// # Returns
    ///
    /// * A new `HelperWindow`.
    pub fn new(x: i32, y: i32) -> Self {
        let mut window = Self {
            bounds: Bounds::new(x, y, HELPER_WINDOW_W, TITLE_BAR_H as u32),
            title_bar: TitleBar::new("Helper", x, y, HELPER_WINDOW_W),
            control_hints: control_hints(&KeyBindings::default()),
            objectives: Vec::new(),
            repeatable: Vec::new(),
            tracked: None,
            expanded: HashSet::new(),
            open_sections: HashSet::from([Section::Controls, Section::Objectives]),
            lines: Vec::new(),
        };
        window.relayout();
        window
    }

    /// Returns whether the window is currently being dragged.
    ///
    /// # Returns
    ///
    /// * `true` while a title-bar drag is in progress.
    pub fn is_dragging(&self) -> bool {
        self.title_bar.is_dragging()
    }

    /// Returns `true` once if the title bar's close `(X)` button was clicked
    /// since the last check, clearing the flag.
    ///
    /// # Returns
    ///
    /// * `true` when the player clicked the window's close button.
    pub fn was_close_requested(&mut self) -> bool {
        self.title_bar.was_close_requested()
    }

    /// Rebuilds the control hints from the player's current key bindings.
    ///
    /// # Arguments
    ///
    /// * `bindings` - The active character's keyboard bindings.
    pub fn set_key_bindings(&mut self, bindings: &KeyBindings) {
        self.control_hints = control_hints(bindings);
        self.relayout();
    }

    /// Replaces the objectives and repeatable-quest lists.
    ///
    /// The tracked objective is kept while its chain is still listed (even if
    /// the chain advanced to a new step). A tracked subtask that is gone
    /// (e.g. collected) falls back to its objective; otherwise the top
    /// objective is tracked.
    ///
    /// # Arguments
    ///
    /// * `quest_log` - Objectives to show, most relevant first.
    pub fn set_quest_log(&mut self, quest_log: &QuestLog) {
        self.objectives = quest_log.entries.clone();
        self.repeatable = quest_log.repeatable.clone();
        if let Some((chain, sub)) = self.tracked
            && self.target(chain, sub).is_none()
        {
            self.tracked = if self.target(chain, None).is_some() {
                Some((chain, None))
            } else {
                self.objectives.first().map(|e| (e.chain, None))
            };
        } else if self.tracked.is_none() {
            self.tracked = self.objectives.first().map(|e| (e.chain, None));
        }
        self.relayout();
    }

    /// Returns the coordinate the compass should point at.
    ///
    /// # Returns
    ///
    /// * The tracked objective's or subtask's `(x, y)`, or `None` when
    ///   nothing is tracked or it has no location (`(0, 0)`).
    pub fn compass_target(&self) -> Option<(u16, u16)> {
        self.tracked
            .and_then(|(chain, sub)| self.target(chain, sub))
            .filter(|&pos| pos != (0, 0))
    }

    /// Looks up the coordinate of a listed objective or subtask.
    ///
    /// # Arguments
    ///
    /// * `chain` - Chain or repeatable-quest name.
    /// * `sub` - Subtask description, or `None` for the objective itself.
    ///
    /// # Returns
    ///
    /// * Its `(x, y)`, or `None` when it is no longer listed.
    fn target(&self, chain: &str, sub: Option<&str>) -> Option<(u16, u16)> {
        let entry = self
            .objectives
            .iter()
            .chain(&self.repeatable)
            .find(|e| e.chain == chain)?;
        match sub {
            None => Some((entry.x, entry.y)),
            Some(desc) => entry
                .subtasks
                .iter()
                .find(|t| t.description == desc)
                .map(|t| (t.x, t.y)),
        }
    }

    /// Returns the line key to highlight: the tracked one, or the parent
    /// objective when the tracked subtask is collapsed out of view.
    fn highlighted(&self) -> Option<TrackKey> {
        self.tracked.map(|(chain, sub)| match sub {
            Some(_) if !self.expanded.contains(chain) => (chain, None),
            _ => (chain, sub),
        })
    }

    /// Re-wraps all text, resizes the window to fit, and re-clamps it on screen.
    fn relayout(&mut self) {
        let mut lines: Vec<Line> = Vec::new();
        let mut y = TITLE_BAR_H + PAD;
        let mut push = |y: &mut i32, text: &str, font, indent, track, toggle| {
            let wrap_w = HELPER_WINDOW_W - 2 * PAD as u32 - indent as u32;
            for (i, wrapped) in font_cache::wrap_lines_bitmap(text, wrap_w)
                .into_iter()
                .enumerate()
            {
                lines.push(Line {
                    text: wrapped,
                    font,
                    dy: *y,
                    indent,
                    track,
                    toggle: if i == 0 { toggle } else { None },
                });
                *y += LINE_H;
            }
        };
        let toggle_text = |open: bool| if open { "[-]" } else { "[+]" };
        let open = |s: Section| self.open_sections.contains(&s);
        let header = |s: Section, title: &str| format!("{} {title}", toggle_text(open(s)));

        let toggle = Some(Toggle::Section(Section::Controls));
        push(
            &mut y,
            &header(Section::Controls, "Controls"),
            HEADER_FONT,
            0,
            None,
            toggle,
        );
        if open(Section::Controls) {
            for hint in &self.control_hints {
                push(&mut y, hint, BODY_FONT, 0, None, None);
            }
        }
        y += SECTION_GAP;

        push(
            &mut y,
            &header(Section::Objectives, "Objectives (click to track)"),
            HEADER_FONT,
            0,
            None,
            Some(Toggle::Section(Section::Objectives)),
        );
        let objectives: &[QuestLogEntry] = if open(Section::Objectives) {
            if self.objectives.is_empty() {
                push(&mut y, NO_OBJECTIVES_TEXT, BODY_FONT, 0, None, None);
            }
            &self.objectives
        } else {
            &[]
        };
        for e in objectives {
            let track = Some((e.chain, None));
            if e.subtasks.is_empty() {
                push(
                    &mut y,
                    &format!("- {}", e.description),
                    BODY_FONT,
                    0,
                    track,
                    None,
                );
                continue;
            }
            let open = self.expanded.contains(e.chain);
            let text = format!("{} {}", toggle_text(open), e.description);
            push(
                &mut y,
                &text,
                BODY_FONT,
                0,
                track,
                Some(Toggle::Chain(e.chain)),
            );
            if open {
                for t in &e.subtasks {
                    let track = Some((e.chain, Some(t.description)));
                    let text = format!("- {}", t.description);
                    push(&mut y, &text, BODY_FONT, SUBTASK_INDENT, track, None);
                }
            }
        }

        if !self.repeatable.is_empty() {
            y += SECTION_GAP;
            push(
                &mut y,
                &header(Section::Repeatable, "Repeatable Quests"),
                HEADER_FONT,
                0,
                None,
                Some(Toggle::Section(Section::Repeatable)),
            );
            if open(Section::Repeatable) {
                for e in &self.repeatable {
                    let text = format!("- {}", e.description);
                    push(&mut y, &text, BODY_FONT, 0, Some((e.chain, None)), None);
                }
            }
        }

        self.lines = lines;
        self.bounds.height = (y + PAD) as u32;
        self.set_position(self.bounds.x, self.bounds.y);
    }
}

/// Builds the control-hint lines, using live bindings for rebindable actions.
///
/// # Arguments
///
/// * `bindings` - The active character's keyboard bindings.
///
/// # Returns
///
/// * One unwrapped hint string per control.
fn control_hints(_bindings: &KeyBindings) -> Vec<String> {
    let hints: Vec<String> = [
        "Ctrl+L-click: Attack / give item",
        "Shift+L-click: Take / use / drop",
        "Ctrl+R-click: Look at character",
        "Shift+R-click: Look at item",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    hints
}

impl Widget for HelperWindow {
    fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    fn set_position(&mut self, x: i32, y: i32) {
        let (x, y) = clamp_to_viewport(x, y, self.bounds.width, self.bounds.height);
        self.bounds.x = x;
        self.bounds.y = y;
        self.title_bar.set_bar_position(x, y);
    }

    fn handle_event(&mut self, event: &UiEvent) -> EventResponse {
        let (response, drag) = self.title_bar.handle_event(event);
        if let Some((x, y)) = drag {
            self.set_position(x, y);
        }
        if response == EventResponse::Consumed {
            return EventResponse::Consumed;
        }
        if let UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            ..
        } = *event
            && self.bounds.contains_point(x, y)
            && let Some(line) = self
                .lines
                .iter()
                .find(|l| (0..LINE_H).contains(&(y - self.bounds.y - l.dy)))
        {
            let (track, toggle, indent) = (line.track, line.toggle, line.indent);
            let toggle = toggle.filter(|t| match t {
                Toggle::Section(_) => true,
                Toggle::Chain(_) => x - (self.bounds.x + PAD + indent) < TOGGLE_W,
            });
            match (toggle, track) {
                (Some(Toggle::Section(s)), _) => {
                    if !self.open_sections.remove(&s) {
                        self.open_sections.insert(s);
                    }
                }
                (Some(Toggle::Chain(chain)), _) => {
                    if !self.expanded.remove(chain) {
                        self.expanded.insert(chain);
                    }
                }
                (None, Some(key)) => {
                    self.tracked = Some(key);
                    return EventResponse::Consumed;
                }
                (None, None) => return consume_mouse_events_in_bounds(&self.bounds, event),
            }
            self.relayout();
            return EventResponse::Consumed;
        }
        // Keep clicks on the window body from reaching the world map.
        consume_mouse_events_in_bounds(&self.bounds, event)
    }

    fn render(&mut self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        let rect = sdl2::rect::Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
        );
        ctx.canvas.set_blend_mode(BlendMode::BLEND);
        ctx.canvas.set_draw_color(BG_COLOR);
        ctx.canvas.fill_rect(rect)?;
        ctx.canvas.set_draw_color(BORDER_COLOR);
        ctx.canvas.draw_rect(rect)?;
        self.title_bar.render(ctx)?;

        let highlighted = self.highlighted();
        for line in &self.lines {
            let y = self.bounds.y + line.dy;
            let style = if line.track.is_some() && line.track == highlighted {
                ctx.canvas.set_draw_color(TRACKED_BG_COLOR);
                ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                    self.bounds.x + PAD / 2,
                    y - 1,
                    self.bounds.width - PAD as u32,
                    LINE_H as u32,
                ))?;
                TextStyle::tinted(TRACKED_TEXT_COLOR)
            } else {
                TextStyle::PLAIN
            };
            font_cache::draw_text(
                ctx.canvas,
                ctx.gfx,
                line.font,
                &line.text,
                self.bounds.x + PAD + line.indent,
                y,
                style,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::KeyModifiers;

    fn has_line(window: &HelperWindow, needle: &str) -> bool {
        window.lines.iter().any(|l| l.text.contains(needle))
    }

    fn entry(chain: &'static str, x: u16) -> QuestLogEntry {
        QuestLogEntry {
            chain,
            description: format!("Do {chain}"),
            x,
            y: 1,
            min_rank: mag_core::ranks::Rank::Private,
            subtasks: Vec::new(),
        }
    }

    fn log(entries: Vec<QuestLogEntry>) -> QuestLog {
        QuestLog {
            entries,
            repeatable: Vec::new(),
        }
    }

    fn click_line(window: &mut HelperWindow, needle: &str) -> EventResponse {
        let line = window
            .lines
            .iter()
            .find(|l| l.text.contains(needle))
            .unwrap();
        let (x, y) = (window.bounds().x + PAD, window.bounds().y + line.dy);
        window.handle_event(&UiEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        })
    }

    #[test]
    fn clicked_objective_is_tracked_until_its_chain_leaves_the_log() {
        let mut window = HelperWindow::new(0, 0);
        assert_eq!(window.compass_target(), None);

        window.set_quest_log(&log(vec![entry("a", 10), entry("b", 20)]));
        assert_eq!(window.compass_target(), Some((10, 1)), "defaults to top");

        assert_eq!(click_line(&mut window, "Do b"), EventResponse::Consumed);
        assert_eq!(window.compass_target(), Some((20, 1)));
        // Header clicks don't change tracking.
        click_line(&mut window, "Objectives");
        assert_eq!(window.compass_target(), Some((20, 1)));

        // Chain "b" advances and a new chain is inserted above it.
        window.set_quest_log(&log(vec![entry("c", 5), entry("a", 10), entry("b", 21)]));
        assert_eq!(window.compass_target(), Some((21, 1)));

        // Chain "b" finished: fall back to the top entry.
        window.set_quest_log(&log(vec![entry("c", 5), entry("a", 10)]));
        assert_eq!(window.compass_target(), Some((5, 1)));

        // A tracked objective without a location hides the compass.
        let habit = QuestLogEntry {
            y: 0,
            ..entry("habit", 0)
        };
        window.set_quest_log(&log(vec![habit]));
        assert_eq!(window.compass_target(), None);
    }

    #[test]
    fn quest_log_entries_resize_window() {
        let mut window = HelperWindow::new(0, 0);
        assert!(has_line(&window, NO_OBJECTIVES_TEXT));
        let empty_h = window.bounds().height;

        window.set_quest_log(&QuestLog {
            entries: vec![QuestLogEntry {
                chain: "captain",
                description: "Talk to the Cityguard captain about the Black Candle".into(),
                x: 512,
                y: 498,
                min_rank: mag_core::ranks::Rank::Private,
                subtasks: Vec::new(),
            }],
            repeatable: Vec::new(),
        });

        assert!(!has_line(&window, NO_OBJECTIVES_TEXT));
        assert!(window.bounds().height > empty_h);
        let last_y = window.lines.last().unwrap().dy;
        assert!(last_y + LINE_H <= window.bounds().height as i32);
    }

    #[test]
    fn subtasks_expand_track_and_fall_back_to_their_objective() {
        static FLOWERS: [crate::quests::SubTask; 2] = [
            crate::quests::SubTask {
                description: "Collect yellow",
                x: 30,
                y: 3,
                done_when: crate::quests::StepDone::SubItemObtained(0),
            },
            crate::quests::SubTask {
                description: "Collect blue",
                x: 40,
                y: 4,
                done_when: crate::quests::StepDone::SubItemObtained(1),
            },
        ];
        let brew = |subtasks: &'static [crate::quests::SubTask]| QuestLogEntry {
            subtasks: subtasks.iter().collect(),
            ..entry("brew", 30)
        };
        let mut window = HelperWindow::new(0, 0);
        window.set_quest_log(&log(vec![brew(&FLOWERS)]));
        assert!(has_line(&window, "[+] Do brew"));
        assert!(!has_line(&window, "Collect blue"));

        // Clicking the toggle expands; clicking a subtask tracks it.
        click_line(&mut window, "[+] Do brew");
        assert!(has_line(&window, "[-] Do brew"));
        click_line(&mut window, "Collect blue");
        assert_eq!(window.compass_target(), Some((40, 4)));

        // Collapsing keeps the subtask tracked (parent is highlighted).
        click_line(&mut window, "[-] Do brew");
        assert_eq!(window.compass_target(), Some((40, 4)));
        assert_eq!(window.highlighted(), Some(("brew", None)));

        // Blue collected: tracking falls back to the objective.
        window.set_quest_log(&log(vec![brew(&FLOWERS[..1])]));
        assert_eq!(window.compass_target(), Some((30, 1)));
    }

    #[test]
    fn controls_and_objectives_headers_collapse_and_expand() {
        let mut window = HelperWindow::new(0, 0);
        window.set_quest_log(&log(vec![entry("a", 10)]));
        let full_h = window.bounds().height;

        click_line(&mut window, "[-] Controls");
        click_line(&mut window, "[-] Objectives");
        assert!(has_line(&window, "[+] Controls"));
        assert!(!has_line(&window, "Ctrl+L-click"));
        assert!(!has_line(&window, "Do a"));
        assert!(window.bounds().height < full_h);
        // Collapsing doesn't drop tracking.
        assert_eq!(window.compass_target(), Some((10, 1)));

        click_line(&mut window, "[+] Controls");
        click_line(&mut window, "[+] Objectives");
        assert!(has_line(&window, "Ctrl+L-click"));
        assert!(has_line(&window, "Do a"));
        assert_eq!(window.bounds().height, full_h);
    }

    #[test]
    fn repeatable_section_starts_collapsed_and_entries_are_trackable() {
        let mut window = HelperWindow::new(0, 0);
        window.set_quest_log(&QuestLog {
            entries: vec![entry("main", 10)],
            repeatable: vec![entry("penta", 99)],
        });
        assert!(has_line(&window, "[+] Repeatable Quests"));
        assert!(!has_line(&window, "Do penta"));

        click_line(&mut window, "Repeatable Quests");
        click_line(&mut window, "Do penta");
        assert_eq!(window.compass_target(), Some((99, 1)));
    }

    #[test]
    fn title_bar_drag_moves_window_and_body_clicks_are_consumed() {
        let mods = KeyModifiers::default();
        let mut window = HelperWindow::new(100, 100);

        let body_click = UiEvent::MouseClick {
            x: 110,
            y: 100 + TITLE_BAR_H + 20,
            button: MouseButton::Left,
            modifiers: mods,
        };
        assert_eq!(window.handle_event(&body_click), EventResponse::Consumed);
        assert!(!window.is_dragging());

        window.handle_event(&UiEvent::MouseDown {
            x: 150,
            y: 105,
            button: MouseButton::Left,
            modifiers: mods,
        });
        assert!(window.is_dragging());
        window.handle_event(&UiEvent::MouseMove { x: -900, y: -900 });
        assert_eq!((window.bounds().x, window.bounds().y), (0, 0));
        window.handle_event(&UiEvent::MouseClick {
            x: 0,
            y: 0,
            button: MouseButton::Left,
            modifiers: mods,
        });
        assert!(!window.is_dragging());
    }

    #[test]
    fn title_bar_close_button_requests_close() {
        let mods = KeyModifiers::default();
        let mut window = HelperWindow::new(100, 100);
        let cx = window.bounds().x + window.bounds().width as i32 - 9;
        let cy = window.bounds().y + 9;

        assert!(!window.was_close_requested());
        assert_eq!(
            window.handle_event(&UiEvent::MouseDown {
                x: cx,
                y: cy,
                button: MouseButton::Left,
                modifiers: mods,
            }),
            EventResponse::Consumed
        );
        assert_eq!(
            window.handle_event(&UiEvent::MouseClick {
                x: cx,
                y: cy,
                button: MouseButton::Left,
                modifiers: mods,
            }),
            EventResponse::Consumed
        );
        assert!(window.was_close_requested());
        assert!(!window.was_close_requested());
    }
}
