//! `world_snapshot` — Export, import, verify, and sanitize world snapshots.
//!
//! This binary provides the supported snapshot import/export workflow for
//! seeding and backing up Valkey world data, plus a one-way sanitizer that
//! removes all player characters from a snapshot without touching Valkey:
//!
//! ```text
//! # Export the current Valkey world state to a file
//! world_snapshot export --output world_seed.wsnap
//!
//! # Import a snapshot into Valkey (seed a fresh instance)
//! world_snapshot import --input world_seed.wsnap [--skip-if-seeded] [--force]
//!
//! # Inspect a snapshot without touching Valkey
//! world_snapshot verify --input world_seed.wsnap
//!
//! # Remove every player character from a snapshot (does not touch Valkey)
//! world_snapshot clear-players --input world_seed.wsnap --output world_cleared.wsnap
//!
//! # Produce a clean character-free seed snapshot (does not touch Valkey)
//! world_snapshot prepare-seed --input world_full.wsnap --output world_seed.wsnap
//!
//! # Reset every mined/damaged mine wall to a full wall (does not touch Valkey)
//! world_snapshot repair-mines --input world_seed.wsnap --output world_seed.wsnap
//! ```
//!
//! The resulting `.wsnap` file is a single `bincode`-encoded
//! [`WorldSnapshot`](server::valkey::snapshot::WorldSnapshot) that can be committed
//! to version control, copied between environments, or edited by external
//! tooling.

use std::collections::{HashMap, HashSet};
use std::env;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

use core::account_store::{
    ACCOUNT_NEXT_ID_KEY, CHARACTER_NEXT_ID_KEY, account_characters_set_key, account_email_key,
    account_key, account_username_key, api_character_key, character_name_claim_key,
    character_slot_owner_key,
};
use core::constants::{
    CharacterFlags, DX_DOWN, HOME_START_X, HOME_START_Y, MAXCHARS, MAXITEM, MF_ARENA, MF_DEATHTRAP,
    MF_MOVEBLOCK, MF_NOFIGHT, MF_NOMAGIC, MF_NOMONST, MF_UWATER, SERVER_MAPX, SERVER_MAPY,
    SPR_EMPTY, USE_ACTIVE, USE_EMPTY, USE_NONACTIVE,
};
use core::skills::{
    MAX_SKILLS, SK_ANGUISH_ICE, SK_ANGUISH_LAVA, SK_AURA_CURSE, SK_AURA_WAR_BANNER, SK_BLADE_DANCE,
    SK_BLESS, SK_CONTAGION, SK_DELIVER_DEATH, SK_ENHANCE, SK_GASH, SK_GUNPOWDER_FLASH, SK_HEAL,
    SK_ICE_STUN, SK_INNER_STRENGTH, SK_LAVA_BLAST, SK_LIGHT, SK_MEDIT, SK_PARASITE, SK_PROTECT,
    SK_RAINS_OF_RENEWAL, SK_REGEN, SK_REST, SK_REVENANT_CONDUIT, SK_SEEING_RED, SK_SPECTRAL_PACT,
    SK_SUNS_BLESSING, SK_THUNDEROUS_FURY, SkillIndex,
};
use core::talent_trees::TalentSkillProfile;
use core::traits::{Class, KIN_MONSTER, Sex, get_race_integer, get_sprite_id_for_class_and_sex};
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use redis::Commands;

use server::valkey::connection as valkey;
use server::valkey::snapshot::{SNAPSHOT_SCHEMA_VERSION, WorldSnapshot};
use server::valkey::store;

// ---------------------------------------------------------------------------
//  CLI arg parsing
// ---------------------------------------------------------------------------

/// Parsed sub-command and options.
enum Command {
    Export {
        output: PathBuf,
    },
    Import {
        input: PathBuf,
        skip_if_seeded: bool,
        force: bool,
    },
    Verify {
        input: PathBuf,
    },
    ClearPlayers {
        input: PathBuf,
        output: PathBuf,
    },
    PrepareSeed {
        input: PathBuf,
        output: PathBuf,
    },
    RepairMines {
        input: PathBuf,
        output: PathBuf,
    },
    SeedBots {
        count: usize,
        prefix: String,
        email_domain: String,
        class: String,
        sex: String,
    },
}

/// Parse `std::env::args` into a [`Command`].
///
/// Prints usage and exits with code 1 on any error.
///
/// # Returns
///
/// * The parsed [`Command`].
fn parse_args() -> Command {
    let args: Vec<String> = env::args().collect();
    let prog = args.first().map(|s| s.as_str()).unwrap_or("world_snapshot");

    let usage = format!(
        "Usage:\n\
         \n  {prog} export        --output <file.wsnap>\
         \n  {prog} import        --input  <file.wsnap> [--skip-if-seeded] [--force]\
         \n  {prog} verify        --input  <file.wsnap>\
         \n  {prog} clear-players --input  <file.wsnap> --output <file.wsnap>\
         \n  {prog} prepare-seed  --input  <file.wsnap> --output <file.wsnap>\
         \n  {prog} repair-mines  --input  <file.wsnap> --output <file.wsnap>\
         \n  {prog} seed-bots     --count  <N> [--prefix <str>] [--email-domain <str>] [--class <str>] [--sex <str>]\
         \n\nEnv vars:\
         \n  MAG_VALKEY_URL   — Valkey connection URL (default: redis://127.0.0.1:5556/)\
         \n  VALKEY_PASSWORD  — password, if MAG_VALKEY_URL is not set\
         \n"
    );

    let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");

    match sub {
        "export" => {
            let output = flag_value(&args, "--output").unwrap_or_else(|| {
                eprintln!("Error: --output <file> is required for 'export'.\n\n{usage}");
                process::exit(1);
            });
            Command::Export {
                output: PathBuf::from(output),
            }
        }
        "import" => {
            let input = flag_value(&args, "--input").unwrap_or_else(|| {
                eprintln!("Error: --input <file> is required for 'import'.\n\n{usage}");
                process::exit(1);
            });
            let skip_if_seeded = args.iter().any(|a| a == "--skip-if-seeded");
            let force = args.iter().any(|a| a == "--force");
            Command::Import {
                input: PathBuf::from(input),
                skip_if_seeded,
                force,
            }
        }
        "verify" => {
            let input = flag_value(&args, "--input").unwrap_or_else(|| {
                eprintln!("Error: --input <file> is required for 'verify'.\n\n{usage}");
                process::exit(1);
            });
            Command::Verify {
                input: PathBuf::from(input),
            }
        }
        "clear-players" => {
            let input = flag_value(&args, "--input").unwrap_or_else(|| {
                eprintln!("Error: --input <file> is required for 'clear-players'.\n\n{usage}");
                process::exit(1);
            });
            let output = flag_value(&args, "--output").unwrap_or_else(|| {
                eprintln!("Error: --output <file> is required for 'clear-players'.\n\n{usage}");
                process::exit(1);
            });
            Command::ClearPlayers {
                input: PathBuf::from(input),
                output: PathBuf::from(output),
            }
        }
        "prepare-seed" => {
            let input = flag_value(&args, "--input").unwrap_or_else(|| {
                eprintln!("Error: --input <file> is required for 'prepare-seed'.\n\n{usage}");
                process::exit(1);
            });
            let output = flag_value(&args, "--output").unwrap_or_else(|| {
                eprintln!("Error: --output <file> is required for 'prepare-seed'.\n\n{usage}");
                process::exit(1);
            });
            Command::PrepareSeed {
                input: PathBuf::from(input),
                output: PathBuf::from(output),
            }
        }
        "repair-mines" => {
            let input = flag_value(&args, "--input").unwrap_or_else(|| {
                eprintln!("Error: --input <file> is required for 'repair-mines'.\n\n{usage}");
                process::exit(1);
            });
            let output = flag_value(&args, "--output").unwrap_or_else(|| {
                eprintln!("Error: --output <file> is required for 'repair-mines'.\n\n{usage}");
                process::exit(1);
            });
            Command::RepairMines {
                input: PathBuf::from(input),
                output: PathBuf::from(output),
            }
        }
        "seed-bots" => {
            let count_raw = flag_value(&args, "--count").unwrap_or_else(|| {
                eprintln!("Error: --count <N> is required for 'seed-bots'.\n\n{usage}");
                process::exit(1);
            });
            let count = count_raw.parse::<usize>().unwrap_or_else(|_| {
                eprintln!("Error: invalid --count value {:?}.\n\n{usage}", count_raw);
                process::exit(1);
            });
            let prefix = flag_value(&args, "--prefix")
                .unwrap_or("loadtest")
                .to_owned();
            let email_domain = flag_value(&args, "--email-domain")
                .unwrap_or("example.com")
                .to_owned();
            let class = flag_value(&args, "--class").unwrap_or("random").to_owned();
            let sex = flag_value(&args, "--sex").unwrap_or("male").to_owned();
            Command::SeedBots {
                count,
                prefix,
                email_domain,
                class,
                sex,
            }
        }
        _ => {
            eprintln!("Error: unknown sub-command {:?}.\n\n{usage}", sub);
            process::exit(1);
        }
    }
}

/// Return the value of a `--flag value` pair from an args slice.
///
/// # Arguments
///
/// * `args`  - The full argument list.
/// * `flag`  - The flag name to search for (e.g. `"--output"`).
///
/// # Returns
///
/// * `Some(value)` if the flag was found and has a following argument.
/// * `None` otherwise.
fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

// ---------------------------------------------------------------------------
//  Sub-command implementations
// ---------------------------------------------------------------------------

/// Remove every player character from a snapshot and write the result to a new file.
///
/// This subcommand does **not** connect to Valkey. It reads the input `.wsnap`,
/// deletes every character with the `Player` flag, destroys the items they
/// carried/wore/held/depot-ed, zeros any map tiles that referenced them, and
/// writes the sanitized snapshot to `output`.
///
/// # Arguments
///
/// * `input`  - Source `.wsnap` file.
/// * `output` - Destination `.wsnap` file.
fn cmd_clear_players(input: &Path, output: &Path) {
    println!("Reading snapshot from {}...", input.display());
    let start = Instant::now();

    let mut snapshot = WorldSnapshot::from_file(input).unwrap_or_else(|e| {
        eprintln!("Failed to read snapshot: {e}");
        process::exit(1);
    });
    println!("{}", snapshot.summary());

    println!("Clearing player characters...");
    let stats = clear_player_characters(&mut snapshot);

    println!("Writing sanitized snapshot to {}...", output.display());
    snapshot.to_file(output).unwrap_or_else(|e| {
        eprintln!("Failed to write snapshot: {e}");
        process::exit(1);
    });

    let size_bytes = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
    println!(
        "\nClear-players complete in {:.2?}.\n  Removed players: {}\n  Cleared map tiles: {}\n  Destroyed items: {}\n  Output size: {:.2} MiB.",
        start.elapsed(),
        stats.removed_players,
        stats.cleared_map_refs,
        stats.destroyed_items,
        size_bytes as f64 / (1024.0 * 1024.0),
    );
}

