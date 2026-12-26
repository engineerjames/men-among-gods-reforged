//! Message-of-the-day (MOTD) key schema and rich-text markup.
//!
//! The MOTD is stored as a plain UTF-8 string under [`MOTD_KEY`]. The API
//! serves it to the client title screen, which renders it with a small,
//! line-oriented markup language shared here so the API, client, and
//! operator tooling agree on the format:
//!
//! | Syntax            | Meaning                                              |
//! |-------------------|------------------------------------------------------|
//! | `# Text`          | Centered heading.                                    |
//! | `## Text`         | Subheading.                                          |
//! | `- Text`/`* Text` | Bullet item (wrapped with a hanging indent).         |
//! | `---`             | Horizontal divider.                                  |
//! | blank line        | Vertical spacer.                                     |
//! | `**bold**`        | Bold (highlighted) text.                             |
//! | `{red}text{/}`    | Colored text; a named color or `{#rrggbb}`.          |
//! | `\*`, `\{`, `\\`  | Escapes a literal `*`, `{`, `}`, or `\`.             |
//!
//! Every other source line is a paragraph that the renderer word-wraps.
//! Inline styles nest (`{red}**hot**{/}`) and end at the end of their line.

/// Valkey key holding the MOTD as a plain UTF-8 string.
pub const MOTD_KEY: &str = "game:motd";

/// Maximum accepted MOTD size in bytes.
pub const MAX_MOTD_BYTES: usize = 8192;

/// An RGB color triple.
pub type Rgb = [u8; 3];

/// JSON body shared by `GET /world/motd`, `GET /admin/text/motd`, and
/// `PUT /admin/text/motd`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MotdPayload {
    /// Raw MOTD markup; empty when no MOTD is set.
    pub motd: String,
}

/// Named colors accepted by `{name}` tags (case-insensitive).
pub const NAMED_COLORS: &[(&str, Rgb)] = &[
    ("white", [255, 255, 255]),
    ("grey", [170, 170, 170]),
    ("gray", [170, 170, 170]),
    ("red", [255, 90, 90]),
    ("green", [110, 220, 110]),
    ("blue", [110, 160, 255]),
    ("yellow", [255, 230, 100]),
    ("gold", [235, 195, 95]),
    ("orange", [240, 150, 90]),
    ("purple", [200, 130, 255]),
    ("cyan", [100, 220, 230]),
    ("pink", [255, 150, 200]),
];

/// Block-level role of one MOTD source line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotdLineKind {
    /// Paragraph text; a line with no spans is a blank spacer.
    Body,
    /// `# ` heading.
    Heading,
    /// `## ` subheading.
    Subheading,
    /// `- ` or `* ` bullet item.
    Bullet,
    /// `---` horizontal divider (has no spans).
    Rule,
}

/// A run of text sharing one inline style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotdSpan {
    /// Literal text of the run (markup removed).
    pub text: String,
    /// Whether the run is inside `**...**`.
    pub bold: bool,
    /// Explicit color from the innermost `{color}` tag, if any.
    pub color: Option<Rgb>,
}

/// One parsed MOTD source line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotdLine {
    /// Block-level role of the line.
    pub kind: MotdLineKind,
    /// Styled inline runs, in order.
    pub spans: Vec<MotdSpan>,
}

/// A markup problem found by [`lint`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotdIssue {
    /// 1-based source line number.
    pub line: usize,
    /// Human-readable description of the problem.
    pub message: String,
}

impl std::fmt::Display for MotdIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Error returned by [`validate`] for MOTDs that must not be stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MotdError {
    /// The MOTD exceeds [`MAX_MOTD_BYTES`].
    TooLong {
        /// Actual size in bytes.
        len: usize,
        /// Maximum accepted size in bytes.
        max: usize,
    },
    /// The MOTD contains a control character other than newline, carriage
    /// return, or tab.
    ControlCharacter {
        /// 1-based line number of the offending character.
        line: usize,
        /// The offending character.
        character: char,
    },
}

impl std::fmt::Display for MotdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong { len, max } => {
                write!(f, "MOTD is {len} bytes; maximum is {max}")
            }
            Self::ControlCharacter { line, character } => {
                write!(
                    f,
                    "line {line}: control character {character:?} is not allowed"
                )
            }
        }
    }
}

impl std::error::Error for MotdError {}

/// Checks the hard limits an MOTD must satisfy before it is stored.
///
/// # Arguments
///
/// * `source` - Raw MOTD markup.
///
/// # Returns
///
/// * `Ok(())` when the MOTD can be stored.
/// * `Err(MotdError)` describing the first violated limit.
pub fn validate(source: &str) -> Result<(), MotdError> {
    if source.len() > MAX_MOTD_BYTES {
        return Err(MotdError::TooLong {
            len: source.len(),
            max: MAX_MOTD_BYTES,
        });
    }
    for (idx, line) in source.split('\n').enumerate() {
        if let Some(character) = line
            .chars()
            .find(|c| c.is_control() && !matches!(c, '\r' | '\t'))
        {
            return Err(MotdError::ControlCharacter {
                line: idx + 1,
                character,
            });
        }
    }
    Ok(())
}

