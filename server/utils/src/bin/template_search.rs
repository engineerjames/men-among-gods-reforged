//! `template-search` — quick CLI lookup of item and character template IDs.
//!
//! Loads a `.wsnap` world snapshot (defaults to `server/assets/world_seed.wsnap`)
//! and prints every item template matching the supplied filters, one per line:
//!
//! ```text
//! id   name                          reference                driver flags
//! ```
//!
//! The tool exists so that template IDs referenced from code (e.g. the
//! auto-loot category tables in `core::constants`) can be located and verified
//! against the live world data instead of being guessed.
//!
//! Examples:
//!
//! ```text
//! cargo run -p server-utils --bin template-search -- --name potion
//! cargo run -p server-utils --bin template-search -- --flag IF_MAGIC --flag IF_WEAPON
//! cargo run -p server-utils --bin template-search -- --chars --name ratling
//! cargo run -p server-utils --bin template-search -- --ids 101,102,127
//! cargo run -p server-utils --bin template-search -- --chars --ids 364-374 --clear-worn RHAND
//! ```
//!
//! Character templates can also be edited (`--chars` plus `--clear-worn`,
//! `--set-worn`, `--set-armor-bonus`, `--set-weapon-bonus`, `--clear-future3`). Edits apply to
//! every matched template and are only reported unless `--write` is given. Item templates
//! picked by `--ids` can be edited with `--set-wv`, `--set-min-rank`, `--set-duration`,
//! `--set-max-stack`, `--copy-active-attribs` and `--copy-attrib FROM=TO`.
//!
//! `--ops FILE.yaml` runs a list of operations against one loaded snapshot and
//! saves once at the end (with `--write`). Each operation is a map of the flags
//! above without the leading `--`; lists repeat a flag, `true` sets a switch:
//!
//! ```yaml
//! - ids: 501
//!   set-wv: 2
//! - chars: true
//!   ids: 364-374,1094-1096
//!   set-armor-bonus: 0
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Parser;
use mag_core::constants::{
    ItemFlags, WN_ARMS, WN_BELT, WN_BODY, WN_CLOAK, WN_FEET, WN_HEAD, WN_LEGS, WN_LHAND, WN_LRING,
    WN_NECK, WN_RHAND, WN_RRING,
};
use mag_core::string_operations::c_string_to_str;
use server::valkey::snapshot::WorldSnapshot;

/// Command-line arguments for `template-search`.
#[derive(Debug, Parser)]
#[command(
    name = "template-search",
    about = "Search item/character templates in a world snapshot"
)]
struct Cli {
    /// Path to the `.wsnap` snapshot file.
    #[arg(long, default_value = "server/assets/world_seed.wsnap")]
    snapshot: PathBuf,

    /// Case-insensitive substring matched against name, reference and description.
    #[arg(long)]
    name: Option<String>,

    /// Case-insensitive substring matched against the description only.
    #[arg(long)]
    desc: Option<String>,

    /// Required item flag (repeatable, ANDed). Accepts `IF_MAGIC`, `MAGIC`, or a raw bit index.
    /// Composite names such as `WEAPON` match when any of their bits is set.
    #[arg(long = "flag")]
    flags: Vec<String>,

    /// Only items with a non-zero attribute/skill/hp/end/mana modifier.
    #[arg(long)]
    bonus: bool,

    /// Item flag that must be absent (repeatable).
    #[arg(long = "not-flag")]
    not_flags: Vec<String>,

    /// Required item driver number.
    #[arg(long)]
    driver: Option<u8>,

    /// Required placement bitmask (any bit overlapping).
    #[arg(long)]
    placement: Option<u16>,

    /// Comma-separated template IDs or inclusive ranges (`364-374`) to match.
    #[arg(long, value_delimiter = ',', value_parser = parse_id_range)]
    ids: Vec<(usize, usize)>,

    /// Search character templates instead of item templates.
    #[arg(long)]
    chars: bool,

    /// Only character templates whose spawn point lies in `x1,y1,x2,y2` (inclusive). Requires `--chars`.
    #[arg(long, value_parser = parse_area)]
    area: Option<[i32; 4]>,

    /// Edit: empty this worn slot on matched character templates (repeatable).
    /// Accepts `HEAD NECK BODY ARMS BELT LEGS FEET LHAND RHAND CLOAK LRING RRING` or an index.
    #[arg(long = "clear-worn")]
    clear_worn: Vec<String>,

    /// Edit: set a worn slot on matched character templates to an item template ID
    /// (`SLOT=ID`, e.g. `RHAND=442`; repeatable). Accepts the same slot names/indices as
    /// `--clear-worn`; ID `0` clears the slot.
    #[arg(long = "set-worn")]
    set_worn: Vec<String>,

    /// Edit: copy this worn slot (same names as `--clear-worn`) from `--restore-from` onto
    /// matched character templates (repeatable).
    #[arg(long = "restore-worn", requires = "restore_from")]
    restore_worn: Vec<String>,

    /// Older snapshot to read from for `--restore-worn` / `--restore-points-tot`.
    #[arg(long)]
    restore_from: Option<PathBuf>,

    /// Edit: copy `points_tot` (and therefore rank) from `--restore-from` onto matched
    /// character templates.
    #[arg(long, requires = "restore_from")]
    restore_points_tot: bool,

