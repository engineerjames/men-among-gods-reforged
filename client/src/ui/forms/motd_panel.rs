//! Title-screen "Message of the Day" panel.
//!
//! Renders the markup served by the API's `/world/motd` route (parsed by
//! [`mag_core::motd::parse`]) in a scrollable box beside the login form. The
//! bitmap font is monospace and has no bold glyphs, so bold runs are drawn
//! twice with a 1px offset and, when uncolored, tinted like the Journal.

use sdl2::pixels::Color;
use sdl2::render::BlendMode;

use mag_core::motd::{self, MotdLineKind};

use crate::constants::TARGET_WIDTH_INT;
use crate::font_cache;
use crate::ui::RenderContext;
use crate::ui::widget::{Bounds, UiEvent};

/// Bitmap font index used for the panel title (matches the login form).
const FONT: usize = 1;

/// Bitmap font used for MOTD body text; white so markup colours render exactly.
const TEXT_FONT: usize = font_cache::BITMAP_FONT_WHITE;

/// Horizontal gap between the anchor (login form) and the panel, and between
/// the panel and the screen edge.
const PANEL_GAP: i32 = 10;

/// Inset of the text box from the panel edges.
const BOX_PAD: i32 = 12;

/// Offset from the panel top to its text box (leaves room for the title).
const BOX_TOP: i32 = 30;

/// Padding between the text box border and the text.
const TEXT_PAD: i32 = 6;

/// Width of the scrollbar track.
const SCROLLBAR_W: u32 = 4;

/// Gap between the scrollbar and the text box's right border.
const SCROLLBAR_MARGIN: i32 = 3;

/// Height of one text row in pixels.
const LINE_H: i32 = font_cache::BITMAP_GLYPH_H as i32;

/// Pixels scrolled per mouse-wheel notch.
const SCROLL_STEP_PX: i32 = 3 * LINE_H;

/// Marker drawn before the first row of a bullet item.
const BULLET_MARKER: &str = "- ";

/// Character cells a bullet item is indented by (marker width).
const BULLET_INDENT_CHARS: usize = BULLET_MARKER.len();

/// Default body text tint (matches the character-creation More Info panel).
const BODY_TINT: Color = Color::RGBA(200, 200, 230, 255);

/// Tint for `# ` headings.
const HEADING_TINT: Color = Color::RGBA(235, 195, 95, 255);

/// Tint for `## ` subheadings.
const SUBHEADING_TINT: Color = Color::RGBA(240, 150, 90, 255);

/// Tint for uncolored `**bold**` runs (matches the Journal's bold tint).
const BOLD_TINT: Color = Color::RGBA(255, 210, 110, 255);

/// Color of `---` horizontal rules.
const RULE_COLOR: Color = Color::RGBA(100, 100, 160, 200);

/// A maximal run of characters sharing one style within a [`Row`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    /// Run text (printable ASCII after parsing; other chars still pass through).
    text: String,
    /// Resolved text tint.
    color: Color,
    /// Whether the run is drawn with the faux-bold double pass.
    bold: bool,
}

/// One wrapped, ready-to-draw row of the MOTD.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    /// Left indent in character cells (used for bullet continuations).
    indent: usize,
    /// Whether the row is centered horizontally (headings).
    centered: bool,
    /// Whether the row is a horizontal rule instead of text.
    rule: bool,
    /// Styled text runs, left to right.
    runs: Vec<Run>,
}

impl Row {
    /// Number of character cells in the row's text.
    ///
    /// # Returns
    ///
    /// * Total characters across all runs.
    fn char_count(&self) -> usize {
        self.runs.iter().map(|r| r.text.chars().count()).sum()
    }
}

/// One character with its resolved style, used while word-wrapping.
#[derive(Clone, Copy, Debug)]
struct Cell {
    /// The character.
    ch: char,
    /// Resolved tint.
    color: Color,
    /// Faux-bold flag.
    bold: bool,
}

/// Removes trailing spaces from a row of cells.
///
/// # Arguments
///
/// * `cells` - Row being built.
fn trim_trailing_spaces(cells: &mut Vec<Cell>) {
    while cells.last().is_some_and(|c| c.ch == ' ') {
        cells.pop();
    }
}