/// Resolves a color tag body (`red`, `#ff8800`) to an RGB triple.
///
/// # Arguments
///
/// * `tag` - Text between `{` and `}`.
///
/// # Returns
///
/// * The color, or `None` when the tag is not a known color.
pub fn parse_color(tag: &str) -> Option<Rgb> {
    let tag = tag.trim();
    if let Some(hex) = tag.strip_prefix('#') {
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return Some([channel(0)?, channel(2)?, channel(4)?]);
    }
    NAMED_COLORS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(tag))
        .map(|(_, rgb)| *rgb)
}

/// Parses MOTD markup into styled lines.
///
/// Parsing is lenient and never fails: malformed markup is rendered as
/// literal text. Use [`lint`] to report such problems to authors.
///
/// # Arguments
///
/// * `source` - Raw MOTD markup.
///
/// # Returns
///
/// * One [`MotdLine`] per source line. Trailing blank lines are dropped.
pub fn parse(source: &str) -> Vec<MotdLine> {
    parse_with_issues(source, &mut Vec::new())
}

/// Reports markup problems that would render differently than intended.
///
/// Flags unknown color tags, stray `{/}` closers, unclosed `**`, and
/// characters the client's bitmap font cannot draw (non-ASCII).
///
/// # Arguments
///
/// * `source` - Raw MOTD markup.
///
/// # Returns
///
/// * The issues found, in source order; empty when the markup is clean.
pub fn lint(source: &str) -> Vec<MotdIssue> {
    let mut issues = Vec::new();
    parse_with_issues(source, &mut issues);
    issues
}

/// Shared implementation of [`parse`] and [`lint`].
///
/// # Arguments
///
/// * `source` - Raw MOTD markup.
/// * `issues` - Receives markup problems.
///
/// # Returns
///
/// * The parsed lines.
fn parse_with_issues(source: &str, issues: &mut Vec<MotdIssue>) -> Vec<MotdLine> {
    let mut lines: Vec<MotdLine> = source
        .lines()
        .enumerate()
        .map(|(idx, raw)| parse_line(raw, idx + 1, issues))
        .collect();
    while lines
        .last()
        .is_some_and(|l| l.kind == MotdLineKind::Body && l.spans.is_empty())
    {
        lines.pop();
    }
    lines
}

/// Parses one source line into its block kind and inline spans.
///
/// # Arguments
///
/// * `raw` - Source line without its terminator.
/// * `line_no` - 1-based line number for issue reporting.
/// * `issues` - Receives markup problems.
///
/// # Returns
///
/// * The parsed line.
fn parse_line(raw: &str, line_no: usize, issues: &mut Vec<MotdIssue>) -> MotdLine {
    let line = raw.trim_end().replace('\t', "    ");
    let trimmed = line.trim_start();

    if trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-') {
        return MotdLine {
            kind: MotdLineKind::Rule,
            spans: Vec::new(),
        };
    }

    let (kind, body) = if let Some(rest) = trimmed.strip_prefix("## ") {
        (MotdLineKind::Subheading, rest)
    } else if let Some(rest) = trimmed.strip_prefix("# ") {
        (MotdLineKind::Heading, rest)
    } else if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        (MotdLineKind::Bullet, rest)
    } else {
        (MotdLineKind::Body, line.as_str())
    };

    MotdLine {
        kind,
        spans: parse_inline(body.trim(), line_no, issues),
    }
}