    /// Edit: set `armor_bonus` on matched character templates.
    #[arg(long)]
    set_armor_bonus: Option<u8>,

    /// Edit: set `weapon_bonus` on matched character templates.
    #[arg(long)]
    set_weapon_bonus: Option<u8>,

    /// Edit: set `points_tot` on matched character templates to the minimum for this rank index
    /// (e.g. 11 = Captain, 12 = Major). Overwritten if the template is later reset from its stats.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..24))]
    set_rank: Option<u8>,

    /// Edit: lower a base attribute to at most `NAME=VALUE` (e.g. `STREN=65`; repeatable).
    /// Names: `BRAVE WILL INT AGIL STREN`. Values already at or below the cap are untouched.
    #[arg(long = "cap-attrib")]
    cap_attrib: Vec<String>,

    /// Edit: lower a base skill to at most `NAME=VALUE` (e.g. `weapon=90`; repeatable).
    /// Name is a skill name/prefix or index. Values already at or below the cap are untouched.
    #[arg(long = "cap-skill")]
    cap_skill: Vec<String>,

    /// Edit: set a skill row to `NAME=BASE/MAX/DIFFICULTY` (e.g. `disarm=1/105/3`; repeatable).
    /// Name is a skill name/prefix or index. Grants the skill natively to the template.
    #[arg(long = "set-skill")]
    set_skill: Vec<String>,

    /// Edit: zero all 12 `future3` scratch slots on matched character templates.
    #[arg(long)]
    clear_future3: bool,

    /// Edit: set the base weapon value (`weapon[0]`) on the item templates picked by `--ids`.
    #[arg(long, value_parser = clap::value_parser!(i8).range(0..))]
    set_wv: Option<i8>,

    /// Edit: set `duration` (in server ticks) on the item templates picked by `--ids`.
    #[arg(long)]
    set_duration: Option<u32>,

    /// Edit: make each non-zero activated attribute modifier (`attrib[n][1]`) the passive one
    /// (`attrib[n][0]`) too, on the item templates picked by `--ids`.
    #[arg(long)]
    copy_active_attribs: bool,

    /// Edit: copy an attribute's modifiers (passive, activated, min) onto another attribute,
    /// as `FROM=TO` (e.g. `WILL=INT`; repeatable), on the item templates picked by `--ids`.
    /// Names: `BRAVE WILL INT AGIL STREN`.
    #[arg(long = "copy-attrib")]
    copy_attrib: Vec<String>,

    /// Edit: set `min_rank` (rank index, e.g. 8 = Sergeant Major) on the item templates picked by `--ids`.
    #[arg(long, value_parser = clap::value_parser!(i8).range(0..24))]
    set_min_rank: Option<i8>,

    /// Edit: set the maximum stack size on the item templates picked by `--ids`
    /// (`0`/`1` = not stackable). Templates that can change after creation are skipped.
    #[arg(long, value_parser = clap::value_parser!(i32).range(0..=mag_core::constants::MAX_ITEM_STACK as i64))]
    set_max_stack: Option<i32>,

    /// Save edits to disk; without it edits are only reported (dry run).
    #[arg(long)]
    write: bool,

    /// Where to save edits with `--write`; defaults to overwriting `--snapshot`.
    #[arg(long)]
    output: Option<PathBuf>,

    /// List items wanted by journal quests and template-only NPC exchanges.
    #[arg(long)]
    quest_items: bool,

    /// Print the full description for each match.
    #[arg(long)]
    verbose: bool,

    /// YAML file of operations to run in order on one loaded snapshot; other
    /// search/edit flags are ignored. `--snapshot`, `--write` and `--output` apply to the batch.
    #[arg(long)]
    ops: Option<PathBuf>,
}

/// Turn one YAML operation (`flag: value` map) into a `template-search` argv.
///
/// # Arguments
///
/// * `op` - Flag names (without `--`) mapped to a scalar, a list (flag repeated), or a bool switch.
///
/// # Returns
///
/// * The argv (program name first), or `Err` for batch-level flags and unsupported values.
fn op_args(op: &BTreeMap<String, serde_yaml::Value>) -> Result<Vec<String>, String> {
    use serde_yaml::Value;
    let mut args = vec!["template-search".to_owned()];
    for (key, value) in op {
        if matches!(key.as_str(), "snapshot" | "write" | "output" | "ops") {
            return Err(format!(
                "{key}: set this on the command line, not per operation"
            ));
        }
        let flag = format!("--{key}");
        let values = match value {
            Value::Sequence(seq) => seq.as_slice(),
            v => std::slice::from_ref(v),
        };
        for v in values {
            match v {
                Value::Bool(true) => args.push(flag.clone()),
                Value::Bool(false) => {}
                Value::String(s) => args.extend([flag.clone(), s.clone()]),
                Value::Number(n) => args.extend([flag.clone(), n.to_string()]),
                other => return Err(format!("{key}: unsupported value {other:?}")),
            }
        }
    }
    Ok(args)
}