/// Sanitize a snapshot into a clean character-free seed file.
///
/// Does **not** connect to Valkey. `input` and `output` may be the same path.
/// On first boot against a Valkey database seeded from this file, the game
/// server detects that no characters exist, rebuilds map lighting, spawns all
/// respawnable NPCs, and persists the initialized world.
///
/// # Arguments
///
/// * `input`  - Source `.wsnap` file.
/// * `output` - Destination `.wsnap` file.
fn cmd_prepare_seed(input: &Path, output: &Path) {
    println!("Reading snapshot from {}...", input.display());
    let start = Instant::now();

    let mut snapshot = WorldSnapshot::from_file(input).unwrap_or_else(|e| {
        eprintln!("Failed to read snapshot: {e}");
        process::exit(1);
    });
    println!("{}", snapshot.summary());

    println!("Preparing clean character-free seed snapshot...");
    let stats = prepare_seed_snapshot(&mut snapshot);

    println!("Writing seed snapshot to {}...", output.display());
    snapshot.to_file(output).unwrap_or_else(|e| {
        eprintln!("Failed to write snapshot: {e}");
        process::exit(1);
    });

    let size_bytes = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
    println!(
        "\nPrepare-seed complete in {:.2?}.\
         \n  Cleared active characters: {}\
         \n  Scrubbed empty character slots: {}\
         \n  Destroyed character/grave items: {}\
         \n  Scrubbed empty item slots: {}\
         \n  Cleared spawner item char links: {}\
         \n  Cleared map char refs: {}\
         \n  Cleared map transient gfx tiles: {}\
         \n  Cleared active effects: {}\
         \n  Remaining map items: {}\
         \n  Output size: {:.2} MiB.",
        start.elapsed(),
        stats.cleared_characters,
        stats.scrubbed_empty_characters,
        stats.destroyed_items,
        stats.scrubbed_empty_items,
        stats.cleared_spawner_links,
        stats.cleared_map_refs,
        stats.cleared_map_gfx,
        stats.cleared_effects,
        stats.remaining_items,
        size_bytes as f64 / (1024.0 * 1024.0),
    );
}

/// Reset every mined or damaged mine wall in a snapshot and write the result.
///
/// Does **not** connect to Valkey. `input` and `output` may be the same path.
///
/// # Arguments
///
/// * `input`  - Source `.wsnap` file.
/// * `output` - Destination `.wsnap` file.
fn cmd_repair_mines(input: &Path, output: &Path) {
    let mut snapshot = WorldSnapshot::from_file(input).unwrap_or_else(|e| {
        eprintln!("Failed to read snapshot: {e}");
        process::exit(1);
    });

    let repaired = repair_mines(&mut snapshot);

    snapshot.to_file(output).unwrap_or_else(|e| {
        eprintln!("Failed to write snapshot: {e}");
        process::exit(1);
    });
    println!(
        "Repaired {repaired} mine wall tile(s); wrote {}.",
        output.display()
    );
}

/// Restore every on-map mine-wall tile to a fresh copy of its full-wall template.
///
/// Mining walks an item through a chain of `driver == 25` templates (each
/// stage's `data[0]` names the next) ending in a "Stone Pile"; the chain's
/// first template is the one with `data[3] != 0` (the rebuild flag). Any
/// map-placed item in a chain that is past the first stage, or whose
/// remaining wall strength differs from the template, is replaced in place.
///
/// Tiles whose Stone Pile was already picked up are empty and cannot be
/// identified, so they are left alone.
///
/// # Arguments
///
/// * `snapshot` - The world snapshot to mutate in place.
///
/// # Returns
///
/// * Number of tiles that were repaired.
fn repair_mines(snapshot: &mut WorldSnapshot) -> usize {
    let templates = &snapshot.item_templates;
    let mut root_of: HashMap<usize, usize> = HashMap::new();
    for (root, t) in templates.iter().enumerate() {
        if t.driver != 25 || t.data[3] == 0 {
            continue;
        }
        let mut cur = root;
        while cur < templates.len() && !root_of.contains_key(&cur) {
            root_of.insert(cur, root);
            if templates[cur].driver != 25 {
                break;
            }
            cur = templates[cur].data[0] as usize;
        }
    }

    let mut repaired = 0;
    for idx in 1..snapshot.items.len() {
        let item = snapshot.items[idx];
        if item.used == core::constants::USE_EMPTY || item.carried != 0 {
            continue;
        }
        let Some(&root) = root_of.get(&(item.temp as usize)) else {
            continue;
        };
        let m = item.x as usize + item.y as usize * core::constants::SERVER_MAPX as usize;
        if snapshot.map.get(m).map(|tile| tile.it as usize) != Some(idx) {
            continue;
        }

        let mut fresh = snapshot.item_templates[root];
        fresh.x = item.x;
        fresh.y = item.y;
        fresh.carried = 0;
        fresh.temp = root as u16;
        if item.temp != fresh.temp || item.data != fresh.data {
            snapshot.items[idx] = fresh;
            repaired += 1;
        }
    }
    repaired
}

/// Statistics returned by [`prepare_seed_snapshot`].
struct PrepareSeedStats {
    /// Active/non-empty character slots cleared.
    cleared_characters: usize,
    /// Already-empty character slots that contained residual non-default data.
    scrubbed_empty_characters: usize,
    /// Character-owned, carried, or grave items destroyed.
    destroyed_items: usize,
    /// Already-empty item slots that contained residual non-default data.
    scrubbed_empty_items: usize,
    /// Character slot links cleared from map spawner items (drivers 33, 43, 56).
    cleared_spawner_links: usize,
    /// Map tile `ch` / `to_ch` references zeroed.
    cleared_map_refs: usize,
    /// Map tiles whose transient effect gfx flags were cleared.
    cleared_map_gfx: usize,
    /// Active effect slots cleared.
    cleared_effects: usize,
    /// Active items remaining on the map after sanitization.
    remaining_items: usize,
}

/// Sanitize `snapshot` into a clean, character-free world seed.
///
/// Clears all live and residual character data, destroys character-owned and
/// grave items, scrubs residual empty item slots, clears character back-links
/// on map spawner items (`driver` 33/43/56), zeros map character references
/// and transient effect graphics, clears all effects, and resets runtime
/// counters and `GF_DIRTY` in `globals` while preserving world calendar state
/// and login cap configuration.
///
/// # Arguments
///
/// * `snapshot` - The world snapshot to sanitize in place.
///
/// # Returns
///
/// * A [`PrepareSeedStats`] summary of the changes applied.
fn prepare_seed_snapshot(snapshot: &mut WorldSnapshot) -> PrepareSeedStats {
    use core::constants::{
        GF_CAP, MF_GFX_CMAGIC, MF_GFX_DEATH, MF_GFX_EMAGIC, MF_GFX_GMAGIC, MF_GFX_INJURED,
        MF_GFX_INJURED1, MF_GFX_INJURED2, MF_GFX_TOMB, SERVER_MAPX, USE_EMPTY,
    };

    let mut stats = PrepareSeedStats {
        cleared_characters: 0,
        scrubbed_empty_characters: 0,
        destroyed_items: 0,
        scrubbed_empty_items: 0,
        cleared_spawner_links: 0,
        cleared_map_refs: 0,
        cleared_map_gfx: 0,
        cleared_effects: 0,
        remaining_items: 0,
    };

    let default_char = core::types::v2::Character::default();
    let default_item = core::types::v2::Item::default();

    // 1. Destroy items referenced by every character slot (including depot tabs).
    for cn in 1..snapshot.characters.len() {
        if snapshot.characters[cn].used == USE_EMPTY {
            continue;
        }
        stats.destroyed_items += destroy_all_character_items(snapshot, cn);
    }
    let extra_depots = std::mem::take(&mut snapshot.depot_tabs);
    for extra in extra_depots.into_values() {
        for tab in extra.tabs {
            for depot_id in tab {
                let item_id = depot_id as usize;
                if core::types::v2::Item::is_sane_item(item_id)
                    && snapshot.items[item_id].used != USE_EMPTY
                {
                    snapshot.items[item_id] = default_item;
                    stats.destroyed_items += 1;
                }
            }
        }
    }

    // 2. Zero every character slot (including slot 0 and residual empty slots).
    for ch in &mut snapshot.characters {
        if ch.used != USE_EMPTY {
            stats.cleared_characters += 1;
            *ch = default_char;
        } else if *ch != default_char {
            stats.scrubbed_empty_characters += 1;
            *ch = default_char;
        }
    }

    // 3. Sweep items: destroy remaining carried items and graves, scrub empty
    //    slots, and clear spawner-to-character links on map spawners.
    if let Some(slot0) = snapshot.items.first_mut()
        && *slot0 != default_item
    {
        *slot0 = default_item;
        stats.scrubbed_empty_items += 1;
    }

    let mapx = SERVER_MAPX as usize;
    for idx in 1..snapshot.items.len() {
        let item = &mut snapshot.items[idx];
        if item.used == USE_EMPTY {
            if *item != default_item {
                *item = default_item;
                stats.scrubbed_empty_items += 1;
            }
            continue;
        }

        if item.carried != 0 {
            *item = default_item;
            stats.destroyed_items += 1;
            continue;
        }

        if item.driver == 7 {
            let x = item.x as usize;
            let y = item.y as usize;
            if let Some(m) = y.checked_mul(mapx).and_then(|row| row.checked_add(x))
                && let Some(tile) = snapshot.map.get_mut(m)
                && tile.it as usize == idx
            {
                tile.it = 0;
            }
            *item = default_item;
            stats.destroyed_items += 1;
            continue;
        }

        if matches!(item.driver, 33 | 43 | 56) {
            for slot in 1..4 {
                if item.data[slot] != 0 {
                    item.data[slot] = 0;
                    stats.cleared_spawner_links += 1;
                }
            }
        }

        stats.remaining_items += 1;
    }

    // 4. Clear map character references and transient effect graphic flags.
    let transient_gfx = MF_GFX_DEATH
        | MF_GFX_TOMB
        | MF_GFX_EMAGIC
        | MF_GFX_GMAGIC
        | MF_GFX_CMAGIC
        | MF_GFX_INJURED
        | MF_GFX_INJURED1
        | MF_GFX_INJURED2;

    for tile in &mut snapshot.map {
        if tile.ch != 0 {
            tile.ch = 0;
            stats.cleared_map_refs += 1;
        }
        if tile.to_ch != 0 {
            tile.to_ch = 0;
            stats.cleared_map_refs += 1;
        }
        if (tile.flags & transient_gfx) != 0 {
            tile.flags &= !transient_gfx;
            stats.cleared_map_gfx += 1;
        }
    }

    // 5. Clear all effect slots.
    let default_effect = core::types::v2::Effect::default();
    for fx in &mut snapshot.effects {
        if fx.used != USE_EMPTY {
            stats.cleared_effects += 1;
        }
        *fx = default_effect;
    }

    // 6. Reset runtime globals and dirty flag while preserving world calendar
    //    and login cap configuration.
    let preserved = snapshot.globals.clone();
    snapshot.globals = core::types::v2::Global {
        mdtime: preserved.mdtime,
        mdday: preserved.mdday,
        mdyear: preserved.mdyear,
        dlight: preserved.dlight,
        fullmoon: preserved.fullmoon,
        newmoon: preserved.newmoon,
        cap: preserved.cap,
        flags: preserved.flags & GF_CAP,
        item_cnt: stats.remaining_items as i32,
        ..core::types::v2::Global::default()
    };

    stats
}