/// Greedy word-wraps styled cells into rows of at most `max` characters.
///
/// Words longer than `max` are hard-broken. Spaces at the start of wrapped
/// continuation rows are dropped and trailing spaces are trimmed.
///
/// # Arguments
///
/// * `cells` - Styled characters of one logical line.
/// * `max` - Maximum characters per row (treated as at least 1).
///
/// # Returns
///
/// * At least one row (empty input yields one empty row).
fn wrap_cells(cells: &[Cell], max: usize) -> Vec<Vec<Cell>> {
    let max = max.max(1);
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut cur: Vec<Cell> = Vec::new();
    let mut i = 0;
    while i < cells.len() {
        let is_space = cells[i].ch == ' ';
        let mut j = i;
        while j < cells.len() && (cells[j].ch == ' ') == is_space {
            j += 1;
        }
        let token = &cells[i..j];
        i = j;

        if is_space {
            if !(cur.is_empty() && !rows.is_empty()) {
                cur.extend_from_slice(token);
            }
            continue;
        }

        let has_text = cur.iter().any(|c| c.ch != ' ');
        if cur.len() + token.len() > max && has_text {
            trim_trailing_spaces(&mut cur);
            rows.push(std::mem::take(&mut cur));
        }
        let mut rest = token;
        while cur.len() + rest.len() > max {
            let room = max.saturating_sub(cur.len());
            if room == 0 {
                if cur.iter().any(|c| c.ch != ' ') {
                    trim_trailing_spaces(&mut cur);
                    rows.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                continue;
            }
            cur.extend_from_slice(&rest[..room]);
            rest = &rest[room..];
            rows.push(std::mem::take(&mut cur));
        }
        cur.extend_from_slice(rest);
    }
    trim_trailing_spaces(&mut cur);
    if !cur.is_empty() || rows.is_empty() {
        rows.push(cur);
    }
    rows
}

/// Groups consecutive same-style cells into [`Run`]s.
///
/// # Arguments
///
/// * `cells` - One wrapped row of styled characters.
///
/// # Returns
///
/// * The row's runs in order.
fn cells_to_runs(cells: &[Cell]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for cell in cells {
        match runs.last_mut() {
            Some(run) if run.color == cell.color && run.bold == cell.bold => run.text.push(cell.ch),
            _ => runs.push(Run {
                text: cell.ch.to_string(),
                color: cell.color,
                bold: cell.bold,
            }),
        }
    }
    runs
}

/// Parses MOTD markup and wraps it into drawable rows.
///
/// # Arguments
///
/// * `markup` - Raw MOTD markup (see [`mag_core::motd`]).
/// * `max_chars` - Text box width in character cells.
///
/// # Returns
///
/// * The wrapped rows; empty when the markup has no content.
fn layout_rows(markup: &str, max_chars: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    for line in motd::parse(markup) {
        let base = match line.kind {
            MotdLineKind::Heading => HEADING_TINT,
            MotdLineKind::Subheading => SUBHEADING_TINT,
            MotdLineKind::Body | MotdLineKind::Bullet | MotdLineKind::Rule => BODY_TINT,
        };
        if line.kind == MotdLineKind::Rule {
            rows.push(Row {
                indent: 0,
                centered: false,
                rule: true,
                runs: Vec::new(),
            });
            continue;
        }

        let cells: Vec<Cell> = line
            .spans
            .iter()
            .flat_map(|span| {
                let color = match span.color {
                    Some([r, g, b]) => Color::RGBA(r, g, b, 255),
                    None if span.bold => BOLD_TINT,
                    None => base,
                };
                span.text.chars().map(move |ch| Cell {
                    ch,
                    color,
                    bold: span.bold,
                })
            })
            .collect();

        let bullet = line.kind == MotdLineKind::Bullet;
        let centered = matches!(line.kind, MotdLineKind::Heading | MotdLineKind::Subheading);
        let width = if bullet {
            max_chars.saturating_sub(BULLET_INDENT_CHARS)
        } else {
            max_chars
        };
        for (i, wrapped) in wrap_cells(&cells, width).iter().enumerate() {
            let mut runs = cells_to_runs(wrapped);
            let mut indent = 0;
            if bullet {
                if i == 0 {
                    runs.insert(
                        0,
                        Run {
                            text: BULLET_MARKER.to_owned(),
                            color: HEADING_TINT,
                            bold: false,
                        },
                    );
                } else {
                    indent = BULLET_INDENT_CHARS;
                }
            }
            rows.push(Row {
                indent,
                centered,
                rule: false,
                runs,
            });
        }
    }
    rows
}

/// Scrollable "Message of the Day" panel drawn beside an anchor box.
pub struct MotdPanel {
    /// Panel rectangle (recomputed by [`MotdPanel::layout`]).
    bounds: Bounds,
    /// Markup the current rows were built from.
    markup: String,
    /// Wrapped rows for the current markup and width.
    rows: Vec<Row>,
    /// Text box width in characters the rows were wrapped to.
    wrap_chars: usize,
    /// Vertical scroll offset in pixels.
    scroll: i32,
}

impl Default for MotdPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl MotdPanel {
    /// Creates an empty (hidden) panel.
    ///
    /// # Returns
    ///
    /// * A panel with no content.
    pub fn new() -> Self {
        Self {
            bounds: Bounds::new(0, 0, 0, 0),
            markup: String::new(),
            rows: Vec::new(),
            wrap_chars: 0,
            scroll: 0,
        }
    }

    /// Whether the panel has content to show.
    ///
    /// # Returns
    ///
    /// * `true` when the MOTD has at least one row.
    pub fn is_visible(&self) -> bool {
        !self.rows.is_empty() && self.bounds.width > 0
    }

    /// The panel rectangle.
    ///
    /// # Returns
    ///
    /// * The bounds set by the last [`MotdPanel::layout`].
    pub fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// Places the panel right of `anchor` (filling the space to the screen
    /// edge) and re-wraps the markup if it or the width changed.
    ///
    /// # Arguments
    ///
    /// * `anchor` - Box the panel sits beside (the login form).
    /// * `markup` - Current MOTD markup.
    pub fn layout(&mut self, anchor: Bounds, markup: &str) {
        let x = anchor.x + anchor.width as i32 + PANEL_GAP;
        let width = (TARGET_WIDTH_INT as i32 - x - PANEL_GAP).max(0) as u32;
        self.bounds = Bounds::new(x, anchor.y, width, anchor.height);

        let wrap_chars = self.text_width() as usize / font_cache::BITMAP_GLYPH_ADVANCE as usize;
        if markup != self.markup || wrap_chars != self.wrap_chars {
            if markup != self.markup {
                self.scroll = 0;
            }
            self.markup = markup.to_owned();
            self.wrap_chars = wrap_chars;
            self.rows = layout_rows(markup, wrap_chars);
        }
        self.scroll = self.scroll.clamp(0, self.max_scroll());
    }

    /// Handles mouse-wheel scrolling over the text box.
    ///
    /// # Arguments
    ///
    /// * `event` - UI event to inspect.
    ///
    /// # Returns
    ///
    /// * `true` if the event scrolled the panel and should not propagate.
    pub fn handle_event(&mut self, event: &UiEvent) -> bool {
        if !self.is_visible() {
            return false;
        }
        match event {
            UiEvent::MouseWheel { x, y, delta } if self.text_box().contains_point(*x, *y) => {
                self.scroll = (self.scroll - delta * SCROLL_STEP_PX).clamp(0, self.max_scroll());
                true
            }
            _ => false,
        }
    }

    /// Bounds of the bordered text box inside the panel.
    ///
    /// # Returns
    ///
    /// * The text box rectangle, inset from the panel bounds.
    fn text_box(&self) -> Bounds {
        Bounds::new(
            self.bounds.x + BOX_PAD,
            self.bounds.y + BOX_TOP,
            self.bounds.width.saturating_sub(2 * BOX_PAD as u32),
            self.bounds
                .height
                .saturating_sub(BOX_TOP as u32 + BOX_PAD as u32),
        )
    }

    /// Width available for text inside the text box (excluding the scrollbar).
    ///
    /// # Returns
    ///
    /// * Text width in pixels.
    fn text_width(&self) -> u32 {
        self.text_box()
            .width
            .saturating_sub(2 * TEXT_PAD as u32 + SCROLLBAR_W + SCROLLBAR_MARGIN as u32)
    }

    /// Height of the clipped text viewport.
    ///
    /// # Returns
    ///
    /// * Viewport height in pixels.
    fn view_height(&self) -> i32 {
        self.text_box().height.saturating_sub(2 * TEXT_PAD as u32) as i32
    }

    /// Maximum scroll offset for the current rows.
    ///
    /// # Returns
    ///
    /// * Pixels the content overflows the viewport by (0 when it fits).
    fn max_scroll(&self) -> i32 {
        (self.rows.len() as i32 * LINE_H - self.view_height()).max(0)
    }

    /// Draws the panel, its clipped text, and a scrollbar when needed.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Render context to draw into.
    ///
    /// # Returns
    ///
    /// * `Err` with the SDL error message if drawing fails.
    pub fn render(&self, ctx: &mut RenderContext<'_, '_>) -> Result<(), String> {
        if !self.is_visible() {
            return Ok(());
        }
        let panel = self.bounds;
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
            "Message of the Day",
            panel.x + panel.width as i32 / 2,
            panel.y + 10,
            font_cache::TextStyle::centered(),
        )?;

        let text_box = self.text_box();
        let box_rect =
            sdl2::rect::Rect::new(text_box.x, text_box.y, text_box.width, text_box.height);
        ctx.canvas.set_draw_color(Color::RGBA(10, 10, 25, 200));
        ctx.canvas.fill_rect(box_rect)?;
        ctx.canvas.set_draw_color(Color::RGBA(80, 80, 120, 180));
        ctx.canvas.draw_rect(box_rect)?;

        let view = sdl2::rect::Rect::new(
            text_box.x + 1,
            text_box.y + TEXT_PAD,
            text_box.width - 2,
            self.view_height() as u32,
        );
        let text_x = text_box.x + TEXT_PAD;
        let text_w = self.text_width() as i32;
        let advance = font_cache::BITMAP_GLYPH_ADVANCE as i32;

        let previous_clip = ctx.canvas.clip_rect();
        ctx.canvas.set_clip_rect(view);
        for (i, row) in self.rows.iter().enumerate() {
            let y = view.y() + i as i32 * LINE_H - self.scroll;
            if y + LINE_H < view.y() || y > view.bottom() {
                continue;
            }
            if row.rule {
                ctx.canvas.set_draw_color(RULE_COLOR);
                ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                    text_x,
                    y + LINE_H / 2,
                    text_w as u32,
                    1,
                ))?;
                continue;
            }
            let mut x = if row.centered {
                text_x + (text_w - row.char_count() as i32 * advance) / 2
            } else {
                text_x + row.indent as i32 * advance
            };
            for run in &row.runs {
                let style = font_cache::TextStyle::tinted(run.color);
                font_cache::draw_text(ctx.canvas, ctx.gfx, TEXT_FONT, &run.text, x, y, style)?;
                if run.bold {
                    font_cache::draw_text(
                        ctx.canvas,
                        ctx.gfx,
                        TEXT_FONT,
                        &run.text,
                        x + 1,
                        y,
                        style,
                    )?;
                }
                x += run.text.chars().count() as i32 * advance;
            }
        }
        ctx.canvas.set_clip_rect(previous_clip);

        let max_scroll = self.max_scroll();
        if max_scroll > 0 {
            let track_h = view.height() as i32;
            let content_h = track_h + max_scroll;
            let knob_h = (track_h * track_h / content_h).max(12);
            let knob_y = view.y() + (track_h - knob_h) * self.scroll / max_scroll;
            let track_x =
                text_box.x + text_box.width as i32 - SCROLLBAR_W as i32 - SCROLLBAR_MARGIN;
            ctx.canvas.set_draw_color(Color::RGBA(40, 40, 70, 200));
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                track_x,
                view.y(),
                SCROLLBAR_W,
                track_h as u32,
            ))?;
            ctx.canvas.set_draw_color(Color::RGBA(140, 140, 200, 220));
            ctx.canvas.fill_rect(sdl2::rect::Rect::new(
                track_x,
                knob_y,
                SCROLLBAR_W,
                knob_h as u32,
            ))?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Concatenated text of a row.
    fn row_text(row: &Row) -> String {
        row.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// Anchor shaped like the centered 350px login form.
    fn login_anchor() -> Bounds {
        Bounds::new(305, 90, 350, 360)
    }

    #[test]
    fn wrap_breaks_on_words_and_respects_width() {
        let rows = layout_rows("the quick brown fox jumps over", 10);
        let texts: Vec<String> = rows.iter().map(row_text).collect();
        assert_eq!(texts, ["the quick", "brown fox", "jumps over"]);
        assert!(rows.iter().all(|r| r.char_count() <= 10));
    }

    #[test]
    fn wrap_hard_breaks_long_words() {
        let rows = layout_rows("abcdefghijklmnop", 6);
        let texts: Vec<String> = rows.iter().map(row_text).collect();
        assert_eq!(texts, ["abcdef", "ghijkl", "mnop"]);
    }

    #[test]
    fn bullets_get_marker_and_hanging_indent() {
        let rows = layout_rows("- one two three four", 10);
        assert_eq!(row_text(&rows[0]), "- one two");
        assert_eq!(rows[0].indent, 0);
        assert!(rows[1..].iter().all(|r| r.indent == BULLET_INDENT_CHARS));
        assert!(rows.iter().all(|r| r.indent + r.char_count() <= 10));
    }

    #[test]
    fn styles_resolve_to_runs() {
        let rows = layout_rows("a **b** {red}c{/} {#010203}**d**{/}", 40);
        let runs = &rows[0].runs;
        let find = |t: &str| runs.iter().find(|r| r.text.contains(t)).unwrap();
        assert_eq!(find("a").color, BODY_TINT);
        assert!(find("b").bold);
        assert_eq!(find("b").color, BOLD_TINT);
        let [r, g, b] = motd::parse_color("red").unwrap();
        assert_eq!(find("c").color, Color::RGBA(r, g, b, 255));
        assert!(!find("c").bold);
        let d = find("d");
        assert!(d.bold);
        assert_eq!(d.color, Color::RGBA(1, 2, 3, 255));
    }

    #[test]
    fn headings_center_and_rules_and_blank_lines_are_rows() {
        let rows = layout_rows("# Title\n\n---\nbody", 20);
        assert!(rows[0].centered);
        assert_eq!(rows[0].runs[0].color, HEADING_TINT);
        assert!(rows[1].runs.is_empty() && !rows[1].rule);
        assert!(rows[2].rule);
        assert_eq!(row_text(&rows[3]), "body");
    }

    #[test]
    fn empty_markup_hides_panel() {
        let mut panel = MotdPanel::new();
        panel.layout(login_anchor(), "");
        assert!(!panel.is_visible());
        panel.layout(login_anchor(), "hello");
        assert!(panel.is_visible());
        assert_eq!(panel.bounds().x, 305 + 350 + PANEL_GAP);
        assert_eq!(
            panel.bounds().x + panel.bounds().width as i32,
            TARGET_WIDTH_INT as i32 - PANEL_GAP
        );
    }

    #[test]
    fn wheel_scroll_clamps_and_resets_on_new_text() {
        let mut panel = MotdPanel::new();
        let long = "line\n".repeat(200);
        panel.layout(login_anchor(), &long);
        let max = panel.max_scroll();
        assert!(max > 0);
        let tb = panel.text_box();
        let wheel = |delta| UiEvent::MouseWheel {
            x: tb.x + 5,
            y: tb.y + 5,
            delta,
        };
        assert!(panel.handle_event(&wheel(-1)));
        assert_eq!(panel.scroll, SCROLL_STEP_PX);
        assert!(panel.handle_event(&wheel(-1000)));
        assert_eq!(panel.scroll, max);
        assert!(panel.handle_event(&wheel(1000)));
        assert_eq!(panel.scroll, 0);

        panel.handle_event(&wheel(-1));
        panel.layout(login_anchor(), "short");
        assert_eq!(panel.scroll, 0);
        assert!(!panel.handle_event(&UiEvent::MouseWheel {
            x: 0,
            y: 0,
            delta: -1
        }));
    }
}