/// Parse a single ID (`12`) or inclusive range (`12-20`) into `(lo, hi)`.
///
/// # Arguments
///
/// * `raw` - The user-supplied token.
///
/// # Returns
///
/// * `Ok((lo, hi))` on success, `Err` with a message when malformed or reversed.
fn parse_id_range(raw: &str) -> Result<(usize, usize), String> {
    let num = |s: &str| s.trim().parse::<usize>().map_err(|e| format!("{raw}: {e}"));
    let (lo, hi) = match raw.split_once('-') {
        Some((lo, hi)) => (num(lo)?, num(hi)?),
        None => (num(raw)?, num(raw)?),
    };
    if lo > hi {
        return Err(format!("{raw}: range start exceeds end"));
    }
    Ok((lo, hi))
}

/// Parse `x1,y1,x2,y2` into a rectangle.
///
/// # Arguments
///
/// * `raw` - The user-supplied token.
///
/// # Returns
///
/// * `Ok([x1, y1, x2, y2])` on success, `Err` with a message when malformed or reversed.
fn parse_area(raw: &str) -> Result<[i32; 4], String> {
    let nums: Vec<i32> = raw
        .split(',')
        .map(|s| s.trim().parse::<i32>().map_err(|e| format!("{raw}: {e}")))
        .collect::<Result<_, _>>()?;
    match nums[..] {
        [x1, y1, x2, y2] if x1 <= x2 && y1 <= y2 => Ok([x1, y1, x2, y2]),
        _ => Err(format!(
            "{raw}: expected x1,y1,x2,y2 with x1<=x2 and y1<=y2"
        )),
    }
}

/// Whether `id` passes the `--ids` filter (an empty filter matches everything).
///
/// # Arguments
///
/// * `ranges` - Inclusive `(lo, hi)` ranges from `--ids`.
/// * `id` - Template ID to test.
///
/// # Returns
///
/// * `true` when no ranges were given or `id` falls in one of them.
fn id_selected(ranges: &[(usize, usize)], id: usize) -> bool {
    ranges.is_empty() || ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&id))
}

/// Resolve a worn-slot name (`RHAND`, `WN_RHAND`) or index to a `worn[]` index.
///
/// # Arguments
///
/// * `raw` - Slot name or decimal index.
///
/// # Returns
///
/// * `Some(index)` when recognised and below 20, `None` otherwise.
fn parse_worn_slot(raw: &str) -> Option<usize> {
    let upper = raw.trim().to_ascii_uppercase();
    if let Ok(idx) = upper.parse::<usize>() {
        return (idx < 20).then_some(idx);
    }
    Some(match upper.trim_start_matches("WN_") {
        "HEAD" => WN_HEAD,
        "NECK" => WN_NECK,
        "BODY" => WN_BODY,
        "ARMS" => WN_ARMS,
        "BELT" => WN_BELT,
        "LEGS" => WN_LEGS,
        "FEET" => WN_FEET,
        "LHAND" => WN_LHAND,
        "RHAND" => WN_RHAND,
        "CLOAK" => WN_CLOAK,
        "LRING" => WN_LRING,
        "RRING" => WN_RRING,
        _ => return None,
    })
}

/// Parse a `SLOT=ITEM_ID` worn-slot assignment into its resolved slot index and template ID.
///
/// # Arguments
///
/// * `raw` - The user-supplied `SLOT=ITEM_ID` token (e.g. `RHAND=442`).
///
/// # Returns
///
/// * `Some((slot, item_id))` when the slot resolves and the item ID is a `u32`.
fn parse_worn_assignment(raw: &str) -> Option<(usize, u32)> {
    let (slot, id) = raw.split_once('=')?;
    Some((parse_worn_slot(slot)?, id.trim().parse::<u32>().ok()?))
}

/// Parse a `NAME=VALUE` cap into its resolved slot index and value.
///
/// # Arguments
///
/// * `raw`      - The user-supplied `NAME=VALUE` token.
/// * `is_skill` - Resolve `NAME` as a skill (otherwise as an attribute).
///
/// # Returns
///
/// * `Some((index, cap))` when the name resolves and the value is a `u16`.
fn parse_cap(raw: &str, is_skill: bool) -> Option<(usize, u16)> {
    let (name, value) = raw.split_once('=')?;
    let cap = value.trim().parse::<u16>().ok()?;
    let idx = if is_skill {
        parse_skill(name)?
    } else {
        parse_attrib(name)?
    };
    Some((idx, cap))
}

/// Resolve a skill name/prefix or index to its skill slot.
///
/// # Arguments
///
/// * `name` - Skill name, prefix, or numeric index.
///
/// # Returns
///
/// * `Some(index)` into `skill`, or `None` for an unknown skill.
fn parse_skill(name: &str) -> Option<usize> {
    usize::try_from(mag_core::skills::skill_lookup(name))
        .ok()
        .filter(|&i| i < mag_core::skills::MAX_SKILLS)
}

/// Parse a `NAME=BASE/MAX/DIFFICULTY` skill row.
///
/// # Arguments
///
/// * `raw` - The user-supplied token, e.g. `disarm=1/105/3`.
///
/// # Returns
///
/// * `Some((index, [base, max, difficulty]))` when every part parses.
fn parse_skill_row(raw: &str) -> Option<(usize, [u16; 3])> {
    let (name, value) = raw.split_once('=')?;
    let mut parts = value.split('/').map(|v| v.trim().parse::<u16>().ok());
    let row = [parts.next()??, parts.next()??, parts.next()??];
    if parts.next().is_some() {
        return None;
    }
    Some((parse_skill(name)?, row))
}