/// Destroy every item referenced by character slot `char_id` (inventory, worn,
/// spells, cursor item, primary depot, and extra depot tabs).
///
/// Only increments the returned count when an item slot was previously non-empty.
///
/// # Arguments
///
/// * `snapshot` - The snapshot whose item array will be mutated.
/// * `char_id`  - Index of the character whose items are to be destroyed.
///
/// # Returns
///
/// * Number of active item slots cleared.
fn destroy_all_character_items(snapshot: &mut WorldSnapshot, char_id: usize) -> usize {
    let ch = snapshot.characters[char_id];
    let default_item = core::types::v2::Item::default();
    let mut destroyed = 0;

    let mut clear_slot = |item_id: usize| {
        if core::types::v2::Item::is_sane_item(item_id)
            && snapshot.items[item_id].used != core::constants::USE_EMPTY
        {
            snapshot.items[item_id] = default_item;
            destroyed += 1;
        }
    };

    for &item_id in &ch.item {
        clear_slot(item_id as usize);
    }
    for &worn_id in &ch.worn {
        clear_slot(worn_id as usize);
    }
    for &spell_id in &ch.spell {
        clear_slot(spell_id as usize);
    }
    clear_slot(ch.citem as usize);
    for &depot_id in &ch.depot {
        clear_slot(depot_id as usize);
    }
    if let Some(extra) = snapshot.depot_tabs.remove(&(char_id as u32)) {
        for tab in extra.tabs {
            for depot_id in tab {
                clear_slot(depot_id as usize);
            }
        }
    }

    destroyed
}

/// Statistics returned by [`clear_player_characters`].
struct ClearStats {
    /// Number of player character slots reset to `USE_EMPTY`.
    removed_players: usize,
    /// Number of map tiles whose `ch`/`to_ch` referenced a removed player.
    cleared_map_refs: usize,
    /// Number of item slots destroyed because they belonged to removed players.
    destroyed_items: usize,
}

/// Delete every player character from `snapshot` and clean up dangling references.
///
/// A character is considered a player when [`Character::is_player`] returns true.
/// For each such character:
///
/// * The name is logged.
/// * All items in `item[]`, `worn[]`, `spell[]`, `depot[]`, and `citem` are
///   marked as empty.
/// * The character slot is reset to `Character::default()` with `used = USE_EMPTY`.
///
/// After all player slots are cleared, the map is swept and any `ch`/`to_ch`
/// values that point to a removed player index are zeroed. A final item safety
/// sweep also marks any item whose `carried` field references a removed player
/// as empty.
///
/// # Arguments
///
/// * `snapshot` - The world snapshot to mutate in place.
///
/// # Returns
///
/// * A [`ClearStats`] summary of the work performed.
fn clear_player_characters(snapshot: &mut WorldSnapshot) -> ClearStats {
    let mut removed = HashSet::new();
    let mut destroyed_items = 0;

    for cn in 1..core::constants::MAXCHARS {
        if !snapshot.characters[cn].is_player() {
            continue;
        }

        let name = snapshot.characters[cn].get_name();
        if !name.is_empty() {
            println!("  Removing player character #{}: '{}'", cn, name);
        }

        destroyed_items += destroy_character_items(snapshot, cn);
        snapshot.characters[cn] = core::types::v2::Character::default();
        snapshot.characters[cn].used = core::constants::USE_EMPTY;
        removed.insert(cn);
    }

    let cleared_map_refs = sweep_map_references(snapshot, &removed);
    destroyed_items += sweep_orphaned_carried_items(snapshot, &removed);

    ClearStats {
        removed_players: removed.len(),
        cleared_map_refs,
        destroyed_items,
    }
}

/// Destroy all items belonging to a single character.
///
/// Mirrors the item-cleanup logic used at runtime, operating directly on the
/// snapshot vectors so that inventory/worn/spell/depot/held items do not
/// dangle after the character slot is deleted.
///
/// # Arguments
///
/// * `snapshot` - The snapshot whose item array will be mutated.
/// * `char_id`  - Index of the character whose items are to be destroyed.
fn destroy_character_items(snapshot: &mut WorldSnapshot, char_id: usize) -> usize {
    let ch = &snapshot.characters[char_id];
    let mut destroyed = 0;

    for slot in 0..40 {
        let item_id = ch.item[slot] as usize;
        if core::types::v2::Item::is_sane_item(item_id) {
            snapshot.items[item_id] = core::types::v2::Item::default();
            snapshot.items[item_id].used = core::constants::USE_EMPTY;
            destroyed += 1;
        }
    }

    for slot in 0..20 {
        let worn_id = ch.worn[slot] as usize;
        if core::types::v2::Item::is_sane_item(worn_id) {
            snapshot.items[worn_id] = core::types::v2::Item::default();
            snapshot.items[worn_id].used = core::constants::USE_EMPTY;
            destroyed += 1;
        }

        let spell_id = ch.spell[slot] as usize;
        if core::types::v2::Item::is_sane_item(spell_id) {
            snapshot.items[spell_id] = core::types::v2::Item::default();
            snapshot.items[spell_id].used = core::constants::USE_EMPTY;
            destroyed += 1;
        }
    }

    let citem_id = ch.citem as usize;
    if core::types::v2::Item::is_sane_item(citem_id) {
        snapshot.items[citem_id] = core::types::v2::Item::default();
        snapshot.items[citem_id].used = core::constants::USE_EMPTY;
        destroyed += 1;
    }

    if ch.is_player() {
        for slot in 0..62 {
            let depot_id = ch.depot[slot] as usize;
            if core::types::v2::Item::is_sane_item(depot_id) {
                snapshot.items[depot_id] = core::types::v2::Item::default();
                snapshot.items[depot_id].used = core::constants::USE_EMPTY;
                destroyed += 1;
            }
        }
        if let Some(extra) = snapshot.depot_tabs.remove(&(char_id as u32)) {
            for tab in extra.tabs {
                for depot_id in tab {
                    let depot_id = depot_id as usize;
                    if core::types::v2::Item::is_sane_item(depot_id) {
                        snapshot.items[depot_id] = core::types::v2::Item::default();
                        snapshot.items[depot_id].used = core::constants::USE_EMPTY;
                        destroyed += 1;
                    }
                }
            }
        }
    }

    destroyed
}

/// Zero `Map.ch`/`Map.to_ch` references that point to removed player indices.
///
/// # Arguments
///
/// * `snapshot`    - The snapshot whose map array will be mutated.
/// * `removed_cns` - Set of character indices that were deleted.
///
/// # Returns
///
/// * The number of tile references that were cleared.
fn sweep_map_references(snapshot: &mut WorldSnapshot, removed_cns: &HashSet<usize>) -> usize {
    let mut cleared = 0;

    for tile in &mut snapshot.map {
        let ch = tile.ch as usize;
        if ch != 0 && removed_cns.contains(&ch) {
            tile.ch = 0;
            cleared += 1;
        }

        let to_ch = tile.to_ch as usize;
        if to_ch != 0 && removed_cns.contains(&to_ch) {
            tile.to_ch = 0;
            cleared += 1;
        }
    }

    cleared
}

/// Mark any item whose `carried` field references a removed player as empty.
///
/// This is a safety net for items that may have been linked to the player
/// without appearing in the standard character arrays.
///
/// # Arguments
///
/// * `snapshot`    - The snapshot whose item array will be mutated.
/// * `removed_cns` - Set of character indices that were deleted.
///
/// # Returns
///
/// * The number of additional item slots that were destroyed.
fn sweep_orphaned_carried_items(
    snapshot: &mut WorldSnapshot,
    removed_cns: &HashSet<usize>,
) -> usize {
    let mut destroyed = 0;

    for item_id in 1..core::constants::MAXITEM {
        let carried = snapshot.items[item_id].carried as usize;
        if carried != 0 && removed_cns.contains(&carried) {
            snapshot.items[item_id] = core::types::v2::Item::default();
            snapshot.items[item_id].used = core::constants::USE_EMPTY;
            destroyed += 1;
        }
    }

    destroyed
}

/// Export all game data from Valkey to a snapshot file.
///
/// Connects to Valkey, calls [`store::load_all`] to read all entities,
/// wraps them in a [`WorldSnapshot`], and writes the result to `output`.
///
/// # Arguments
///
/// * `output` - Destination path for the `.wsnap` file.
fn cmd_export(output: &PathBuf) {
    println!("Connecting to Valkey...");
    let mut con = valkey::connect().unwrap_or_else(|e| {
        eprintln!("Valkey connection failed: {e}");
        process::exit(1);
    });

    println!("Loading game data from Valkey...");
    let start = Instant::now();
    let data = store::load_all(&mut con).unwrap_or_else(|e| {
        eprintln!("Failed to load game data: {e}");
        process::exit(1);
    });

    println!("Building snapshot...");
    let snapshot = WorldSnapshot::new(
        data.map,
        data.items,
        data.item_templates,
        data.characters,
        data.character_templates,
        data.effects,
        data.globals,
        data.bad_names,
        data.bad_words,
        data.message_of_the_day,
    )
    .with_depot_tabs(data.depot_tabs);

    println!("{}", snapshot.summary());
    println!("Writing snapshot to {}...", output.display());
    snapshot.to_file(output).unwrap_or_else(|e| {
        eprintln!("Failed to write snapshot: {e}");
        process::exit(1);
    });

    let size_bytes = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);

    println!(
        "\nExport complete in {:.2?}. File size: {:.2} MiB.",
        start.elapsed(),
        size_bytes as f64 / (1024.0 * 1024.0),
    );
}

