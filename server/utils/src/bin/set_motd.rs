//! `set-motd` — upload the title-screen message of the day from a text file.
//!
//! The file uses the MOTD markup documented in `mag_core::motd` (headings,
//! bullets, rules, `**bold**`, `{color}…{/}`); see
//! `server/utils/scripts/motd_example.txt`. The text is linted locally and
//! then stored through the admin API (`PUT /admin/text/motd`), so clients
//! pick it up on their next title-screen refresh.
//!
//! ```text
//! set-motd motd.txt            # lint, then upload
//! set-motd --check motd.txt    # lint and preview only (no network)
//! set-motd --show              # print the current MOTD markup
//! set-motd --clear             # remove the MOTD (hides the panel)
//! ```

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mag_core::motd::{self, MotdLineKind};
use server_utils::admin_client::AdminClient;

/// Default API base URL used when neither `--api` nor `MAG_API_BASE_URL` is set.
const DEFAULT_API_URL: &str = "https://127.0.0.1:5554";

/// Command-line arguments for `set-motd`.
#[derive(Debug, Parser)]
#[command(
    name = "set-motd",
    version,
    about = "Set the title-screen message of the day from a text file"
)]
struct Cli {
    /// MOTD markup file to upload (`-` reads stdin).
    #[arg(required_unless_present_any = ["show", "clear"], conflicts_with_all = ["show", "clear"])]
    file: Option<PathBuf>,

    /// Lint and preview the file without uploading it.
    #[arg(long)]
    check: bool,

    /// Upload even if the linter reports issues.
    #[arg(long)]
    force: bool,

    /// Print the current MOTD markup and exit.
    #[arg(long, conflicts_with_all = ["clear", "check", "force"])]
    show: bool,

    /// Remove the current MOTD.
    #[arg(long, conflicts_with_all = ["check", "force"])]
    clear: bool,

    /// Base URL for the API service.
    #[arg(long, visible_alias = "admin-api", env = "MAG_API_BASE_URL", default_value = DEFAULT_API_URL)]
    api: String,

    /// Admin bearer token.
    #[arg(
        long,
        visible_alias = "api-token",
        env = "MAG_ADMIN_API_TOKEN",
        hide_env_values = true
    )]
    admin_token: Option<String>,
}

/// Reads the MOTD source from a file or stdin and normalizes it for storage.
///
/// # Arguments
///
/// * `path` - File to read, or `-` for stdin.
///
/// # Returns
///
/// * `Ok(markup)` with normalized text (see [`normalize`]).
/// * `Err(message)` if the input cannot be read.
fn read_source(path: &PathBuf) -> Result<String, String> {
    let raw = if path.as_os_str() == "-" {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        buf
    } else {
        std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?
    };
    Ok(normalize(&raw))
}

/// Normalizes line endings, strips a UTF-8 BOM, and trims trailing whitespace.
///
/// # Arguments
///
/// * `raw` - Text as read from disk.
///
/// # Returns
///
/// * The text that will be stored.
fn normalize(raw: &str) -> String {
    raw.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .trim_end()
        .to_owned()
}

/// Renders parsed markup as plain text for a terminal preview.
///
/// Headings are underlined, bullets keep their marker, and rules become a
/// dashed line. Styling (bold/colors) is dropped.
///
/// # Arguments
///
/// * `markup` - MOTD markup.
///
/// # Returns
///
/// * Plain-text preview, one output line per source line.
fn preview(markup: &str) -> String {
    let mut out = String::new();
    for line in motd::parse(markup) {
        let text: String = line.spans.iter().map(|s| s.text.as_str()).collect();
        match line.kind {
            MotdLineKind::Heading => {
                out.push_str(&format!("{text}\n{}\n", "=".repeat(text.chars().count())));
            }
            MotdLineKind::Subheading => {
                out.push_str(&format!("{text}\n{}\n", "-".repeat(text.chars().count())));
            }
            MotdLineKind::Bullet => out.push_str(&format!("  - {text}\n")),
            MotdLineKind::Rule => out.push_str("----------------------------------------\n"),
            MotdLineKind::Body => out.push_str(&format!("{text}\n")),
        }
    }
    out
}