/// Splits a line body into styled spans, honoring `**`, `{color}`, `{/}`,
/// and backslash escapes.
///
/// # Arguments
///
/// * `text` - Line body with block markers removed.
/// * `line_no` - 1-based line number for issue reporting.
/// * `issues` - Receives markup problems.
///
/// # Returns
///
/// * The inline spans, in order, with empty runs omitted.
fn parse_inline(text: &str, line_no: usize, issues: &mut Vec<MotdIssue>) -> Vec<MotdSpan> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut colors: Vec<Rgb> = Vec::new();
    let mut issue = |message: String| {
        issues.push(MotdIssue {
            line: line_no,
            message,
        });
    };

    let flush = |buf: &mut String, spans: &mut Vec<MotdSpan>, bold: bool, color: Option<Rgb>| {
        if !buf.is_empty() {
            spans.push(MotdSpan {
                text: std::mem::take(buf),
                bold,
                color,
            });
        }
    };

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if matches!(chars.get(i + 1), Some('\\' | '*' | '{' | '}')) => {
                buf.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '*' if chars.get(i + 1) == Some(&'*') => {
                flush(&mut buf, &mut spans, bold, colors.last().copied());
                bold = !bold;
                i += 2;
                continue;
            }
            '{' => {
                if let Some(len) = chars[i + 1..].iter().position(|&ch| ch == '}') {
                    let tag: String = chars[i + 1..i + 1 + len].iter().collect();
                    if tag.trim() == "/" {
                        flush(&mut buf, &mut spans, bold, colors.last().copied());
                        if colors.pop().is_none() {
                            issue("`{/}` has no matching color tag".to_owned());
                        }
                        i += len + 2;
                        continue;
                    }
                    if let Some(rgb) = parse_color(&tag) {
                        flush(&mut buf, &mut spans, bold, colors.last().copied());
                        colors.push(rgb);
                        i += len + 2;
                        continue;
                    }
                    issue(format!(
                        "unknown color `{{{tag}}}` (use a named color or {{#rrggbb}}; escape a literal brace as \\{{)"
                    ));
                }
            }
            _ => {}
        }
        if !c.is_ascii() {
            issue(format!("character {c:?} cannot be drawn by the game font"));
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut buf, &mut spans, bold, colors.last().copied());
    if bold {
        issue("`**` is never closed on this line".to_owned());
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, bold: bool, color: Option<Rgb>) -> MotdSpan {
        MotdSpan {
            text: text.to_owned(),
            bold,
            color,
        }
    }

    #[test]
    fn empty_input_yields_no_lines() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n  \n").is_empty());
    }

    #[test]
    fn block_kinds_are_detected() {
        let kinds: Vec<MotdLineKind> = parse("# H\n## S\n- a\n* b\n---\n\nplain")
            .into_iter()
            .map(|l| l.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                MotdLineKind::Heading,
                MotdLineKind::Subheading,
                MotdLineKind::Bullet,
                MotdLineKind::Bullet,
                MotdLineKind::Rule,
                MotdLineKind::Body,
                MotdLineKind::Body,
            ]
        );
    }

    #[test]
    fn bold_line_is_not_a_bullet() {
        let lines = parse("**Bold** start");
        assert_eq!(lines[0].kind, MotdLineKind::Body);
        assert_eq!(
            lines[0].spans,
            vec![span("Bold", true, None), span(" start", false, None)]
        );
    }

    #[test]
    fn nested_color_and_bold_spans() {
        let red = parse_color("red");
        let lines = parse("a {red}b **c {#00ff00}d{/} e** f{/} g");
        assert_eq!(
            lines[0].spans,
            vec![
                span("a ", false, None),
                span("b ", false, red),
                span("c ", true, red),
                span("d", true, Some([0, 255, 0])),
                span(" e", true, red),
                span(" f", false, red),
                span(" g", false, None),
            ]
        );
    }

    #[test]
    fn color_after_closed_bold_on_bullet_line() {
        let lines = parse("- **Change 1**: {cyan}text{/}");
        assert_eq!(lines[0].kind, MotdLineKind::Bullet);
        assert_eq!(
            lines[0].spans,
            vec![
                span("Change 1", true, None),
                span(": ", false, None),
                span("text", false, parse_color("cyan")),
            ]
        );
    }

    #[test]
    fn styles_reset_at_end_of_line() {
        let lines = parse("{red}**open\nnext");
        assert_eq!(lines[1].spans, vec![span("next", false, None)]);
    }

    #[test]
    fn escapes_produce_literal_markup() {
        let lines = parse(r"\*\*not bold\*\* \{red} \\");
        assert_eq!(
            lines[0].spans,
            vec![span("**not bold** {red} \\", false, None)]
        );
    }

    #[test]
    fn unknown_color_is_literal_and_linted() {
        let src = "x {nope} y";
        assert_eq!(parse(src)[0].spans, vec![span("x {nope} y", false, None)]);
        let issues = lint(src);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].line, 1);
    }

    #[test]
    fn lint_flags_stray_closer_unclosed_bold_and_non_ascii() {
        let issues = lint("ok\n{/}\n**open\ncaf\u{e9}");
        let lines: Vec<usize> = issues.iter().map(|i| i.line).collect();
        assert_eq!(lines, vec![2, 3, 4]);
        assert!(lint("# Fine\n- {gold}**ok**{/}").is_empty());
    }

    #[test]
    fn parse_color_accepts_names_and_hex() {
        assert_eq!(parse_color("RED"), Some([255, 90, 90]));
        assert_eq!(parse_color("#0a0B0c"), Some([10, 11, 12]));
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("#gg0000"), None);
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn tabs_expand_and_trailing_blank_lines_drop() {
        let lines = parse("a\tb\n\n\n");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans, vec![span("a    b", false, None)]);
    }

    #[test]
    fn validate_enforces_size_and_control_chars() {
        assert!(validate("hello\r\n\tworld").is_ok());
        assert_eq!(
            validate("ok\nbad\u{7}"),
            Err(MotdError::ControlCharacter {
                line: 2,
                character: '\u{7}'
            })
        );
        let big = "a".repeat(MAX_MOTD_BYTES + 1);
        assert!(matches!(validate(&big), Err(MotdError::TooLong { .. })));
        assert!(validate(&"a".repeat(MAX_MOTD_BYTES)).is_ok());
    }
}