/// Resolve an attribute short name to its index.
///
/// # Arguments
///
/// * `name` - One of `BRAVE WILL INT AGIL STREN` (case-insensitive).
///
/// # Returns
///
/// * `Some(index)` into `attrib`, or `None` for an unknown name.
fn parse_attrib(name: &str) -> Option<usize> {
    ["BRAVE", "WILL", "INT", "AGIL", "STREN"]
        .iter()
        .position(|a| a.eq_ignore_ascii_case(name.trim()))
}

/// Apply the `--copy-active-attribs` / `--copy-attrib` edits to one item template.
///
/// The active-to-passive copy runs first, so `--copy-attrib` sees its result.
///
/// # Arguments
///
/// * `item`        - Item template to edit in place.
/// * `copy_active` - Copy each non-zero `attrib[n][1]` into `attrib[n][0]`.
/// * `copies`      - `(from, to)` attribute index pairs whose full modifier triple is copied.
///
/// # Returns
///
/// * `true` if the template changed.
fn apply_attrib_edits(
    item: &mut mag_core::types::Item,
    copy_active: bool,
    copies: &[(usize, usize)],
) -> bool {
    let before = item.attrib;
    if copy_active {
        for m in item.attrib.iter_mut().filter(|m| m[1] != 0) {
            m[0] = m[1];
        }
    }
    for &(from, to) in copies {
        item.attrib[to] = item.attrib[from];
    }
    item.attrib != before
}

/// Resolve a user-supplied flag name or bit index to an [`ItemFlags`] value.
///
/// # Arguments
///
/// * `raw` - Flag name with or without the `IF_` prefix, or a decimal bit index.
///
/// # Returns
///
/// * `Some(flags)` when recognised, `None` otherwise.
fn parse_item_flag(raw: &str) -> Option<ItemFlags> {
    let upper = raw.trim().to_ascii_uppercase();
    if let Ok(bit) = upper.parse::<u32>() {
        return ItemFlags::from_bits(1u64 << bit);
    }
    let name = if upper.starts_with("IF_") {
        upper
    } else {
        format!("IF_{upper}")
    };
    ItemFlags::from_name(&name)
}

/// Render the set flag names of an item as a compact `|`-joined string.
///
/// # Arguments
///
/// * `bits` - Raw item flag bits.
///
/// # Returns
///
/// * A string such as `TAKE|ARMOR|MAGIC`, or `-` when no flags are set.
fn flag_names(bits: u64) -> String {
    let flags = ItemFlags::from_bits_truncate(bits);
    let names: Vec<&str> = flags
        .iter_names()
        .filter(|(name, _)| *name != "IF_WEAPON" && *name != "IF_SELLABLE")
        .map(|(name, _)| name.trim_start_matches("IF_"))
        .collect();
    if names.is_empty() {
        "-".to_owned()
    } else {
        names.join("|")
    }
}

/// Whether an item template carries any stat-modifying bonus.
///
/// # Arguments
///
/// * `item` - Item template to inspect.
///
/// # Returns
///
/// * `true` when any attribute, skill, hp, endurance or mana modifier is non-zero.
fn has_bonus(item: &mag_core::types::Item) -> bool {
    item.attrib.iter().any(|a| a[0] != 0)
        || item.skill.iter().any(|s| s[0] != 0)
        || item.hp[0] != 0
        || item.end[0] != 0
        || item.mana[0] != 0
}

fn main() {
    let cli = Cli::parse();

    let mut snapshot = match WorldSnapshot::from_file(&cli.snapshot) {
        Ok(snapshot) => snapshot,
        Err(err) => {
            eprintln!("failed to load {}: {err}", cli.snapshot.display());
            std::process::exit(1);
        }
    };

    let Some(ops_path) = &cli.ops else {
        if let Some(edited) = run(&cli, &mut snapshot) {
            finish_edits(&snapshot, &cli, edited);
        }
        return;
    };

    let ops: Vec<BTreeMap<String, serde_yaml::Value>> = std::fs::read_to_string(ops_path)
        .map_err(|e| e.to_string())
        .and_then(|text| {
            let mut doc: serde_yaml::Value =
                serde_yaml::from_str(&text).map_err(|e| e.to_string())?;
            doc.apply_merge().map_err(|e| e.to_string())?; // expands `<<: *anchor`
            serde_yaml::from_value(doc).map_err(|e| e.to_string())
        })
        .unwrap_or_else(|err| {
            eprintln!("failed to read {}: {err}", ops_path.display());
            std::process::exit(1);
        });
    // Parse every op up front so a typo in op N aborts before ops 1..N run.
    let op_clis: Vec<(String, Cli)> = ops
        .iter()
        .enumerate()
        .map(|(n, op)| {
            let args = op_args(op).unwrap_or_else(|err| {
                eprintln!("op {}: {err}", n + 1);
                std::process::exit(2);
            });
            let shown = args[1..].join(" ");
            let op_cli = Cli::try_parse_from(&args).unwrap_or_else(|err| {
                eprintln!("op {}: {shown}", n + 1);
                err.exit()
            });
            (shown, op_cli)
        })
        .collect();
    let mut total: Option<usize> = None;
    for (n, (shown, op_cli)) in op_clis.iter().enumerate() {
        println!("== op {}: {shown}", n + 1);
        if let Some(edited) = run(op_cli, &mut snapshot) {
            total = Some(total.unwrap_or(0) + edited);
        }
    }
    if let Some(edited) = total {
        finish_edits(&snapshot, &cli, edited);
    }
}