/// Validates and lints `markup`, printing any problems.
///
/// # Arguments
///
/// * `markup` - Normalized MOTD markup.
/// * `force` - Treat lint issues as warnings instead of errors.
///
/// # Returns
///
/// * `true` if the markup may be uploaded.
fn check_markup(markup: &str, force: bool) -> bool {
    if let Err(err) = motd::validate(markup) {
        eprintln!("error: {err}");
        return false;
    }
    let issues = motd::lint(markup);
    for issue in &issues {
        eprintln!("{}: {issue}", if force { "warning" } else { "error" });
    }
    if !issues.is_empty() && !force {
        eprintln!("{} issue(s) found; fix them or pass --force", issues.len());
        return false;
    }
    true
}

/// Builds the admin client from CLI options.
///
/// # Arguments
///
/// * `cli` - Parsed command-line arguments.
///
/// # Returns
///
/// * `Ok(client)` ready for admin requests.
/// * `Err(message)` if no token is configured or the client cannot be built.
fn admin_client(cli: &Cli) -> Result<AdminClient, String> {
    let token = cli
        .admin_token
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .ok_or("missing admin token: pass --admin-token or set MAG_ADMIN_API_TOKEN")?;
    AdminClient::new(&cli.api, token)
}

/// Runs the selected action.
///
/// # Arguments
///
/// * `cli` - Parsed command-line arguments.
///
/// # Returns
///
/// * `Ok(())` on success, `Err(message)` on failure.
fn run(cli: &Cli) -> Result<(), String> {
    if cli.show {
        let markup = admin_client(cli)?.fetch_motd()?;
        if markup.is_empty() {
            eprintln!("(no message of the day is set)");
        } else {
            println!("{markup}");
        }
        return Ok(());
    }
    if cli.clear {
        admin_client(cli)?.put_motd("")?;
        println!("Message of the day cleared.");
        return Ok(());
    }

    let path = cli.file.as_ref().ok_or("no MOTD file given")?;
    let markup = read_source(path)?;
    if !check_markup(&markup, cli.force) {
        return Err("MOTD not uploaded".to_owned());
    }
    if cli.check {
        print!("{}", preview(&markup));
        eprintln!(
            "OK: {} bytes, {} lines",
            markup.len(),
            markup.lines().count()
        );
        return Ok(());
    }
    let stored = admin_client(cli)?.put_motd(&markup)?;
    println!(
        "Message of the day updated ({} bytes). Running clients show it within ~5 minutes.",
        stored.len()
    );
    Ok(())
}

fn main() -> ExitCode {
    server_utils::load_dotenv();
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("set-motd: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_bom_crlf_and_trailing_space() {
        assert_eq!(normalize("\u{feff}# Hi\r\nbody\r\n\r\n  "), "# Hi\nbody");
    }

    #[test]
    fn preview_drops_styles_and_marks_structure() {
        let out = preview("# News\n- **one** {red}two{/}\n---\nbody");
        assert_eq!(
            out,
            "News\n====\n  - one two\n----------------------------------------\nbody\n"
        );
    }

    #[test]
    fn check_markup_rejects_lint_issues_unless_forced() {
        let bad = "{nocolor}text{/}";
        assert!(!motd::lint(bad).is_empty());
        assert!(!check_markup(bad, false));
        assert!(check_markup(bad, true));
        assert!(check_markup("**fine** {gold}text{/}", false));
    }

    #[test]
    fn check_markup_rejects_invalid_even_when_forced() {
        assert!(!check_markup("bell\u{7}", true));
        assert!(!check_markup(&"x".repeat(motd::MAX_MOTD_BYTES + 1), true));
    }

    #[test]
    fn cli_requires_file_or_action() {
        assert!(Cli::try_parse_from(["set-motd"]).is_err());
        assert!(Cli::try_parse_from(["set-motd", "--show"]).is_ok());
        assert!(Cli::try_parse_from(["set-motd", "--clear"]).is_ok());
        assert!(Cli::try_parse_from(["set-motd", "f.txt", "--show"]).is_err());
        assert!(Cli::try_parse_from(["set-motd", "--check", "f.txt"]).is_ok());
    }
}