/// Import a snapshot file into Valkey.
///
/// Reads the `.wsnap` file, validates its magic and schema version, then
/// writes all entities to Valkey using the `valkey_store` pipeline helpers.
/// Respects `--skip-if-seeded` and `--force` flags.
///
/// # Arguments
///
/// * `input`          - Path to the source `.wsnap` file.
/// * `skip_if_seeded` - Exit successfully without writing if data already exists.
/// * `force`          - Overwrite existing data without prompting.
fn cmd_import(input: &Path, skip_if_seeded: bool, force: bool) {
    println!("Reading snapshot from {}...", input.display());
    let start = Instant::now();

    let snapshot = WorldSnapshot::from_file(input).unwrap_or_else(|e| {
        eprintln!("Failed to read snapshot: {e}");
        process::exit(1);
    });
    println!("{}", snapshot.summary());

    let expected_map =
        core::constants::SERVER_MAPX as usize * core::constants::SERVER_MAPY as usize;
    let mismatches: Vec<String> = [
        (snapshot.map.len(), expected_map, "map tiles"),
        (snapshot.items.len(), core::constants::MAXITEM, "items"),
        (
            snapshot.item_templates.len(),
            core::constants::MAXTITEM,
            "item templates",
        ),
        (
            snapshot.characters.len(),
            core::constants::MAXCHARS,
            "characters",
        ),
        (
            snapshot.character_templates.len(),
            core::constants::MAXTCHARS,
            "character templates",
        ),
        (
            snapshot.effects.len(),
            core::constants::MAXEFFECT,
            "effects",
        ),
    ]
    .iter()
    .filter_map(|(got, expected, label)| {
        if got != expected {
            Some(format!("{label}: got {got}, expected {expected}"))
        } else {
            None
        }
    })
    .collect();
    if !mismatches.is_empty() {
        eprintln!(
            "Refusing to import snapshot with mismatched entity counts: {}",
            mismatches.join(", ")
        );
        process::exit(1);
    }

    println!("Connecting to Valkey...");
    let mut con = valkey::connect().unwrap_or_else(|e| {
        eprintln!("Valkey connection failed: {e}");
        process::exit(1);
    });

    // Seeded-data guard. This performs a semantic map check, not just a
    // schema-marker check, so corrupt all-default map volumes get reseeded.
    // Propagate Valkey errors instead of assuming unseeded so a transient
    // failure never overwrites live world data.
    let exists = store::has_valid_game_data(&mut con).unwrap_or_else(|e| {
        eprintln!("Failed to check existing Valkey game data: {e}");
        process::exit(1);
    });
    if exists && !force {
        if skip_if_seeded {
            println!(
                "Valid game data already exists in Valkey. Skipping import (--skip-if-seeded)."
            );
            return;
        }
        eprintln!(
            "Error: valid game data already exists in Valkey.\n\
             Use --force to overwrite."
        );
        process::exit(1);
    }

    println!("\nWriting game data to Valkey...");

    store::save_map(&mut con, &snapshot.map).unwrap_or_else(|e| {
        eprintln!("Failed to save map: {e}");
        process::exit(1);
    });

    store::save_items(&mut con, &snapshot.items).unwrap_or_else(|e| {
        eprintln!("Failed to save items: {e}");
        process::exit(1);
    });

    store::save_item_templates(&mut con, &snapshot.item_templates).unwrap_or_else(|e| {
        eprintln!("Failed to save item templates: {e}");
        process::exit(1);
    });

    store::save_characters(&mut con, &snapshot.characters).unwrap_or_else(|e| {
        eprintln!("Failed to save characters: {e}");
        process::exit(1);
    });

    store::save_depot_tabs(&mut con, &snapshot.depot_tabs).unwrap_or_else(|e| {
        eprintln!("Failed to save depot tabs: {e}");
        process::exit(1);
    });

    store::save_character_templates(&mut con, &snapshot.character_templates).unwrap_or_else(|e| {
        eprintln!("Failed to save character templates: {e}");
        process::exit(1);
    });

    store::save_effects(&mut con, &snapshot.effects).unwrap_or_else(|e| {
        eprintln!("Failed to save effects: {e}");
        process::exit(1);
    });

    store::save_globals(&mut con, &snapshot.globals).unwrap_or_else(|e| {
        eprintln!("Failed to save globals: {e}");
        process::exit(1);
    });

    store::save_text_data(
        &mut con,
        &snapshot.bad_names,
        &snapshot.bad_words,
        &snapshot.motd,
    )
    .unwrap_or_else(|e| {
        eprintln!("Failed to save text data: {e}");
        process::exit(1);
    });

    // Schema version marker (must match store::SCHEMA_VERSION).
    // We write it last so the server startup check only succeeds after all
    // data is committed.
    con.set::<_, _, ()>(
        core::template_store::META_VERSION_KEY,
        SNAPSHOT_SCHEMA_VERSION,
    )
    .unwrap_or_else(|e| {
        eprintln!(
            "Failed to set {}: {e}",
            core::template_store::META_VERSION_KEY
        );
        process::exit(1);
    });

    let total_keys = snapshot.map.len() / core::map_store::MAP_CHUNK_TILES
        + snapshot.items.len()
        + snapshot.item_templates.len()
        + snapshot.characters.len()
        + snapshot.character_templates.len()
        + snapshot.effects.len()
        + 4  // globals, badnames, badwords, motd
        + 1; // meta:version

    println!(
        "\nImport complete in {:.2?}. Total keys written: {}.",
        start.elapsed(),
        total_keys,
    );
}

/// Verify a snapshot file without touching Valkey.
///
/// Decodes the file, validates magic and schema version, prints a summary,
/// and exits 0 on success.
///
/// # Arguments
///
/// * `input` - Path to the `.wsnap` file to verify.
fn cmd_verify(input: &Path) {
    println!("Verifying snapshot {}...", input.display());

    let snapshot = WorldSnapshot::from_file(input).unwrap_or_else(|e| {
        eprintln!("Verification failed: {e}");
        process::exit(1);
    });

    println!("{}", snapshot.summary());

    // Cross-check record counts against compiled constants.
    let expected_map =
        core::constants::SERVER_MAPX as usize * core::constants::SERVER_MAPY as usize;
    let warnings: Vec<String> = [
        (snapshot.map.len(), expected_map, "map tiles"),
        (snapshot.items.len(), core::constants::MAXITEM, "items"),
        (
            snapshot.item_templates.len(),
            core::constants::MAXTITEM,
            "item templates",
        ),
        (
            snapshot.characters.len(),
            core::constants::MAXCHARS,
            "characters",
        ),
        (
            snapshot.character_templates.len(),
            core::constants::MAXTCHARS,
            "character templates",
        ),
        (
            snapshot.effects.len(),
            core::constants::MAXEFFECT,
            "effects",
        ),
    ]
    .iter()
    .filter_map(|(got, expected, label)| {
        if got != expected {
            Some(format!(
                "  WARNING: {label} count {got} != expected {expected}"
            ))
        } else {
            None
        }
    })
    .collect();

    if warnings.is_empty() {
        println!("All record counts match compiled constants.");
        println!("Snapshot OK.");
    } else {
        for w in &warnings {
            eprintln!("{w}");
        }
        eprintln!("Snapshot has mismatched record counts (see above).");
        process::exit(1);
    }
}

// ---------------------------------------------------------------------------
//  Entry point
// ---------------------------------------------------------------------------

fn main() {
    let cmd = parse_args();
    match cmd {
        Command::Export { output } => cmd_export(&output),
        Command::Import {
            input,
            skip_if_seeded,
            force,
        } => cmd_import(&input, skip_if_seeded, force),
        Command::Verify { input } => cmd_verify(&input),
        Command::ClearPlayers { input, output } => cmd_clear_players(&input, &output),
        Command::PrepareSeed { input, output } => cmd_prepare_seed(&input, &output),
        Command::RepairMines { input, output } => cmd_repair_mines(&input, &output),
        Command::SeedBots {
            count,
            prefix,
            email_domain,
            class,
            sex,
        } => cmd_seed_bots(count, &prefix, &email_domain, &class, &sex),
    }
}

// ---------------------------------------------------------------------------
//  Backchannel load-test bot provisioning (`seed-bots`)
// ---------------------------------------------------------------------------

/// Placeholder Argon2id PHC string written into Valkey-seeded bot accounts.
///
/// Valkey-bootstrapped load-test bots authenticate by minting one-time
/// `game_login_ticket:{ticket}` keys directly rather than running `/login`,
/// so storing a well-formed static PHC envelope avoids burning thousands of
/// Argon2 hashes during test setup.
const SEEDED_BOT_PASSWORD_PHC: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c2VlZGVkYm90c2FsdA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// Starting classes eligible when `--class random` is chosen.
const BOT_STARTING_CLASSES: [Class; 3] = [Class::Mercenary, Class::Templar, Class::Harakim];

/// Large odd stride matching `mag-loadtest` for name-collision fallback.
const BOT_NAME_RETRY_STRIDE: usize = 104_729;

/// Persona bucket shared deterministically with `mag-loadtest` (`index % 20`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeedPersona {
    Hunter,
    TownSocial,
    Explorer,
    TownIdle,
}

/// Deterministic persona assignment for bot `index` (55% Hunter, 20% TownSocial,
/// 15% Explorer, 10% TownIdle). Must stay aligned with `mag-loadtest`.
fn seed_persona_for(index: usize) -> SeedPersona {
    match index % 20 {
        0..=10 => SeedPersona::Hunter,
        11..=14 => SeedPersona::TownSocial,
        15..=17 => SeedPersona::Explorer,
        _ => SeedPersona::TownIdle,
    }
}

/// Resolves the starting class for bot `index`, matching `mag-loadtest`'s
/// `AccountConfig::class_for` RNG seeding.
fn bot_class_for(class_spec: &str, index: usize) -> Class {
    match class_spec.trim().to_ascii_lowercase().as_str() {
        "templar" => Class::Templar,
        "harakim" => Class::Harakim,
        "random" => {
            let mut rng = StdRng::seed_from_u64(index as u64);
            *BOT_STARTING_CLASSES
                .choose(&mut rng)
                .expect("BOT_STARTING_CLASSES is non-empty")
        }
        _ => Class::Mercenary,
    }
}

/// Resolves the configured sex string into a [`Sex`].
fn bot_sex_for(sex_spec: &str) -> Sex {
    if sex_spec.trim().eq_ignore_ascii_case("female") {
        Sex::Female
    } else {
        Sex::Male
    }
}