/// Run one search (and its edits, if any) against an already-loaded snapshot.
///
/// # Arguments
///
/// * `cli`      - Search/edit arguments for this run.
/// * `snapshot` - Snapshot to search and edit in place.
///
/// # Returns
///
/// * `Some(edited)` when edits were requested (count of changed templates), `None` for pure searches.
fn run(cli: &Cli, snapshot: &mut WorldSnapshot) -> Option<usize> {
    let needle = cli.name.as_deref().map(str::to_ascii_lowercase);
    let desc_needle = cli.desc.as_deref().map(str::to_ascii_lowercase);

    let editing = !cli.clear_worn.is_empty()
        || !cli.set_worn.is_empty()
        || !cli.restore_worn.is_empty()
        || cli.restore_points_tot
        || cli.set_armor_bonus.is_some()
        || cli.set_weapon_bonus.is_some()
        || cli.set_rank.is_some()
        || !cli.cap_attrib.is_empty()
        || !cli.cap_skill.is_empty()
        || !cli.set_skill.is_empty()
        || cli.clear_future3;
    // Refuse to edit every template by accident.
    if editing && (!cli.chars || (cli.ids.is_empty() && needle.is_none())) {
        eprintln!("edits require --chars and a selector (--ids or --name)");
        std::process::exit(2);
    }
    let item_editing = cli.set_wv.is_some()
        || cli.set_duration.is_some()
        || cli.set_min_rank.is_some()
        || cli.set_max_stack.is_some()
        || cli.copy_active_attribs
        || !cli.copy_attrib.is_empty();
    if item_editing && (cli.chars || cli.ids.is_empty()) {
        eprintln!(
            "item edits (--set-wv, --set-duration, --set-min-rank, --set-max-stack, --copy-*) need --ids and not --chars"
        );
        std::process::exit(2);
    }
    let attrib_copies: Vec<(usize, usize)> = cli
        .copy_attrib
        .iter()
        .map(|raw| {
            raw.split_once('=')
                .and_then(|(from, to)| Some((parse_attrib(from)?, parse_attrib(to)?)))
                .unwrap_or_else(|| {
                    eprintln!("bad --copy-attrib (expected FROM=TO): {raw}");
                    std::process::exit(2);
                })
        })
        .collect();
    if cli.area.is_some() && !cli.chars {
        eprintln!("--area requires --chars");
        std::process::exit(2);
    }
    let mut clear_slots: Vec<usize> = Vec::new();
    let mut restore_slots: Vec<usize> = Vec::new();
    for (raws, slots) in [
        (&cli.clear_worn, &mut clear_slots),
        (&cli.restore_worn, &mut restore_slots),
    ] {
        for raw in raws {
            match parse_worn_slot(raw) {
                Some(slot) => slots.push(slot),
                None => {
                    eprintln!("unknown worn slot: {raw}");
                    std::process::exit(2);
                }
            }
        }
    }
    let set_worn_slots: Vec<(usize, u32)> = cli
        .set_worn
        .iter()
        .map(|raw| {
            let (slot, item_id) = parse_worn_assignment(raw).unwrap_or_else(|| {
                eprintln!("bad --set-worn (expected SLOT=ITEM_ID): {raw}");
                std::process::exit(2);
            });
            if item_id != 0 {
                let valid = snapshot
                    .item_templates
                    .get(item_id as usize)
                    .is_some_and(|item| item.used != 0);
                if !valid {
                    eprintln!("unknown or unused item template ID in --set-worn: {raw}");
                    std::process::exit(2);
                }
            }
            (slot, item_id)
        })
        .collect();
    let restore_src = cli.restore_from.as_ref().map(|path| {
        WorldSnapshot::from_file(path).unwrap_or_else(|err| {
            eprintln!("failed to load {}: {err}", path.display());
            std::process::exit(1);
        })
    });

    let parse_caps = |raws: &[String], is_skill: bool| -> Vec<(usize, u16)> {
        raws.iter()
            .map(|raw| {
                parse_cap(raw, is_skill).unwrap_or_else(|| {
                    eprintln!("bad cap (expected NAME=VALUE): {raw}");
                    std::process::exit(2);
                })
            })
            .collect()
    };
    let attrib_caps = parse_caps(&cli.cap_attrib, false);
    let skill_caps = parse_caps(&cli.cap_skill, true);
    let skill_rows: Vec<(usize, [u16; 3])> = cli
        .set_skill
        .iter()
        .map(|raw| {
            parse_skill_row(raw).unwrap_or_else(|| {
                eprintln!("bad --set-skill (expected NAME=BASE/MAX/DIFFICULTY): {raw}");
                std::process::exit(2);
            })
        })
        .collect();

    if cli.quest_items {
        let mut wanted: Vec<(usize, String)> = Vec::new();
        for (temp, ch) in snapshot
            .character_templates
            .iter()
            .enumerate()
            .map(|(temp, ch)| (temp as u16, ch))
            .chain(snapshot.characters.iter().map(|ch| (ch.temp, ch)))
        {
            if ch.used == 0 {
                continue;
            }
            let item_temp = mag_core::quests::wanted_item(temp, ch.data[49]) as usize;
            if item_temp == 0 || item_temp >= snapshot.item_templates.len() {
                continue;
            }
            if !wanted.iter().any(|(id, _)| *id == item_temp) {
                wanted.push((item_temp, ch.get_name().to_owned()));
            }
        }
        wanted.sort_by_key(|(id, _)| *id);
        println!("{:<5} {:<30} {:<26} wanted_by", "id", "name", "reference");
        for (id, npc) in wanted {
            let item = &snapshot.item_templates[id];
            println!(
                "{:<5} {:<30} {:<26} {}",
                id,
                item.get_name(),
                c_string_to_str(&item.reference),
                npc
            );
        }
        return None;
    }

    if cli.chars {
        println!(
            "{:<5} {:<30} {:<30} {:<6} flags",
            "id", "name", "reference", "sprite"
        );
        let mut edited = 0usize;
        for (id, ch) in snapshot.character_templates.iter_mut().enumerate() {
            if ch.used == 0 {
                continue;
            }
            if !id_selected(&cli.ids, id) {
                continue;
            }
            if let Some([x1, y1, x2, y2]) = cli.area {
                let (x, y) = (i32::from(ch.x), i32::from(ch.y));
                if x < x1 || x > x2 || y < y1 || y > y2 {
                    continue;
                }
            }
            let name = ch.get_name();
            let reference = ch.get_reference();
            let description = c_string_to_str(&ch.description);
            if let Some(n) = &needle {
                let hay = format!("{name} {reference} {description}").to_ascii_lowercase();
                if !hay.contains(n) {
                    continue;
                }
            }
            println!(
                "{:<5} {:<30} {:<30} {:<6} 0x{:x}",
                id, name, reference, ch.sprite, ch.flags
            );
            if cli.verbose {
                println!("      {description}");
                println!(
                    "      points_tot {} ({}) armor_bonus {} weapon_bonus {}",
                    ch.points_tot,
                    mag_core::ranks::rank_name(ch.points_tot.max(0) as u32),
                    ch.armor_bonus,
                    ch.weapon_bonus
                );
            }
            if !editing {
                continue;
            }
            let mut changes: Vec<String> = Vec::new();
            for &slot in &clear_slots {
                let tmpl = ch.worn[slot];
                if tmpl != 0 {
                    let item_name = snapshot
                        .item_templates
                        .get(tmpl as usize)
                        .map_or("?", |i| i.get_name());
                    changes.push(format!("worn[{slot}] {tmpl} ({item_name}) -> 0"));
                    ch.worn[slot] = 0;
                }
            }
            for &(slot, item_id) in &set_worn_slots {
                let old = ch.worn[slot];
                if old != item_id {
                    let fmt_slot = |id: u32| -> String {
                        if id == 0 {
                            "0".to_owned()
                        } else {
                            let name = snapshot
                                .item_templates
                                .get(id as usize)
                                .map_or("?", |i| i.get_name());
                            format!("{id} ({name})")
                        }
                    };
                    changes.push(format!(
                        "worn[{slot}] {} -> {}",
                        fmt_slot(old),
                        fmt_slot(item_id)
                    ));
                    ch.worn[slot] = item_id;
                }
            }
            if let Some(src) = &restore_src {
                for &slot in &restore_slots {
                    let old = src.character_templates[id].worn[slot];
                    if ch.worn[slot] != old {
                        let item_name = snapshot
                            .item_templates
                            .get(old as usize)
                            .map_or("?", |i| i.get_name());
                        changes.push(format!(
                            "worn[{slot}] {} -> {old} ({item_name})",
                            ch.worn[slot]
                        ));
                        ch.worn[slot] = old;
                    }
                }
                let old = src.character_templates[id].points_tot;
                if cli.restore_points_tot && ch.points_tot != old {
                    changes.push(format!("points_tot {} -> {old}", ch.points_tot));
                    ch.points_tot = old;
                }
            }
            if let Some(v) = cli.set_armor_bonus
                && ch.armor_bonus != v
            {
                changes.push(format!("armor_bonus {} -> {v}", ch.armor_bonus));
                ch.armor_bonus = v;
            }
            if let Some(v) = cli.set_weapon_bonus
                && ch.weapon_bonus != v
            {
                changes.push(format!("weapon_bonus {} -> {v}", ch.weapon_bonus));
                ch.weapon_bonus = v;
            }
            if let Some(rank) = cli.set_rank {
                let v = mag_core::ranks::RANK_THRESHOLDS[rank as usize] as i32;
                if ch.points_tot != v {
                    changes.push(format!("points_tot {} -> {v}", ch.points_tot));
                    ch.points_tot = v;
                }
            }
            for &(idx, cap) in &attrib_caps {
                if ch.attrib[idx][0] > cap {
                    changes.push(format!("attrib[{idx}] {} -> {cap}", ch.attrib[idx][0]));
                    ch.attrib[idx][0] = cap;
                }
            }
            for &(idx, cap) in &skill_caps {
                if ch.skill[idx][0] > cap {
                    changes.push(format!("skill[{idx}] {} -> {cap}", ch.skill[idx][0]));
                    ch.skill[idx][0] = cap;
                }
            }
            for &(idx, [base, max, diff]) in &skill_rows {
                let row = &mut ch.skill[idx];
                if (row[0], row[2], row[3]) != (base, max, diff) {
                    changes.push(format!(
                        "skill[{idx}] {}/{}/{} -> {base}/{max}/{diff}",
                        row[0], row[2], row[3]
                    ));
                    (row[0], row[2], row[3]) = (base, max, diff);
                }
            }
            if cli.clear_future3 && ch.future3 != [0; 12] {
                changes.push("future3 -> [0; 12]".to_owned());
                ch.future3 = [0; 12];
            }
            if !changes.is_empty() {
                edited += 1;
                println!("      edit: {}", changes.join(", "));
            }
        }
        return editing.then_some(edited);
    }

    let mut required: Vec<ItemFlags> = Vec::new();
    for raw in &cli.flags {
        match parse_item_flag(raw) {
            Some(flag) => required.push(flag),
            None => {
                eprintln!("unknown item flag: {raw}");
                std::process::exit(2);
            }
        }
    }
    let mut forbidden = ItemFlags::empty();
    for raw in &cli.not_flags {
        match parse_item_flag(raw) {
            Some(flag) => forbidden |= flag,
            None => {
                eprintln!("unknown item flag: {raw}");
                std::process::exit(2);
            }
        }
    }

    println!(
        "{:<5} {:<28} {:<26} {:<6} {:<5} {:<9} flags",
        "id", "name", "reference", "driver", "place", "value"
    );
    let mut edited = 0usize;
    for (id, item) in snapshot.item_templates.iter_mut().enumerate() {
        if item.used == 0 {
            continue;
        }
        if !id_selected(&cli.ids, id) {
            continue;
        }
        let bits = ItemFlags::from_bits_truncate(item.flags);
        if !required.iter().all(|flag| bits.intersects(*flag)) || bits.intersects(forbidden) {
            continue;
        }
        if cli.bonus && !has_bonus(item) {
            continue;
        }
        if let Some(driver) = cli.driver
            && item.driver != driver
        {
            continue;
        }
        if let Some(placement) = cli.placement
            && item.placement & placement == 0
        {
            continue;
        }
        let name = item.get_name();
        let reference = c_string_to_str(&item.reference);
        let description = c_string_to_str(&item.description);
        if let Some(n) = &needle {
            let hay = format!("{name} {reference} {description}").to_ascii_lowercase();
            if !hay.contains(n) {
                continue;
            }
        }
        if let Some(n) = &desc_needle
            && !description.to_ascii_lowercase().contains(n)
        {
            continue;
        }
        println!(
            "{:<5} {:<28} {:<26} {:<6} {:<5} {:<9} {}",
            id,
            name,
            reference,
            item.driver,
            item.placement,
            item.value,
            flag_names(item.flags)
        );
        if cli.verbose {
            println!("      {description}");
        }
        let mut changed = false;
        if let Some(v) = cli.set_wv
            && item.weapon[0] != v
        {
            println!("      edit: weapon[0] {} -> {v}", item.weapon[0]);
            item.weapon[0] = v;
            changed = true;
        }
        if let Some(d) = cli.set_duration
            && item.duration != d
        {
            println!("      edit: duration {} -> {d}", item.duration);
            item.duration = d;
            changed = true;
        }
        if let Some(r) = cli.set_min_rank
            && item.min_rank != r
        {
            println!("      edit: min_rank {} -> {r}", item.min_rank);
            item.min_rank = r;
            changed = true;
        }
        if let Some(max) = cli.set_max_stack {
            changed |= apply_max_stack(item, max);
        }
        let before = item.attrib;
        if apply_attrib_edits(item, cli.copy_active_attribs, &attrib_copies) {
            println!("      edit: attrib {before:?} -> {:?}", item.attrib);
            changed = true;
        }
        edited += usize::from(changed);
    }
    item_editing.then_some(edited)
}

/// Set an item template's maximum stack size, refusing templates that cannot stack.
///
/// # Arguments
///
/// * `item` - Item template to edit.
/// * `max`  - New maximum stack size (`0`/`1` = not stackable).
///
/// # Returns
///
/// * `true` when the template changed.
fn apply_max_stack(item: &mut mag_core::types::Item, max: i32) -> bool {
    use mag_core::constants::ITEM_STACK_MAX_IDX;
    let old = item.future3[ITEM_STACK_MAX_IDX];
    let new = if max <= 1 { 0 } else { max };
    if old == new {
        return false;
    }
    item.future3[ITEM_STACK_MAX_IDX] = new;
    if new > 1 && item.stack_limit() <= 1 {
        item.future3[ITEM_STACK_MAX_IDX] = old;
        println!("      skip: max stack {new} (template can change after creation)");
        return false;
    }
    println!("      edit: max stack {old} -> {new}");
    true
}

/// Report the edit count and, with `--write`, save the snapshot.
///
/// # Arguments
///
/// * `snapshot` - The (already edited) snapshot.
/// * `cli`      - Parsed arguments (`--write`, `--output`, `--snapshot`).
/// * `edited`   - Number of templates that changed.
fn finish_edits(snapshot: &WorldSnapshot, cli: &Cli, edited: usize) {
    if !cli.write {
        println!("{edited} template(s) would change (dry run; pass --write to save)");
    } else if edited == 0 {
        println!("nothing to change; snapshot not written");
    } else {
        let out = cli.output.as_ref().unwrap_or(&cli.snapshot);
        match snapshot.to_file(out) {
            Ok(()) => println!("{edited} template(s) changed; wrote {}", out.display()),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_ranges_parse_and_select() {
        let r = [
            parse_id_range("5").unwrap(),
            parse_id_range("10-12").unwrap(),
        ];
        assert!(id_selected(&r, 5) && id_selected(&r, 11) && !id_selected(&r, 9));
        assert!(id_selected(&[], 99));
        assert!(parse_id_range("12-10").is_err());
    }

    #[test]
    fn worn_slot_names_and_indices() {
        assert_eq!(parse_worn_slot("rhand"), Some(WN_RHAND));
        assert_eq!(parse_worn_slot("WN_HEAD"), Some(WN_HEAD));
        assert_eq!(parse_worn_slot("8"), Some(8));
        assert_eq!(parse_worn_slot("20"), None);
        assert_eq!(parse_worn_slot("bogus"), None);

        assert_eq!(parse_worn_assignment("RHAND=442"), Some((WN_RHAND, 442)));
        assert_eq!(parse_worn_assignment("8=0"), Some((8, 0)));
        assert_eq!(parse_worn_assignment("RHAND"), None);
        assert_eq!(parse_worn_assignment("bogus=442"), None);
        assert_eq!(parse_worn_assignment("RHAND=abc"), None);
    }

    #[test]
    fn caps_resolve_attribs_and_skills() {
        assert_eq!(parse_cap("stren=65", false), Some((4, 65)));
        assert_eq!(parse_cap("AGIL=65", false), Some((3, 65)));
        assert_eq!(
            parse_cap("stealth=90", true),
            Some((mag_core::skills::SK_STEALTH, 90))
        );
        assert_eq!(
            parse_cap("weapon=90", true),
            Some((mag_core::skills::SK_WEAPON, 90))
        );
        assert_eq!(parse_cap("bogus=1", false), None);
        assert_eq!(
            parse_skill_row("disarm=1/105/3"),
            Some((mag_core::skills::SK_DISARM, [1, 105, 3]))
        );
        assert_eq!(parse_skill_row("disarm=1/105"), None);
        assert_eq!(parse_skill_row("disarm=1/105/3/4"), None);
        assert_eq!(parse_cap("stren", false), None);
    }

    #[test]
    fn attrib_edits_copy_active_then_attrib() {
        let mut item = mag_core::types::Item::default();
        item.attrib[1] = [0, 6, 0];
        assert!(apply_attrib_edits(&mut item, true, &[(1, 2)]));
        assert_eq!(item.attrib[1], [6, 6, 0]);
        assert_eq!(item.attrib[2], [6, 6, 0]);
        assert!(!apply_attrib_edits(&mut item, true, &[(1, 2)]));
        assert_eq!(parse_attrib("int"), Some(2));
    }

    #[test]
    fn max_stack_only_on_unchanging_templates() {
        use mag_core::constants::ITEM_STACK_MAX_IDX;
        let mut potion = mag_core::types::Item::default();
        assert!(apply_max_stack(&mut potion, 20));
        assert_eq!(potion.future3[ITEM_STACK_MAX_IDX], 20);
        assert!(!apply_max_stack(&mut potion, 20));
        assert!(apply_max_stack(&mut potion, 1));
        assert_eq!(potion.future3[ITEM_STACK_MAX_IDX], 0);

        let mut sword = mag_core::types::Item {
            placement: 1,
            ..Default::default()
        };
        assert!(!apply_max_stack(&mut sword, 20));
        assert_eq!(sword.future3[ITEM_STACK_MAX_IDX], 0);
    }

    #[test]
    fn yaml_op_becomes_cli() {
        let ops: Vec<BTreeMap<String, serde_yaml::Value>> = serde_yaml::from_str(
            "- {chars: true, ids: 364-374, clear-worn: [RHAND, LHAND], set-worn: [RHAND=442], set-armor-bonus: 0, clear-future3: true, verbose: false}\n- {ids: 135, set-duration: 360}\n- {write: true}",
        )
        .unwrap();
        let cli = Cli::try_parse_from(op_args(&ops[0]).unwrap()).unwrap();
        assert!(cli.chars && cli.clear_future3 && !cli.verbose);
        assert_eq!(cli.ids, vec![(364, 374)]);
        assert_eq!(cli.clear_worn, vec!["RHAND", "LHAND"]);
        assert_eq!(cli.set_worn, vec!["RHAND=442"]);
        assert_eq!(cli.set_armor_bonus, Some(0));

        let item_cli = Cli::try_parse_from(op_args(&ops[1]).unwrap()).unwrap();
        assert_eq!(item_cli.ids, vec![(135, 135)]);
        assert_eq!(item_cli.set_duration, Some(360));

        assert!(op_args(&ops[2]).is_err());
    }
}