/// Encodes `n` as a base-26 lowercase letter suffix (`0 -> "a"`, `26 -> "aa"`).
fn index_to_alpha(mut n: usize) -> String {
    let mut bytes = Vec::new();
    loop {
        bytes.push(b'a' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    bytes.iter().rev().map(|&b| b as char).collect()
}

/// Generates a unique, API-valid character name candidate for bot `index`.
fn bot_char_name_candidate(prefix: &str, index: usize, attempt: u32) -> String {
    let offset_index = index.saturating_add(attempt as usize * BOT_NAME_RETRY_STRIDE);
    let suffix = index_to_alpha(offset_index);
    let raw_prefix: String = prefix.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let prefix_budget = 15usize.saturating_sub(suffix.len());
    let trimmed_prefix: String = raw_prefix.chars().take(prefix_budget).collect();
    let combined = format!("{trimmed_prefix}{suffix}");
    let raw = if combined.len() < 4 {
        let pad_len = 4 - combined.len();
        format!("{combined}{}", "a".repeat(pad_len))
    } else {
        combined
    };
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => format!(
            "{}{}",
            first.to_ascii_uppercase(),
            chars.as_str().to_ascii_lowercase()
        ),
        None => "Bota".to_owned(),
    }
}

/// Returns whether a single map tile `(x, y)` is safe and walkable for spawning.
fn is_walkable_spawn_tile(map: &[core::types::Map], x: i32, y: i32, extra_forbid: u64) -> bool {
    const EDGE_MARGIN: i32 = 20;
    if !(EDGE_MARGIN..SERVER_MAPX - EDGE_MARGIN).contains(&x)
        || !(EDGE_MARGIN..SERVER_MAPY - EDGE_MARGIN).contains(&y)
    {
        return false;
    }
    let idx = x as usize + y as usize * SERVER_MAPX as usize;
    let tile = &map[idx];
    if tile.sprite == 0 || tile.sprite == SPR_EMPTY {
        return false;
    }
    let forbid = u64::from(MF_MOVEBLOCK | MF_UWATER | MF_DEATHTRAP | MF_ARENA) | extra_forbid;
    (tile.flags & forbid) == 0
}

/// Returns whether `(x, y)` has enough open walkable neighbors inside a 5×5 box
/// for `God::drop_char_fuzzy_large` to place multiple characters cleanly.
fn has_open_spawn_neighborhood(
    map: &[core::types::Map],
    x: i32,
    y: i32,
    extra_forbid: u64,
) -> bool {
    if !is_walkable_spawn_tile(map, x, y, extra_forbid) {
        return false;
    }
    let mut open = 0usize;
    for dy in -2..=2 {
        for dx in -2..=2 {
            if is_walkable_spawn_tile(map, x + dx, y + dy, extra_forbid) {
                open += 1;
            }
        }
    }
    open >= 9
}

/// Verified walkable spawn-anchor pools separated by player persona role.
struct SpawnPools {
    town: Vec<(u16, u16)>,
    hunting: Vec<(u16, u16)>,
    explorer: Vec<(u16, u16)>,
}

impl SpawnPools {
    /// Selects a deterministic verified spawn coordinate for bot `index`.
    fn pick(&self, persona: SeedPersona, index: usize) -> (u16, u16) {
        let pool = match persona {
            SeedPersona::Hunter => &self.hunting,
            SeedPersona::TownSocial | SeedPersona::TownIdle => &self.town,
            SeedPersona::Explorer => &self.explorer,
        };
        if !pool.is_empty() {
            // Prime stride spreads successive bots cleanly across distinct areas.
            let stride = 97usize.min(pool.len().max(1));
            let pos = (index.wrapping_mul(stride) + index / pool.len().max(1)) % pool.len();
            return pool[pos];
        }
        if !self.town.is_empty() {
            return self.town[index % self.town.len()];
        }
        if !self.explorer.is_empty() {
            return self.explorer[index % self.explorer.len()];
        }
        (HOME_START_X as u16, HOME_START_Y as u16)
    }
}

/// Builds verified walkable town, hunting, and explorer spawn pools from the
/// live map and respawnable monster templates.
fn build_spawn_pools(
    map: &[core::types::Map],
    character_templates: &[core::types::Character],
) -> SpawnPools {
    let mut town = Vec::new();
    let mut hunting = Vec::new();
    let mut explorer = Vec::new();

    // 1. Town pool: walkable Aston streets, shops, bank, tavern, avoiding hostile pockets.
    for y in (434..=555).step_by(2) {
        for x in (495..=618).step_by(2) {
            let in_hostile_area = core::area::AREAS
                .iter()
                .any(|a| a.flag == 3 && a.contains(x, y));
            if in_hostile_area {
                continue;
            }
            if has_open_spawn_neighborhood(map, x, y, 0) {
                town.push((x as u16, y as u16));
            }
        }
    }

    // 2. Hunting pool: walkable combat-allowed tiles near active respawnable monster
    //    templates so PvE hunters immediately find real enemies and lootable graves.
    let hunting_forbid = MF_NOFIGHT | u64::from(MF_NOMONST | MF_NOMAGIC);
    let mut seen_hunting: HashSet<(u16, u16)> = HashSet::new();
    let mut monster_anchors: Vec<(i32, i32)> = Vec::new();
    for tmpl in character_templates.iter().skip(1) {
        if tmpl.used != USE_ACTIVE {
            continue;
        }
        let is_respawn = (tmpl.flags & CharacterFlags::Respawn.bits()) != 0;
        let is_non_hostile =
            (tmpl.flags & (CharacterFlags::Player.bits() | CharacterFlags::Merchant.bits())) != 0;
        let is_monster = (tmpl.kindred as u32 & KIN_MONSTER) != 0 || tmpl.data[43] != 0;
        if !is_respawn || is_non_hostile || !is_monster {
            continue;
        }
        let mx = i32::from(tmpl.x);
        let my = i32::from(tmpl.y);
        if (20..SERVER_MAPX - 20).contains(&mx) && (20..SERVER_MAPY - 20).contains(&my) {
            monster_anchors.push((mx, my));
        }
    }
    // Sample walkable tiles 5..=12 tiles around each monster anchor (coarse 3-tile grid).
    for (mx, my) in monster_anchors {
        let mut added_for_anchor = 0usize;
        for dy in [-9, -6, 0, 6, 9] {
            for dx in [-9, -6, 0, 6, 9] {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let x = mx + dx;
                let y = my + dy;
                // Quantize onto a 3-tile grid to keep anchor spread wide across dungeons.
                let qx = (x / 3) * 3;
                let qy = (y / 3) * 3;
                if has_open_spawn_neighborhood(map, qx, qy, hunting_forbid)
                    && seen_hunting.insert((qx as u16, qy as u16))
                {
                    hunting.push((qx as u16, qy as u16));
                    added_for_anchor += 1;
                    if added_for_anchor >= 3 {
                        break;
                    }
                }
            }
            if added_for_anchor >= 3 {
                break;
            }
        }
    }

    // 3. Explorer pool: walkable tiles sampled across named non-void areas.
    let mut seen_explorer: HashSet<(u16, u16)> = HashSet::new();
    for area in core::area::AREAS {
        if area.flag == 3 {
            continue;
        }
        let x1 = area.x1.max(20);
        let y1 = area.y1.max(20);
        let x2 = area.x2.min(SERVER_MAPX - 21);
        let y2 = area.y2.min(SERVER_MAPY - 21);
        for y in (y1..=y2).step_by(6) {
            for x in (x1..=x2).step_by(6) {
                if has_open_spawn_neighborhood(map, x, y, 0)
                    && seen_explorer.insert((x as u16, y as u16))
                {
                    explorer.push((x as u16, y as u16));
                }
            }
        }
    }

    SpawnPools {
        town,
        hunting,
        explorer,
    }
}

/// Applies an end-game skill row (base, max, difficulty) if within bounds.
fn grant_endgame_skill(
    ch: &mut core::types::Character,
    skill: usize,
    base: u16,
    profile: TalentSkillProfile,
) {
    if skill >= MAX_SKILLS {
        return;
    }
    let target_max = ch.skill[skill][SkillIndex::MaxValue as usize].max(profile.max_value);
    let target_base = base
        .min(target_max)
        .max(ch.skill[skill][SkillIndex::BaseValue as usize]);
    ch.skill[skill][SkillIndex::BaseValue as usize] = target_base;
    ch.skill[skill][SkillIndex::MaxValue as usize] = target_max;
    if ch.skill[skill][SkillIndex::RaiseDifficulty as usize] == 0 {
        ch.skill[skill][SkillIndex::RaiseDifficulty as usize] = profile.raise_difficulty;
    }
    ch.skill[skill][SkillIndex::TotalValue as usize] = target_base;
}

/// Builds a mortal, visible, end-game player [`Character`] ready for direct
/// Valkey persistence and immediate login at `(spawn_x, spawn_y)`.
fn build_endgame_bot_character(
    template: &core::types::Character,
    template_id: usize,
    name: &str,
    description: &str,
    class: Class,
    spawn_x: u16,
    spawn_y: u16,
    rng: &mut StdRng,
) -> core::types::Character {
    use rand::Rng;

    let mut ch = *template;
    ch.used = USE_NONACTIVE;
    ch.player = 0;
    ch.temp = template_id as u16;
    ch.pass1 = rng.random_range(1..0x3fff_ffff);
    ch.pass2 = rng.random_range(1..0x3fff_ffff);

    core::string_operations::write_ascii_into_fixed(&mut ch.name, name);
    ch.reference = ch.name;
    core::string_operations::write_ascii_into_fixed(&mut ch.description, description);

    // Pure mortal, visible Player — never God, Immortal, Invisible, or NewUser.
    ch.flags = CharacterFlags::Player.bits();
    ch.x = 0;
    ch.y = 0;
    ch.tox = 0;
    ch.toy = 0;
    ch.frx = 0;
    ch.fry = 0;
    ch.temple_x = spawn_x;
    ch.temple_y = spawn_y;
    ch.tavern_x = spawn_x;
    ch.tavern_y = spawn_y;
    ch.dir = DX_DOWN;
    ch.data = [0; 100];
    ch.future3 = [0; 12];
    ch.attack_cn = 0;
    ch.skill_nr = 0;
    ch.goto_x = 0;
    ch.goto_y = 0;
    ch.use_nr = 0;
    ch.misc_action = 0;
    ch.stunned = 0;
    ch.retry = 0;
    ch.citem = 0;
    ch.spell = [0; 20];
    ch.depot = [0; 62];
    ch.mode = 2;
    ch.luck = 205;
    ch.gold = 50_000;
    ch.armor_bonus = 60;
    ch.weapon_bonus = 60;

    // Raise base attributes to end-game tiers.
    for z in 0..5 {
        let max_v = ch.attrib[z][SkillIndex::MaxValue as usize];
        let target = if max_v > 0 { max_v.clamp(75, 100) } else { 85 };
        ch.attrib[z][SkillIndex::BaseValue as usize] = target;
        ch.attrib[z][SkillIndex::MaxValue as usize] = max_v.max(target);
        ch.attrib[z][SkillIndex::TotalValue as usize] = target;
    }

    // End-game HP, Endurance, and Mana pools so combat and spells sustain continuously.
    let hp_base = ch.hp[SkillIndex::MaxValue as usize].clamp(550, 800);
    ch.hp[SkillIndex::BaseValue as usize] = hp_base;
    ch.hp[SkillIndex::MaxValue as usize] = ch.hp[SkillIndex::MaxValue as usize].max(hp_base);
    ch.hp[SkillIndex::TotalValue as usize] = hp_base;
    ch.a_hp = i32::from(hp_base) * 1000;

    let end_base = ch.end[SkillIndex::MaxValue as usize].clamp(550, 800);
    ch.end[SkillIndex::BaseValue as usize] = end_base;
    ch.end[SkillIndex::MaxValue as usize] = ch.end[SkillIndex::MaxValue as usize].max(end_base);
    ch.end[SkillIndex::TotalValue as usize] = end_base;
    ch.a_end = i32::from(end_base) * 1000;

    let mana_base = ch.mana[SkillIndex::MaxValue as usize].clamp(550, 800);
    ch.mana[SkillIndex::BaseValue as usize] = mana_base;
    ch.mana[SkillIndex::MaxValue as usize] = ch.mana[SkillIndex::MaxValue as usize].max(mana_base);
    ch.mana[SkillIndex::TotalValue as usize] = mana_base;
    ch.a_mana = i32::from(mana_base) * 1000;

    // Max out every class skill already defined on the template.
    for s in 0..MAX_SKILLS {
        let max_v = ch.skill[s][SkillIndex::MaxValue as usize];
        if max_v > 0 {
            let target = max_v.max(85);
            ch.skill[s][SkillIndex::BaseValue as usize] = target;
            ch.skill[s][SkillIndex::MaxValue as usize] = target;
            ch.skill[s][SkillIndex::TotalValue as usize] = target;
        }
    }

    // Ensure core sustain/utility skills and end-game class talent abilities are present.
    for core_sk in [
        SK_LIGHT, SK_PROTECT, SK_BLESS, SK_ENHANCE, SK_HEAL, SK_REGEN, SK_REST,
    ] {
        grant_endgame_skill(&mut ch, core_sk, 90, TalentSkillProfile::DEFAULT_NON_MERC);
    }
    match class {
        Class::Mercenary => {
            grant_endgame_skill(&mut ch, SK_MEDIT, 85, TalentSkillProfile::DEFAULT_MERC);
            grant_endgame_skill(&mut ch, SK_BLADE_DANCE, 95, TalentSkillProfile::BLADE_DANCE);
            grant_endgame_skill(&mut ch, SK_PARASITE, 95, TalentSkillProfile::PARASITE);
            grant_endgame_skill(
                &mut ch,
                SK_GUNPOWDER_FLASH,
                95,
                TalentSkillProfile::GUNPOWDER_FLASH,
            );
            grant_endgame_skill(
                &mut ch,
                SK_DELIVER_DEATH,
                95,
                TalentSkillProfile::DELIVER_DEATH,
            );
            grant_endgame_skill(&mut ch, SK_CONTAGION, 95, TalentSkillProfile::CONTAGION);
            grant_endgame_skill(&mut ch, SK_AURA_CURSE, 90, TalentSkillProfile::DEFAULT_MERC);
        }
        Class::Templar => {
            grant_endgame_skill(&mut ch, SK_MEDIT, 60, TalentSkillProfile::TEMPLAR_MEDITATE);
            grant_endgame_skill(
                &mut ch,
                SK_RAINS_OF_RENEWAL,
                95,
                TalentSkillProfile::RAINS_OF_RENEWAL,
            );
            grant_endgame_skill(&mut ch, SK_GASH, 95, TalentSkillProfile::GASH);
            grant_endgame_skill(
                &mut ch,
                SK_SUNS_BLESSING,
                95,
                TalentSkillProfile::SUNS_BLESSING,
            );
            grant_endgame_skill(&mut ch, SK_SEEING_RED, 95, TalentSkillProfile::SEEING_RED);
            grant_endgame_skill(
                &mut ch,
                SK_THUNDEROUS_FURY,
                95,
                TalentSkillProfile::THUNDEROUS_FURY,
            );
            grant_endgame_skill(
                &mut ch,
                SK_INNER_STRENGTH,
                95,
                TalentSkillProfile::INNER_STRENGTH,
            );
            grant_endgame_skill(
                &mut ch,
                SK_AURA_WAR_BANNER,
                95,
                TalentSkillProfile::DEFAULT_NON_MERC,
            );
        }
        Class::Harakim => {
            grant_endgame_skill(&mut ch, SK_MEDIT, 100, TalentSkillProfile::DEFAULT_NON_MERC);
            grant_endgame_skill(&mut ch, SK_LAVA_BLAST, 95, TalentSkillProfile::LAVA_BLAST);
            grant_endgame_skill(&mut ch, SK_ICE_STUN, 95, TalentSkillProfile::ICE_STUN);
            grant_endgame_skill(
                &mut ch,
                SK_ANGUISH_LAVA,
                95,
                TalentSkillProfile::ELEMENTAL_ANGUISH,
            );
            grant_endgame_skill(
                &mut ch,
                SK_ANGUISH_ICE,
                95,
                TalentSkillProfile::ELEMENTAL_ANGUISH,
            );
            grant_endgame_skill(
                &mut ch,
                SK_REVENANT_CONDUIT,
                95,
                TalentSkillProfile::REVENANT_CONDUIT,
            );
            grant_endgame_skill(
                &mut ch,
                SK_SPECTRAL_PACT,
                95,
                TalentSkillProfile::SPECTRAL_PACT,
            );
            grant_endgame_skill(
                &mut ch,
                SK_AURA_CURSE,
                95,
                TalentSkillProfile::DEFAULT_NON_MERC,
            );
        }
        _ => {}
    }

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    ch.creation_date = now_secs;
    ch.login_date = now_secs;

    ch.points = 0;
    ch.points_tot = server::points::calculate_points_tot(&ch);
    ch
}

/// Instantiates a template character's worn and carried items into free slots
/// in `items`, returning the list of `(item_slot, Item)` pairs created.
fn instantiate_bot_items(
    ch: &mut core::types::Character,
    char_slot: usize,
    item_templates: &[core::types::Item],
    items: &mut [core::types::Item],
    next_free_item: &mut usize,
) -> Vec<(usize, core::types::Item)> {
    let mut created = Vec::new();

    let mut alloc_from_template = |tmpl_id: u32| -> u32 {
        let tid = tmpl_id as usize;
        if tid == 0 || tid >= item_templates.len() || item_templates[tid].used == USE_EMPTY {
            return 0;
        }
        while *next_free_item < MAXITEM && items[*next_free_item].used != USE_EMPTY {
            *next_free_item += 1;
        }
        if *next_free_item >= MAXITEM {
            return 0;
        }
        let slot = *next_free_item;
        *next_free_item += 1;

        let mut item = item_templates[tid];
        item.used = USE_ACTIVE;
        item.temp = tid as u16;
        item.carried = char_slot as u16;
        item.x = 0;
        item.y = 0;
        items[slot] = item;
        created.push((slot, item));
        slot as u32
    };

    for i in 0..ch.item.len() {
        let tid = ch.item[i];
        ch.item[i] = if tid != 0 {
            alloc_from_template(tid)
        } else {
            0
        };
    }
    for i in 0..ch.worn.len() {
        let tid = ch.worn[i];
        ch.worn[i] = if tid != 0 {
            alloc_from_template(tid)
        } else {
            0
        };
    }

    created
}

/// Pre-provisions `count` end-game mortal bot accounts, API character records,
/// and pre-positioned gameplay characters/items directly in Valkey.
///
/// Idempotent per username: existing `{prefix}-{i}` accounts are left untouched.
fn cmd_seed_bots(count: usize, prefix: &str, email_domain: &str, class_spec: &str, sex_spec: &str) {
    let start = Instant::now();
    println!(
        "Seeding up to {count} end-game load-test bots into Valkey (prefix={prefix}, class={class_spec}, sex={sex_spec})..."
    );

    let mut con = valkey::connect().unwrap_or_else(|e| {
        eprintln!("Failed to connect to Valkey: {e}");
        process::exit(1);
    });

    let mut data = store::load_all(&mut con).unwrap_or_else(|e| {
        eprintln!("Failed to load world data from Valkey: {e}");
        process::exit(1);
    });

    // Build verified walkable spawn pools from the live map and monster templates.
    let pools = build_spawn_pools(&data.map, &data.character_templates);
    println!(
        "  Discovered walkable spawn anchors: town={}, hunting={}, explorer={}",
        pools.town.len(),
        pools.hunting.len(),
        pools.explorer.len()
    );

    // Collect banned substrings & template names so generated names match API validation.
    let bad_names_lc: Vec<String> = data
        .bad_names
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut reserved_names_lc: HashSet<String> = data
        .character_templates
        .iter()
        .filter(|c| c.used != USE_EMPTY)
        .map(|c| c.get_name().trim().to_ascii_lowercase())
        .collect();
    for ch in &data.characters {
        if ch.used != USE_EMPTY {
            reserved_names_lc.insert(ch.get_name().trim().to_ascii_lowercase());
        }
    }

    // Batch-check which bot usernames already exist in Valkey.
    let usernames_lc: Vec<String> = (0..count)
        .map(|i| format!("{prefix}-{i}").to_ascii_lowercase())
        .collect();
    let mut existing: Vec<bool> = Vec::with_capacity(count);
    for chunk in usernames_lc.chunks(500) {
        let mut pipe = redis::pipe();
        for uname in chunk {
            pipe.cmd("EXISTS").arg(account_username_key(uname));
        }
        let results: Vec<bool> = pipe.query(&mut con).unwrap_or_else(|e| {
            eprintln!("Valkey EXISTS check failed: {e}");
            process::exit(1);
        });
        existing.extend(results);
    }

    let missing_indices: Vec<usize> = existing
        .iter()
        .enumerate()
        .filter_map(|(i, &exists)| (!exists).then_some(i))
        .collect();

    if missing_indices.is_empty() {
        println!(
            "All {count} bot accounts for prefix '{prefix}' already exist in Valkey ({:.2?}).",
            start.elapsed()
        );
        return;
    }

    let to_create = missing_indices.len();
    let sex = bot_sex_for(sex_spec);

    // Reserve account and character ID blocks atomically.
    let last_account_id: u64 = con
        .incr(ACCOUNT_NEXT_ID_KEY, to_create as u64)
        .unwrap_or_else(|e| {
            eprintln!("Valkey INCR {ACCOUNT_NEXT_ID_KEY} failed: {e}");
            process::exit(1);
        });
    let first_account_id = last_account_id - to_create as u64 + 1;

    let last_char_id: u64 = con
        .incr(CHARACTER_NEXT_ID_KEY, to_create as u64)
        .unwrap_or_else(|e| {
            eprintln!("Valkey INCR {CHARACTER_NEXT_ID_KEY} failed: {e}");
            process::exit(1);
        });
    let first_char_id = last_char_id - to_create as u64 + 1;

    let mut next_free_char = 1usize;
    let mut next_free_item = 1usize;
    let mut rng = StdRng::seed_from_u64(0x5EED_B075);

    let mut game_kvs: Vec<(String, Vec<u8>)> = Vec::with_capacity(to_create * 6);
    let mut api_records: Vec<(
        u64,
        u64,
        u32,
        String,
        String,
        String,
        String,
        Class,
        u16,
        u8,
    )> = Vec::with_capacity(to_create);

    let mut persona_counts = [0usize; 4];

    for (offset, &bot_index) in missing_indices.iter().enumerate() {
        while next_free_char < MAXCHARS && data.characters[next_free_char].used != USE_EMPTY {
            next_free_char += 1;
        }
        if next_free_char >= MAXCHARS {
            eprintln!(
                "Error: ran out of free gameplay character slots (MAXCHARS={MAXCHARS}) after seeding {offset} bots."
            );
            process::exit(1);
        }
        let char_slot = next_free_char;
        next_free_char += 1;

        let account_id = first_account_id + offset as u64;
        let character_id = first_char_id + offset as u64;
        let username_lc = usernames_lc[bot_index].clone();
        let email_lc = format!("{username_lc}@{}", email_domain.trim().to_ascii_lowercase());
        let class = bot_class_for(class_spec, bot_index);
        let persona = seed_persona_for(bot_index);
        match persona {
            SeedPersona::Hunter => persona_counts[0] += 1,
            SeedPersona::TownSocial => persona_counts[1] += 1,
            SeedPersona::Explorer => persona_counts[2] += 1,
            SeedPersona::TownIdle => persona_counts[3] += 1,
        }
        let (spawn_x, spawn_y) = pools.pick(persona, bot_index);

        // Pick an acceptable unique name.
        let mut chosen_name = None;
        for attempt in 0..32u32 {
            let cand = bot_char_name_candidate(prefix, bot_index, attempt);
            let cand_lc = cand.to_ascii_lowercase();
            let hits_bad = bad_names_lc.iter().any(|bad| cand_lc.contains(bad));
            if !hits_bad && reserved_names_lc.insert(cand_lc) {
                chosen_name = Some(cand);
                break;
            }
        }
        let char_name = chosen_name.unwrap_or_else(|| {
            eprintln!("Error: unable to generate valid unique character name for bot {bot_index}");
            process::exit(1);
        });
        let description = format!("{char_name}, a seasoned adventurer.");

        let race = get_race_integer(sex == Sex::Male, class) as usize;
        let template = &data.character_templates[race];
        let mut ch = build_endgame_bot_character(
            template,
            race,
            &char_name,
            &description,
            class,
            spawn_x,
            spawn_y,
            &mut rng,
        );

        let created_items = instantiate_bot_items(
            &mut ch,
            char_slot,
            &data.item_templates,
            &mut data.items,
            &mut next_free_item,
        );

        data.characters[char_slot] = ch;
        let encoded_char = store::encode(&ch).unwrap_or_else(|e| {
            eprintln!("Failed to encode character slot {char_slot}: {e}");
            process::exit(1);
        });
        game_kvs.push((
            core::character_store::character_key(char_slot),
            encoded_char,
        ));
        for (item_slot, item) in created_items {
            let encoded_item = store::encode(&item).unwrap_or_else(|e| {
                eprintln!("Failed to encode item slot {item_slot}: {e}");
                process::exit(1);
            });
            game_kvs.push((core::item_store::item_key(item_slot), encoded_item));
        }

        let sprite_id = get_sprite_id_for_class_and_sex(class, sex) as u16;
        let rank_index = core::ranks::points2rank(ch.points_tot.max(0) as u32) as u8;
        api_records.push((
            account_id,
            character_id,
            char_slot as u32,
            username_lc,
            email_lc,
            char_name,
            description,
            class,
            sprite_id,
            rank_index,
        ));
    }

    // Persist gameplay characters + items via batched MSET.
    store::save_key_values(&mut con, &game_kvs, "seeded bot entities").unwrap_or_else(|e| {
        eprintln!("Failed to save seeded gameplay records to Valkey: {e}");
        process::exit(1);
    });

    // Update runtime globals counters.
    data.globals.character_cnt = data.characters[1..MAXCHARS]
        .iter()
        .filter(|c| c.used != USE_EMPTY)
        .count() as i32;
    data.globals.item_cnt = data.items[1..MAXITEM]
        .iter()
        .filter(|it| it.used != USE_EMPTY)
        .count() as i32;
    store::save_globals(&mut con, &data.globals).unwrap_or_else(|e| {
        eprintln!("Failed to save globals to Valkey: {e}");
        process::exit(1);
    });

    // Persist API account, character, name claim, and slot-owner keys in pipelines.
    for chunk in api_records.chunks(250) {
        let mut pipe = redis::pipe();
        for (
            account_id,
            character_id,
            server_id,
            username_lc,
            email_lc,
            char_name,
            description,
            class,
            sprite_id,
            rank_index,
        ) in chunk
        {
            pipe.cmd("SET")
                .arg(account_username_key(username_lc))
                .arg(*account_id)
                .ignore();
            pipe.cmd("SET")
                .arg(account_email_key(email_lc))
                .arg(*account_id)
                .ignore();
            pipe.cmd("HSET")
                .arg(account_key(*account_id))
                .arg("id")
                .arg(*account_id)
                .arg("email")
                .arg(email_lc)
                .arg("username")
                .arg(username_lc)
                .arg("password")
                .arg(SEEDED_BOT_PASSWORD_PHC)
                .ignore();
            pipe.cmd("SET")
                .arg(character_name_claim_key(&char_name.to_ascii_lowercase()))
                .arg(*character_id)
                .ignore();
            pipe.cmd("HSET")
                .arg(api_character_key(*character_id))
                .arg("account_id")
                .arg(*account_id)
                .arg("name")
                .arg(char_name)
                .arg("description")
                .arg(description)
                .arg("sex")
                .arg(sex as u32)
                .arg("class")
                .arg(*class as u32)
                .arg("selection_sprite_id")
                .arg(*sprite_id)
                .arg("server_id")
                .arg(*server_id)
                .arg("rank_index")
                .arg(*rank_index)
                .ignore();
            pipe.cmd("SADD")
                .arg(account_characters_set_key(*account_id))
                .arg(*character_id)
                .ignore();
            pipe.cmd("SET")
                .arg(character_slot_owner_key(*server_id))
                .arg(*character_id)
                .ignore();
        }
        pipe.query::<()>(&mut con).unwrap_or_else(|e| {
            eprintln!("Failed to persist seeded API account/character records: {e}");
            process::exit(1);
        });
    }

    println!(
        "Seeded {to_create} bots ({} already existed) in {:.2?}: hunters={}, town_social={}, explorers={}, town_idle={}, gameplay_keys={}.",
        count - to_create,
        start.elapsed(),
        persona_counts[0],
        persona_counts[1],
        persona_counts[2],
        persona_counts[3],
        game_kvs.len(),
    );
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal snapshot with one player character and one item they carry.
    ///
    /// The character sits at slot index `1` and has the `Player` flag set.  An
    /// item is placed at slot index `1`, marked as used, and referenced from the
    /// character's inventory.  A map tile also references the character via
    /// `ch`.
    fn minimal_snapshot_with_player() -> WorldSnapshot {
        let mut snapshot = WorldSnapshot::new(
            vec![
                core::types::v2::Map::default();
                core::constants::SERVER_MAPX as usize * core::constants::SERVER_MAPY as usize
            ],
            vec![core::types::v2::Item::default(); core::constants::MAXITEM],
            vec![core::types::v2::Item::default(); core::constants::MAXTITEM],
            vec![core::types::v2::Character::default(); core::constants::MAXCHARS],
            vec![core::types::v2::Character::default(); core::constants::MAXTCHARS],
            vec![core::types::v2::Effect::default(); core::constants::MAXEFFECT],
            core::types::v2::Global::default(),
            Vec::new(),
            Vec::new(),
            String::new(),
        );

        // Place a used item in slot 1, mark it as carried by the player, and
        // reference it from the character's inventory.
        snapshot.items[1].used = core::constants::USE_ACTIVE;
        snapshot.items[1].carried = 1;
        snapshot.characters[1].item[0] = 1;

        // Mark slot 1 as a player character.
        snapshot.characters[1].used = core::constants::USE_ACTIVE;
        snapshot.characters[1].flags = core::constants::CharacterFlags::Player.bits();
        core::string_operations::write_ascii_into_fixed(
            &mut snapshot.characters[1].name,
            "TestPlayer",
        );

        // Point a map tile at the character.
        snapshot.map[100].ch = 1;

        snapshot
    }

    /// `clear_player_characters` deletes the player slot, destroys their items,
    /// and clears map references.
    #[test]
    fn clear_players_removes_player_character() {
        let mut snapshot = minimal_snapshot_with_player();
        let stats = clear_player_characters(&mut snapshot);

        assert_eq!(stats.removed_players, 1);
        assert_eq!(snapshot.characters[1].used, core::constants::USE_EMPTY);
        assert_eq!(
            snapshot.characters[1].flags & core::constants::CharacterFlags::Player.bits(),
            0
        );
    }

    /// Items owned by removed player characters are destroyed.
    #[test]
    fn clear_players_destroys_carried_items() {
        let mut snapshot = minimal_snapshot_with_player();
        let stats = clear_player_characters(&mut snapshot);

        assert_eq!(stats.destroyed_items, 1);
        assert_eq!(snapshot.items[1].used, core::constants::USE_EMPTY);
    }

    /// Map tiles that referenced a removed player are zeroed.
    #[test]
    fn clear_players_clears_map_references() {
        let mut snapshot = minimal_snapshot_with_player();
        let stats = clear_player_characters(&mut snapshot);

        assert_eq!(stats.cleared_map_refs, 1);
        assert_eq!(snapshot.map[100].ch, 0);
    }

    /// `repair_mines` resets mid-stage walls and Stone Piles to the chain's
    /// full-wall template, leaving intact walls and carried items alone.
    #[test]
    fn repair_mines_resets_mined_tiles_to_full_wall() {
        let mut snapshot = minimal_snapshot_with_player();
        let mapx = core::constants::SERVER_MAPX as usize;
        // Chain: 10 (full wall, rebuild flag) -> 11 (damaged wall) -> 12 (stone pile).
        snapshot.item_templates[10].driver = 25;
        snapshot.item_templates[10].data = [11, 50, 8, 1, 0, 0, 0, 0, 0, 0];
        snapshot.item_templates[11].driver = 25;
        snapshot.item_templates[11].data = [12, 50, 7, 0, 0, 0, 0, 0, 0, 0];
        snapshot.item_templates[12].driver = 22;

        // (item idx, template, x, carried)
        for (idx, temp, x, carried) in [(2, 11, 5, 0), (3, 12, 6, 0), (4, 10, 7, 0), (5, 12, 8, 1)]
        {
            snapshot.items[idx] = snapshot.item_templates[temp];
            snapshot.items[idx].used = core::constants::USE_ACTIVE;
            snapshot.items[idx].temp = temp as u16;
            snapshot.items[idx].x = x;
            snapshot.items[idx].y = 3;
            snapshot.items[idx].carried = carried;
            if carried == 0 {
                snapshot.map[x as usize + 3 * mapx].it = idx as u32;
            }
        }

        assert_eq!(repair_mines(&mut snapshot), 2);
        for idx in [2, 3, 4] {
            assert_eq!(snapshot.items[idx].temp, 10);
            assert_eq!(snapshot.items[idx].data[1], 50);
        }
        assert_eq!(snapshot.items[2].x, 5);
        assert_eq!(snapshot.items[5].temp, 12);
        assert_eq!(repair_mines(&mut snapshot), 0);
    }

    /// A non-player character is left untouched by the sanitizer.
    #[test]
    fn clear_players_preserves_non_player_characters() {
        let mut snapshot = minimal_snapshot_with_player();
        snapshot.characters[2].used = core::constants::USE_ACTIVE;
        snapshot.characters[2].flags = 0; // not a player

        let stats = clear_player_characters(&mut snapshot);

        assert_eq!(stats.removed_players, 1);
        assert_eq!(snapshot.characters[2].used, core::constants::USE_ACTIVE);
    }

    /// `prepare_seed_snapshot` clears all characters (players, NPCs, and stale
    /// empty slots), destroys carried/grave/depot items, preserves map items
    /// while clearing spawner links, clears map refs/gfx and effects, and
    /// resets runtime globals while preserving world time and cap config.
    #[test]
    fn prepare_seed_clears_characters_links_effects_and_runtime_globals() {
        let mut snapshot = minimal_snapshot_with_player();
        let mapx = core::constants::SERVER_MAPX as usize;

        // Stale player remnant in empty slot 0.
        snapshot.characters[0].flags = core::constants::CharacterFlags::Player.bits();
        core::string_operations::write_ascii_into_fixed(&mut snapshot.characters[0].name, "Ghost");

        // Live NPC in slot 2 with a worn item in slot 2.
        snapshot.characters[2].used = core::constants::USE_ACTIVE;
        snapshot.characters[2].worn[0] = 2;
        snapshot.items[2].used = core::constants::USE_ACTIVE;
        snapshot.items[2].carried = 2;
        snapshot.map[200].ch = 2;
        snapshot.map[201].to_ch = 2;
        snapshot.map[202].flags |= core::constants::MF_GFX_EMAGIC;

        // Grave item (driver 7) placed on the map at (5, 3).
        let grave_tile = 5 + 3 * mapx;
        snapshot.items[3].used = core::constants::USE_ACTIVE;
        snapshot.items[3].driver = 7;
        snapshot.items[3].x = 5;
        snapshot.items[3].y = 3;
        snapshot.map[grave_tile].it = 3;

        // Pentagram spawner item (driver 33) on the map with a char back-link.
        let penta_tile = 6 + 3 * mapx;
        snapshot.items[4].used = core::constants::USE_ACTIVE;
        snapshot.items[4].driver = 33;
        snapshot.items[4].x = 6;
        snapshot.items[4].y = 3;
        snapshot.items[4].data[1] = 2;
        snapshot.map[penta_tile].it = 4;

        // Residual non-default empty item slot.
        snapshot.items[5].used = core::constants::USE_EMPTY;
        snapshot.items[5].temp = 99;

        // Active effect.
        snapshot.effects[1].used = core::constants::USE_ACTIVE;
        snapshot.effects[1].effect_type = 2;

        // Globals with runtime counters, dirty flag, and calendar/cap state.
        snapshot.globals.mdtime = 43200;
        snapshot.globals.mdday = 12;
        snapshot.globals.mdyear = 3;
        snapshot.globals.dlight = 255;
        snapshot.globals.cap = 150;
        snapshot.globals.flags = core::constants::GF_CAP | core::constants::GF_DIRTY | 1;
        snapshot.globals.character_cnt = 2;
        snapshot.globals.players_created = 10;
        snapshot.globals.npcs_created = 99;
        snapshot.globals.ticker = 123_456;
        snapshot.globals.uptime = 999_999;

        let stats = prepare_seed_snapshot(&mut snapshot);

        assert_eq!(stats.cleared_characters, 2);
        assert_eq!(stats.scrubbed_empty_characters, 1);
        assert_eq!(stats.destroyed_items, 3); // player item 1, NPC worn 2, grave 3
        assert_eq!(stats.scrubbed_empty_items, 1); // empty item 5
        assert_eq!(stats.cleared_spawner_links, 1);
        assert_eq!(stats.cleared_map_refs, 3); // tile 100 ch, tile 200 ch, tile 201 to_ch
        assert_eq!(stats.cleared_map_gfx, 1);
        assert_eq!(stats.cleared_effects, 1);
        assert_eq!(stats.remaining_items, 1); // pentagram 4

        assert!(
            snapshot
                .characters
                .iter()
                .all(|c| *c == core::types::v2::Character::default())
        );
        assert!(snapshot.depot_tabs.is_empty());
        assert_eq!(snapshot.items[1], core::types::v2::Item::default());
        assert_eq!(snapshot.items[2], core::types::v2::Item::default());
        assert_eq!(snapshot.items[3], core::types::v2::Item::default());
        assert_eq!(snapshot.map[grave_tile].it, 0);
        assert_eq!(snapshot.items[4].used, core::constants::USE_ACTIVE);
        assert_eq!(snapshot.items[4].data[1..4], [0, 0, 0]);
        assert_eq!(snapshot.items[5], core::types::v2::Item::default());
        assert_eq!(snapshot.map[202].flags & core::constants::MF_GFX_EMAGIC, 0);
        assert!(
            snapshot
                .effects
                .iter()
                .all(|fx| *fx == core::types::v2::Effect::default())
        );

        assert_eq!(snapshot.globals.mdtime, 43200);
        assert_eq!(snapshot.globals.mdday, 12);
        assert_eq!(snapshot.globals.mdyear, 3);
        assert_eq!(snapshot.globals.dlight, 255);
        assert_eq!(snapshot.globals.cap, 150);
        assert_eq!(snapshot.globals.flags, core::constants::GF_CAP);
        assert!(!snapshot.globals.is_dirty());
        assert_eq!(snapshot.globals.character_cnt, 0);
        assert_eq!(snapshot.globals.item_cnt, 1);
        assert_eq!(snapshot.globals.players_created, 0);
        assert_eq!(snapshot.globals.npcs_created, 0);
        assert_eq!(snapshot.globals.ticker, 0);
        assert_eq!(snapshot.globals.uptime, 0);
    }

    #[test]
    fn seed_persona_distribution_matches_55_20_15_10() {
        let mut counts = [0usize; 4];
        for i in 0..200 {
            match seed_persona_for(i) {
                SeedPersona::Hunter => counts[0] += 1,
                SeedPersona::TownSocial => counts[1] += 1,
                SeedPersona::Explorer => counts[2] += 1,
                SeedPersona::TownIdle => counts[3] += 1,
            }
        }
        assert_eq!(counts, [110, 40, 30, 20]);
    }

    #[test]
    fn build_endgame_bot_character_is_mortal_visible_and_high_tier() {
        let mut tmpl = core::types::Character::default();
        tmpl.used = USE_ACTIVE;
        tmpl.flags = CharacterFlags::Respawn.bits() | CharacterFlags::NewUser.bits();
        tmpl.kindred = (core::traits::KIN_TEMPLAR | core::traits::KIN_MALE) as i32;
        tmpl.attrib[0][SkillIndex::MaxValue as usize] = 100;
        tmpl.skill[core::skills::SK_WEAPON][SkillIndex::MaxValue as usize] = 100;
        let mut rng = StdRng::seed_from_u64(42);

        let ch = build_endgame_bot_character(
            &tmpl,
            3,
            "Loadtesta",
            "Loadtesta, a seasoned adventurer.",
            Class::Templar,
            534,
            493,
            &mut rng,
        );

        assert_eq!(ch.used, USE_NONACTIVE);
        assert_eq!(ch.flags, CharacterFlags::Player.bits());
        assert_eq!(ch.flags & CharacterFlags::God.bits(), 0);
        assert_eq!(ch.flags & CharacterFlags::Invisible.bits(), 0);
        assert_eq!(ch.flags & CharacterFlags::Immortal.bits(), 0);
        assert_eq!(ch.tavern_x, 534);
        assert_eq!(ch.tavern_y, 493);
        assert_eq!(ch.temple_x, 534);
        assert_eq!(ch.temple_y, 493);
        assert!(ch.hp[0] >= 550 && ch.a_hp == i32::from(ch.hp[0]) * 1000);
        assert!(ch.mana[0] >= 550 && ch.a_mana == i32::from(ch.mana[0]) * 1000);
        assert!(ch.skill[core::skills::SK_WEAPON][0] >= 100);
        assert!(ch.skill[SK_AURA_WAR_BANNER][0] >= 90);
        assert!(ch.creation_date > 0 && ch.login_date > 0);
        assert!(ch.points_tot > 0);
    }

    #[test]
    fn build_spawn_pools_discovers_town_and_hunting_walkable_tiles() {
        let mapx = SERVER_MAPX as usize;
        let mut map = vec![core::types::Map::default(); mapx * SERVER_MAPY as usize];
        // Open a 7x7 walkable patch in Aston (534, 493) and near a monster at (500, 300).
        for (cx, cy) in [(534usize, 493usize), (506usize, 300usize)] {
            for dy in 0..7 {
                for dx in 0..7 {
                    let idx = (cx - 3 + dx) + (cy - 3 + dy) * mapx;
                    map[idx].sprite = 1008;
                    map[idx].flags = 0;
                }
            }
        }
        let mut templates = vec![core::types::Character::default(); core::constants::MAXTCHARS];
        templates[10].used = USE_ACTIVE;
        templates[10].flags = CharacterFlags::Respawn.bits();
        templates[10].kindred = KIN_MONSTER as i32;
        templates[10].x = 500;
        templates[10].y = 300;

        let pools = build_spawn_pools(&map, &templates);
        assert!(!pools.town.is_empty(), "expected town spawn tiles");
        assert!(!pools.hunting.is_empty(), "expected hunting spawn tiles");
    }
}
