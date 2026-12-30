/// Valkey-backed persistence layer for game data.
///
/// Stores all game entities (map tiles, items, characters, effects, globals,
/// templates, and text data) as bincode-encoded blobs in Valkey, keyed per-entity.
///
/// Key schema:
/// - `game:map_chunk:{cx}:{cy}` — 256 map chunks of 64x64 tiles (bincode `Vec<Map>`)
/// - `game:item:{idx}`       — 98,304 item slots (bincode `Item`)
/// - `game:titem:{idx}`      — 4,548 item templates (bincode `Item`)
/// - `game:char:{idx}`       — 8,192 character slots (bincode `Character`)
/// - `game:tchar:{idx}`      — 4,548 character templates (bincode `Character`)
/// - `game:effect:{idx}`     — 4,096 effects (bincode `Effect`)
/// - `game:global`           — 1 global state (bincode `Global`)
/// - `game:badnames`         — 1 key (bincode `Vec<String>`)
/// - `game:badwords`         — 1 key (bincode `Vec<String>`)
/// - `game:motd`             — 1 key (UTF-8 string)
/// - `game:meta:version`     — schema version integer
use std::collections::BTreeMap;

use bincode::{Decode, Encode};
use core::character_store::CHARACTER_KEY_PREFIX;
use core::depot::DepotExtraTabs;
use core::item_store::ITEM_KEY_PREFIX;
use core::map_store::{
    MAP_CHUNK_BAND_TILES, MAP_CHUNK_KEY_PREFIX, MAP_CHUNKS_X, MAP_CHUNKS_Y, decode_map_chunk,
    encode_map_chunk, gather_chunk, map_chunk_key, scatter_chunk,
};
use core::template_store::META_VERSION_KEY;
use core::text_store::{BADNAMES_KEY, BADWORDS_KEY};
pub use core::world_store::DEPOT_TABS_KEY;
use core::world_store::{EFFECT_KEY_PREFIX, GLOBALS_KEY};
use redis::{Commands, Connection};

/// Current schema version written to the `game:meta:version` key.
///
/// Keep this aligned with the snapshot schema, because `world-snapshot import`
/// seeds this marker after writing snapshot data into Valkey.
const SCHEMA_VERSION: u32 = super::snapshot::SNAPSHOT_SCHEMA_VERSION;

/// Number of keys to batch in a single Redis pipeline round-trip.
///
/// Larger batches reduce network round-trips at the cost of higher
/// per-batch memory usage.  4 096 is a reasonable default that keeps
/// pipeline payloads well under typical TCP buffer limits.
const PIPELINE_BATCH_SIZE: usize = 4096;

// ---------------------------------------------------------------------------
//  Load helpers
// ---------------------------------------------------------------------------

/// Check whether game data has been seeded into Valkey.
///
/// Looks for the `game:meta:version` key to determine whether a prior
/// migration or server shutdown has written data.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(true)` if game data exists, `Ok(false)` otherwise.
/// * `Err` with a human-readable message on connection failure.
pub fn has_game_data(con: &mut Connection) -> Result<bool, String> {
    let exists: bool = con
        .exists(META_VERSION_KEY)
        .map_err(|e| format!("Valkey exists check failed: {e}"))?;
    Ok(exists)
}

/// Check whether Valkey contains semantically valid seeded game data.
///
/// This first checks the schema marker, then loads and validates the map so
/// corrupted volumes with an all-default map do not satisfy `--skip-if-seeded`.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(true)` if the schema marker and map sanity checks pass.
/// * `Ok(false)` if data is missing or fails semantic validation.
/// * `Err` with a human-readable message if the marker check fails.
pub fn has_valid_game_data(con: &mut Connection) -> Result<bool, String> {
    if !has_game_data(con)? {
        return Ok(false);
    }

    let map = match load_map(con) {
        Ok(map) => map,
        Err(e) => {
            log::warn!(
                "Valkey game data marker is present, but map validation could not load the map: {}",
                e
            );
            return Ok(false);
        }
    };

    match validate_loaded_map(&map) {
        Ok(non_default) => {
            log::info!(
                "Existing Valkey game data validated: {} map tiles ({} non-default).",
                map.len(),
                non_default
            );
            Ok(true)
        }
        Err(e) => {
            log::warn!(
                "Valkey game data marker is present, but map validation failed: {}",
                e
            );
            Ok(false)
        }
    }
}

/// Load a single bincode-encoded entity from a Valkey key.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
/// * `key` - The exact key to GET (e.g. `"game:global"`).
///
/// # Returns
///
/// * The decoded value `T`, or an `Err` describing the GET or decode failure.
pub fn load_entity<T: Decode<()>>(con: &mut Connection, key: &str) -> Result<T, String> {
    let bytes: Option<Vec<u8>> = con
        .get(key)
        .map_err(|e| format!("Valkey GET {key} failed: {e}"))?;
    let bytes = bytes.ok_or_else(|| format!("Missing key {key}"))?;

    let (val, _consumed) = bincode::decode_from_slice(&bytes, bincode::config::standard())
        .map_err(|e| format!("Decode {key}: {e}"))?;
    Ok(val)
}

/// Load a contiguous range of bincode-encoded entities from keys formatted
/// with a single integer index: `{prefix}{0..count}`.
///
/// Keys are fetched in `MGET` batches of [`PIPELINE_BATCH_SIZE`] to minimise
/// network round-trips and per-command overhead.
///
/// # Arguments
///
/// * `con`    - An open Redis/Valkey connection.
/// * `prefix` - Key prefix including trailing colon (e.g. `"game:item:"`).
/// * `count`  - Number of entities to load (`0..count`).
///
/// # Returns
///
/// * A `Vec<T>` of length `count`, or an `Err` if any key is missing or
///   cannot be decoded.
pub fn load_indexed_entities<T: Decode<()>>(
    con: &mut Connection,
    prefix: &str,
    count: usize,
) -> Result<Vec<T>, String> {
    let mut results: Vec<T> = Vec::with_capacity(count);

    for batch_start in (0..count).step_by(PIPELINE_BATCH_SIZE) {
        let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(count);
        let keys: Vec<String> = (batch_start..batch_end)
            .map(|idx| format!("{prefix}{idx}"))
            .collect();
        let batch_bytes: Vec<Option<Vec<u8>>> = redis::cmd("MGET")
            .arg(&keys)
            .query(con)
            .map_err(|e| format!("Valkey MGET {prefix}*: {e}"))?;

        for (rel_idx, bytes_opt) in batch_bytes.into_iter().enumerate() {
            let abs_idx = batch_start + rel_idx;
            let bytes = bytes_opt.ok_or_else(|| format!("Missing key {prefix}{abs_idx}"))?;
            let (val, _) = bincode::decode_from_slice(&bytes, bincode::config::standard())
                .map_err(|e| format!("Decode {prefix}{abs_idx}: {e}"))?;
            results.push(val);
        }
    }

    Ok(results)
}

/// Load all map tiles from `game:map_chunk:{cx}:{cy}` keys.
///
/// The world is stored as [`MAP_CHUNKS_X`] x [`MAP_CHUNKS_Y`] square chunks
/// (see [`core::map_store`]). Each `MGET` fetches one full-width band of
/// chunks, which is then scattered back into row-major order.
///
/// # Arguments
///
/// * `con` - An open Valkey connection.
///
/// # Returns
///
/// * A flat `Vec<Map>` in row-major order (`SERVER_MAPX * SERVER_MAPY`
///   tiles), or an `Err` if any chunk is missing or cannot be decoded.
pub fn load_map(con: &mut Connection) -> Result<Vec<core::types::Map>, String> {
    let mut map = vec![core::types::Map::default(); MAP_CHUNKS_Y * MAP_CHUNK_BAND_TILES];

    for (cy, band) in map.chunks_exact_mut(MAP_CHUNK_BAND_TILES).enumerate() {
        let keys: Vec<String> = (0..MAP_CHUNKS_X).map(|cx| map_chunk_key(cx, cy)).collect();
        let chunks: Vec<Option<Vec<u8>>> = redis::cmd("MGET")
            .arg(&keys)
            .query(con)
            .map_err(|e| format!("Valkey MGET {MAP_CHUNK_KEY_PREFIX}*:{cy}: {e}"))?;

        for (cx, bytes) in chunks.into_iter().enumerate() {
            let key = map_chunk_key(cx, cy);
            let bytes = bytes.ok_or_else(|| format!("Missing key {key}"))?;
            let tiles = decode_map_chunk(&bytes).map_err(|e| format!("Decode {key}: {e}"))?;
            scatter_chunk(band, cx, &tiles);
        }
    }

    Ok(map)
}

/// Count map tiles that differ from a completely empty/default tile.
///
/// A healthy world map has many non-default tiles because terrain sprites,
/// walls, flags, items, and occupants are persisted in the map chunks.
///
/// # Arguments
///
/// * `map` - Loaded map tiles in row-major order.
///
/// # Returns
///
/// * Number of tiles that are not [`core::types::Map::default`].
fn count_non_default_map_tiles(map: &[core::types::Map]) -> usize {
    let empty = core::types::Map::default();
    map.iter().filter(|tile| **tile != empty).count()
}

/// Validate that the loaded map contains actual world geometry.
///
/// This catches Valkey datasets where `game:meta:version` exists but the map
/// was accidentally seeded or saved as an all-default vector. Without this
/// guard the server can start, stream a black world to clients, and slowly
/// repopulate `map.ch` from character validation while leaving terrain absent.
///
/// # Arguments
///
/// * `map` - Loaded map tiles in row-major order.
///
/// # Returns
///
/// * `Ok(non_default_count)` when at least one tile contains data.
/// * `Err` with an operator-facing recovery hint when the map is empty.
fn validate_loaded_map(map: &[core::types::Map]) -> Result<usize, String> {
    let non_default = count_non_default_map_tiles(map);
    if non_default == 0 {
        return Err(
            "Loaded Valkey map contains zero non-default tiles; map chunk data appears empty or corrupt. Re-import a world snapshot with `world-snapshot import --force --input server/assets/world_seed.wsnap` before starting the server.".to_owned(),
        );
    }

    Ok(non_default)
}

// ---------------------------------------------------------------------------
//  Save helpers
// ---------------------------------------------------------------------------

/// Encode a value via bincode using the standard configuration.
///
/// # Arguments
///
/// * `val` - The value to encode.  Must implement `bincode::Encode`.
///
/// # Returns
///
/// * The encoded byte vector, or an `Err` with a human-readable message.
pub fn encode<T: Encode>(val: &T) -> Result<Vec<u8>, String> {
    bincode::encode_to_vec(val, bincode::config::standard()).map_err(|e| format!("Encode: {e}"))
}

/// Persist arbitrary `(key, bytes)` pairs using batched `MSET` commands.
///
/// # Arguments
///
/// * `con`     - An open Redis/Valkey connection.
/// * `entries` - Key-value pairs to write.
/// * `label`   - Context label included in error messages.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing any `MSET` failure.
pub fn save_key_values(
    con: &mut Connection,
    entries: &[(String, Vec<u8>)],
    label: &str,
) -> Result<(), String> {
    for batch in entries.chunks(PIPELINE_BATCH_SIZE) {
        let mut cmd = redis::cmd("MSET");
        for (key, bytes) in batch {
            cmd.arg(key).arg(bytes);
        }
        cmd.query::<()>(con)
            .map_err(|e| format!("Valkey MSET {label}: {e}"))?;
    }
    Ok(())
}

/// Save a contiguous slice of entities under `{prefix}{index}` keys.
///
/// Indices start at zero and increment sequentially.  Writes are batched
/// into `MSET` commands of [`PIPELINE_BATCH_SIZE`] pairs.
///
/// # Arguments
///
/// * `con`      - An open Redis/Valkey connection.
/// * `prefix`   - Key prefix including trailing colon (e.g. `"game:item:"`).
/// * `entities` - The slice of entities to persist.  Each element is
///   keyed as `{prefix}{slice_index}`.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the `MSET` or encode failure.
fn save_indexed_entities<T: Encode>(
    con: &mut Connection,
    prefix: &str,
    entities: &[T],
) -> Result<(), String> {
    save_indexed_entities_range(con, prefix, entities, 0)
}

/// Save a sub-range of entities under `{prefix}{start_index + offset}` keys.
///
/// This is the partial-write counterpart of [`save_indexed_entities`],
/// used by the background saver when persisting only a slice of items or
/// map tiles per tick.
///
/// # Arguments
///
/// * `con`         - An open Redis/Valkey connection.
/// * `prefix`      - Key prefix including trailing colon (e.g. `"game:item:"`).
/// * `entities`    - The slice of entities to persist.
/// * `start_index` - The absolute index assigned to `entities[0]`.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the `MSET` or encode failure.
pub fn save_indexed_entities_range<T: Encode>(
    con: &mut Connection,
    prefix: &str,
    entities: &[T],
    start_index: usize,
) -> Result<(), String> {
    for batch_start in (0..entities.len()).step_by(PIPELINE_BATCH_SIZE) {
        let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(entities.len());
        let mut cmd = redis::cmd("MSET");
        for (offset, entity) in entities[batch_start..batch_end].iter().enumerate() {
            let abs = start_index + batch_start + offset;
            let bytes = encode(entity)?;
            cmd.arg(format!("{prefix}{abs}")).arg(bytes);
        }
        cmd.query::<()>(con)
            .map_err(|e| format!("Valkey MSET {prefix}*: {e}"))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
//  Public load/save API
// ---------------------------------------------------------------------------

/// All game data loaded from Valkey, ready to populate a [`Repository`].
///
/// Returned by [`load_all`].  Each field corresponds to one of the
/// repository's in-memory data arrays (map, items, characters, etc.).
pub struct GameData {
    pub map: Vec<core::types::Map>,
    pub items: Vec<core::types::Item>,
    pub item_templates: Vec<core::types::Item>,
    pub characters: Vec<core::types::Character>,
    pub character_templates: Vec<core::types::Character>,
    pub effects: Vec<core::types::Effect>,
    pub globals: core::types::Global,
    pub bad_names: Vec<String>,
    pub bad_words: Vec<String>,
    pub message_of_the_day: String,
    pub depot_tabs: BTreeMap<u32, DepotExtraTabs>,
}

/// Load ALL game data from Valkey into a [`GameData`] struct.
///
/// Validates the schema version before loading.  Returns an error if
/// `game:meta:version` is absent (no data has been migrated yet) or if
/// any entity cannot be loaded/decoded.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * A fully populated [`GameData`] on success.
/// * `Err` with a human-readable message if the data is missing,
///   the schema version is unsupported, or a decode error occurs.
pub fn load_all(con: &mut Connection) -> Result<GameData, String> {
    if !has_game_data(con)? {
        return Err("No game data found in Valkey (game:meta:version missing). \
             Seed Valkey with world-snapshot import first."
            .to_owned());
    }

    let version: u32 = con
        .get(META_VERSION_KEY)
        .map_err(|e| format!("Valkey GET {META_VERSION_KEY}: {e}"))?;
    // Accept v3 datasets seamlessly: the only v4 addition is the optional
    // `game:depot_tabs` key, which defaults to empty when absent and is written
    // on subsequent saves.
    if version != SCHEMA_VERSION && version != 3 {
        return Err(format!(
            "Unsupported Valkey schema version {version} (expected {SCHEMA_VERSION})"
        ));
    }

    log::info!("Loading game data from Valkey (schema v{version})...");

    log::info!("  Loading map tiles...");
    let map = load_map(con)?;
    let non_default_map_tiles = validate_loaded_map(&map)?;
    log::info!(
        "  Loaded {} map tiles ({} non-default).",
        map.len(),
        non_default_map_tiles
    );

    log::info!("  Loading items...");
    let items =
        load_indexed_entities::<core::types::Item>(con, ITEM_KEY_PREFIX, core::constants::MAXITEM)?;
    log::info!("  Loaded {} items.", items.len());

    log::info!("  Loading item templates...");
    let item_templates = load_indexed_entities::<core::types::Item>(
        con,
        core::template_store::ITEM_TEMPLATE_KEY_PREFIX,
        core::template_store::ITEM_TEMPLATE_SLOT_COUNT,
    )?;
    log::info!("  Loaded {} item templates.", item_templates.len());

    log::info!("  Loading characters...");
    let characters = load_indexed_entities::<core::types::Character>(
        con,
        CHARACTER_KEY_PREFIX,
        core::constants::MAXCHARS,
    )?;
    log::info!("  Loaded {} characters.", characters.len());

    log::info!("  Loading character templates...");
    let character_templates = load_indexed_entities::<core::types::Character>(
        con,
        core::template_store::CHARACTER_TEMPLATE_KEY_PREFIX,
        core::template_store::CHARACTER_TEMPLATE_SLOT_COUNT,
    )?;
    log::info!(
        "  Loaded {} character templates.",
        character_templates.len()
    );

    log::info!("  Loading effects...");
    let effects = load_indexed_entities::<core::types::Effect>(
        con,
        EFFECT_KEY_PREFIX,
        core::constants::MAXEFFECT,
    )?;
    log::info!("  Loaded {} effects.", effects.len());

    log::info!("  Loading globals...");
    let globals: core::types::Global = load_entity(con, GLOBALS_KEY)?;
    log::info!("  Globals loaded.");

    log::info!("  Loading text data...");
    let bad_names: Vec<String> = load_entity(con, BADNAMES_KEY)?;
    let bad_words: Vec<String> = load_entity(con, BADWORDS_KEY)?;
    let message_of_the_day: String = con
        .get::<_, Option<String>>(core::motd::MOTD_KEY)
        .map_err(|e| format!("Valkey GET {}: {e}", core::motd::MOTD_KEY))?
        .unwrap_or_default();
    log::info!(
        "  Loaded {} bad names, {} bad words, motd ({} chars).",
        bad_names.len(),
        bad_words.len(),
        message_of_the_day.len()
    );

    let depot_tabs = load_depot_tabs(con)?;
    log::info!(
        "  Loaded extra depot tabs for {} character(s).",
        depot_tabs.len()
    );

    log::info!("Game data loaded from Valkey successfully.");

    Ok(GameData {
        map,
        items,
        item_templates,
        characters,
        character_templates,
        effects,
        globals,
        bad_names,
        bad_words,
        message_of_the_day,
        depot_tabs,
    })
}

/// Load per-character extra bank depot tabs from [`DEPOT_TABS_KEY`].
///
/// Returns an empty map when the key does not exist yet (e.g. migrating from a
/// v3 Valkey dataset).
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * Decoded map of character slot index to [`DepotExtraTabs`].
pub fn load_depot_tabs(con: &mut Connection) -> Result<BTreeMap<u32, DepotExtraTabs>, String> {
    let raw: Option<Vec<u8>> = con
        .get(DEPOT_TABS_KEY)
        .map_err(|e| format!("Valkey GET {DEPOT_TABS_KEY} failed: {e}"))?;
    match raw {
        Some(bytes) if !bytes.is_empty() => {
            let (tabs, _consumed) = bincode::decode_from_slice(&bytes, bincode::config::standard())
                .map_err(|e| format!("Decode {DEPOT_TABS_KEY}: {e}"))?;
            Ok(tabs)
        }
        _ => Ok(BTreeMap::new()),
    }
}

/// Save per-character extra bank depot tabs to [`DEPOT_TABS_KEY`].
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
/// * `depot_tabs` - Per-character extra depot tabs keyed by character slot index.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing encode/write failure.
pub fn save_depot_tabs(
    con: &mut Connection,
    depot_tabs: &BTreeMap<u32, DepotExtraTabs>,
) -> Result<(), String> {
    let bytes = encode(depot_tabs)?;
    con.set::<_, _, ()>(DEPOT_TABS_KEY, bytes)
        .map_err(|e| format!("Valkey SET {DEPOT_TABS_KEY}: {e}"))?;
    Ok(())
}

/// Save mutable runtime game data to Valkey, excluding templates.
///
/// This variant is intended for normal server operation/shutdown where
/// character and item templates are treated as immutable content and are not
/// rewritten by the live game server.
///
/// # Arguments
///
/// * `con`                - An open Redis/Valkey connection.
/// * `map`                - All map tiles in row-major order.
/// * `items`              - All item slots.
/// * `characters`         - All character slots.
/// * `effects`            - All effect slots.
/// * `globals`            - The single global state value.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing any pipeline/encode failure.
pub fn save_runtime_data(
    con: &mut Connection,
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &[core::types::Character],
    effects: &[core::types::Effect],
    globals: &core::types::Global,
    depot_tabs: &BTreeMap<u32, DepotExtraTabs>,
) -> Result<(), String> {
    log::info!("Saving runtime game data to Valkey (templates excluded)...");

    save_map(con, map)?;
    save_items(con, items)?;
    save_characters(con, characters)?;
    save_depot_tabs(con, depot_tabs)?;
    save_effects(con, effects)?;
    save_globals(con, globals)?;

    // Keep schema marker present for startup/migration checks.
    con.set::<_, _, ()>(META_VERSION_KEY, SCHEMA_VERSION)
        .map_err(|e| format!("Valkey SET {META_VERSION_KEY}: {e}"))?;

    log::info!("Runtime game data saved to Valkey successfully.");
    Ok(())
}

/// Load the badwords text-data list from Valkey.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(Vec<String>)` containing canonical badword entries.
/// * `Err(String)` if the key cannot be read or decoded.
pub fn load_bad_words(con: &mut Connection) -> Result<Vec<String>, String> {
    let bytes: Vec<u8> = con
        .get(core::text_store::BADWORDS_KEY)
        .map_err(|e| format!("Valkey GET {}: {e}", core::text_store::BADWORDS_KEY))?;
    core::text_store::decode_badwords(&bytes).map_err(|e| e.to_string())
}

/// Save all map tiles to Valkey under `game:map_chunk:{cx}:{cy}` keys.
///
/// Refuses to write an all-default map so a corrupt in-memory world can never
/// overwrite good persisted data.
///
/// # Arguments
///
/// * `con` - An open Valkey connection.
/// * `map` - All map tiles in row-major order.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_map(con: &mut Connection, map: &[core::types::Map]) -> Result<(), String> {
    let non_default = validate_loaded_map(map)?;

    log::info!(
        "  Saving {} map tiles ({} non-default)...",
        map.len(),
        non_default
    );
    save_map_range(con, map, 0)?;
    log::info!("  Map tiles saved.");
    Ok(())
}

/// Save a contiguous, chunk-aligned range of map tiles (by linear index).
///
/// Used by the background saver to persist half the map per cycle. The range
/// must cover whole bands of chunks: both `start_linear` and `map.len()` must
/// be multiples of [`MAP_CHUNK_BAND_TILES`].
///
/// # Arguments
///
/// * `con`          - An open Valkey connection.
/// * `map`          - The slice of map tiles to save.
/// * `start_linear` - The absolute linear index of `map[0]`.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing a misaligned range or a
///   pipeline/encode failure.
pub fn save_map_range(
    con: &mut Connection,
    map: &[core::types::Map],
    start_linear: usize,
) -> Result<(), String> {
    let first_cy = first_chunk_band(start_linear, map.len())?;

    for (offset, band) in map.chunks_exact(MAP_CHUNK_BAND_TILES).enumerate() {
        let cy = first_cy + offset;
        let mut cmd = redis::cmd("MSET");
        for cx in 0..MAP_CHUNKS_X {
            let bytes = encode_map_chunk(&gather_chunk(band, cx)).map_err(|e| e.to_string())?;
            cmd.arg(map_chunk_key(cx, cy)).arg(bytes);
        }
        cmd.query::<()>(con)
            .map_err(|e| format!("Valkey MSET {MAP_CHUNK_KEY_PREFIX}*:{cy}: {e}"))?;
    }
    Ok(())
}

/// Validate that a linear tile range covers whole chunk bands.
///
/// # Arguments
///
/// * `start_linear` - Absolute linear index of the first tile in the range.
/// * `len` - Number of tiles in the range.
///
/// # Returns
///
/// * `Ok(cy)` with the chunk row of the first band.
/// * `Err` when either bound is not a multiple of [`MAP_CHUNK_BAND_TILES`].
fn first_chunk_band(start_linear: usize, len: usize) -> Result<usize, String> {
    if !start_linear.is_multiple_of(MAP_CHUNK_BAND_TILES)
        || !len.is_multiple_of(MAP_CHUNK_BAND_TILES)
    {
        return Err(format!(
            "Map save range (start {start_linear}, len {len}) is not aligned to {MAP_CHUNK_BAND_TILES}-tile chunk bands"
        ));
    }
    Ok(start_linear / MAP_CHUNK_BAND_TILES)
}

/// Save all item slots to Valkey under `game:item:{idx}` keys.
///
/// # Arguments
///
/// * `con`   - An open Redis/Valkey connection.
/// * `items` - All item slots to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_items(con: &mut Connection, items: &[core::types::Item]) -> Result<(), String> {
    log::info!("  Saving {} items...", items.len());
    save_indexed_entities(con, ITEM_KEY_PREFIX, items)?;
    log::info!("  Items saved.");
    Ok(())
}

/// Save all character slots to Valkey under `game:char:{idx}` keys.
///
/// # Arguments
///
/// * `con`        - An open Redis/Valkey connection.
/// * `characters` - All character slots to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_characters(
    con: &mut Connection,
    characters: &[core::types::Character],
) -> Result<(), String> {
    log::info!("  Saving {} characters...", characters.len());
    save_indexed_entities(con, CHARACTER_KEY_PREFIX, characters)?;
    log::info!("  Characters saved.");
    Ok(())
}

/// Save all effect slots to Valkey under `game:effect:{idx}` keys.
///
/// # Arguments
///
/// * `con`     - An open Redis/Valkey connection.
/// * `effects` - All effect slots to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_effects(con: &mut Connection, effects: &[core::types::Effect]) -> Result<(), String> {
    log::info!("  Saving {} effects...", effects.len());
    save_indexed_entities(con, EFFECT_KEY_PREFIX, effects)?;
    log::info!("  Effects saved.");
    Ok(())
}

/// Save the single global state value to the `game:global` key.
///
/// # Arguments
///
/// * `con`     - An open Redis/Valkey connection.
/// * `globals` - The global state struct to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_globals(con: &mut Connection, globals: &core::types::Global) -> Result<(), String> {
    log::info!("  Saving globals...");
    let bytes = encode(globals)?;
    con.set::<_, _, ()>(GLOBALS_KEY, bytes)
        .map_err(|e| format!("Valkey SET {GLOBALS_KEY}: {e}"))?;
    log::info!("  Globals saved.");
    Ok(())
}

/// Publish the public live-status snapshot under
/// [`core::live_status_store::LIVE_STATUS_KEY`] with a short TTL so a dead
/// server disappears from the public API automatically.
///
/// # Arguments
///
/// * `con`    - An open Redis/Valkey connection.
/// * `status` - Snapshot to publish.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_live_status(
    con: &mut Connection,
    status: &core::live_status_store::LiveStatus,
) -> Result<(), String> {
    use core::live_status_store::{LIVE_STATUS_KEY, LIVE_STATUS_TTL_SECS};
    let bytes = status.to_bytes()?;
    con.set_ex::<_, _, ()>(LIVE_STATUS_KEY, bytes, LIVE_STATUS_TTL_SECS)
        .map_err(|e| format!("Valkey SETEX {LIVE_STATUS_KEY}: {e}"))
}

/// Remove the public live-status snapshot key
/// ([`core::live_status_store::LIVE_STATUS_KEY`]) from Valkey so the public API
/// reports the server offline immediately on clean shutdown rather than waiting
/// for the key's TTL to expire.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn clear_live_status(con: &mut Connection) -> Result<(), String> {
    use core::live_status_store::LIVE_STATUS_KEY;
    con.del::<_, ()>(LIVE_STATUS_KEY)
        .map_err(|e| format!("Valkey DEL {LIVE_STATUS_KEY}: {e}"))
}

/// Save text data (bad names, bad words, MOTD) to Valkey.
///
/// Bad-name and bad-word lists are bincode-encoded `Vec<String>` blobs.
/// The MOTD is stored as a plain UTF-8 string.
///
/// # Arguments
///
/// * `con`                - An open Redis/Valkey connection.
/// * `bad_names`          - List of banned player names.
/// * `bad_words`          - List of banned words.
/// * `message_of_the_day` - Server MOTD shown at login.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_text_data(
    con: &mut Connection,
    bad_names: &[String],
    bad_words: &[String],
    message_of_the_day: &str,
) -> Result<(), String> {
    log::info!("  Saving text data...");

    let bad_names_bytes = encode(&bad_names.to_vec())?;
    con.set::<_, _, ()>(BADNAMES_KEY, bad_names_bytes)
        .map_err(|e| format!("Valkey SET {BADNAMES_KEY}: {e}"))?;

    let bad_words_bytes = encode(&bad_words.to_vec())?;
    con.set::<_, _, ()>(BADWORDS_KEY, bad_words_bytes)
        .map_err(|e| format!("Valkey SET {BADWORDS_KEY}: {e}"))?;

    con.set::<_, _, ()>(core::motd::MOTD_KEY, message_of_the_day)
        .map_err(|e| format!("Valkey SET game:motd: {e}"))?;

    log::info!("  Text data saved.");
    Ok(())
}

/// Save all character template slots to Valkey under `game:tchar:{idx}` keys.
///
/// # Arguments
///
/// * `con`                 - An open Redis/Valkey connection.
/// * `character_templates` - All character template slots to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_character_templates(
    con: &mut Connection,
    character_templates: &[core::types::Character],
) -> Result<(), String> {
    log::info!(
        "  Saving {} character templates...",
        character_templates.len()
    );
    save_indexed_entities(
        con,
        core::template_store::CHARACTER_TEMPLATE_KEY_PREFIX,
        character_templates,
    )?;
    log::info!("  Character templates saved.");
    Ok(())
}

/// Save all item template slots to Valkey under `game:titem:{idx}` keys.
///
/// # Arguments
///
/// * `con`            - An open Redis/Valkey connection.
/// * `item_templates` - All item template slots to persist.
///
/// # Returns
///
/// * `Ok(())` on success, or an `Err` describing the failure.
pub fn save_item_templates(
    con: &mut Connection,
    item_templates: &[core::types::Item],
) -> Result<(), String> {
    log::info!("  Saving {} item templates...", item_templates.len());
    save_indexed_entities(
        con,
        core::template_store::ITEM_TEMPLATE_KEY_PREFIX,
        item_templates,
    )?;
    log::info!("  Item templates saved.");
    Ok(())
}

/// Load all item templates from Valkey without touching the rest of the
/// world snapshot.
///
/// Intended for the reload watcher path that swaps templates into a running
/// `GameState` without re-reading map/items/characters.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(Vec<Item>)` of length [`core::template_store::ITEM_TEMPLATE_SLOT_COUNT`].
/// * `Err(String)` on Valkey or decode failure.
pub fn load_item_templates(con: &mut Connection) -> Result<Vec<core::types::Item>, String> {
    load_indexed_entities::<core::types::Item>(
        con,
        core::template_store::ITEM_TEMPLATE_KEY_PREFIX,
        core::template_store::ITEM_TEMPLATE_SLOT_COUNT,
    )
}

/// Load all character templates from Valkey without touching the rest of the
/// world snapshot.
///
/// # Arguments
///
/// * `con` - An open Redis/Valkey connection.
///
/// # Returns
///
/// * `Ok(Vec<Character>)` of length [`core::template_store::CHARACTER_TEMPLATE_SLOT_COUNT`].
/// * `Err(String)` on Valkey or decode failure.
pub fn load_character_templates(
    con: &mut Connection,
) -> Result<Vec<core::types::Character>, String> {
    load_indexed_entities::<core::types::Character>(
        con,
        core::template_store::CHARACTER_TEMPLATE_KEY_PREFIX,
        core::template_store::CHARACTER_TEMPLATE_SLOT_COUNT,
    )
}

// ---------------------------------------------------------------------------
//  Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify that `SCHEMA_VERSION` matches the snapshot import marker.
    #[test]
    fn schema_version_matches_snapshot_schema() {
        const _: () = assert!(
            SCHEMA_VERSION == super::super::snapshot::SNAPSHOT_SCHEMA_VERSION,
            "SCHEMA_VERSION must match SNAPSHOT_SCHEMA_VERSION"
        );
    }

    /// Verify that `PIPELINE_BATCH_SIZE` is a power of two and non-zero.
    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn pipeline_batch_size_is_reasonable() {
        assert!(PIPELINE_BATCH_SIZE > 0);
        assert!(PIPELINE_BATCH_SIZE.is_power_of_two());
    }

    /// Round-trip encode/decode for a default `Map` tile.
    #[test]
    fn encode_decode_roundtrip_map() {
        let original = core::types::Map::default();
        let bytes = encode(&original).expect("encode Map");
        let (decoded, _): (core::types::Map, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard()).expect("decode Map");
        assert_eq!(original, decoded);
    }

    /// An all-default map should be rejected as corrupt seeded data.
    #[test]
    fn validate_loaded_map_rejects_all_default_tiles() {
        let map = vec![core::types::Map::default(); 4];

        let err = validate_loaded_map(&map).expect_err("default map should fail validation");

        assert!(err.contains("zero non-default tiles"));
    }

    /// A map with any real terrain data should pass validation.
    #[test]
    fn validate_loaded_map_accepts_non_default_tiles() {
        let mut map = vec![core::types::Map::default(); 4];
        map[2].sprite = 42;

        let count = validate_loaded_map(&map).expect("non-default map should validate");

        assert_eq!(count, 1);
    }

    /// Full map saves should reject corrupt all-default data before writing.
    #[test]
    fn save_map_validation_rejects_all_default_tiles() {
        let map = vec![core::types::Map::default(); 4];

        let err = validate_loaded_map(&map).expect_err("default map should fail validation");

        assert!(err.contains("world-snapshot import --force"));
    }

    /// Background-saver halves start on chunk bands; partial bands are rejected.
    #[test]
    fn first_chunk_band_requires_aligned_ranges() {
        let total = (core::constants::SERVER_MAPX * core::constants::SERVER_MAPY) as usize;
        assert_eq!(first_chunk_band(0, total / 2), Ok(0));
        assert_eq!(first_chunk_band(total / 2, total / 2), Ok(MAP_CHUNKS_Y / 2));
        assert!(first_chunk_band(1, MAP_CHUNK_BAND_TILES).is_err());
        assert!(first_chunk_band(0, MAP_CHUNK_BAND_TILES + 1).is_err());
    }

    /// Round-trip encode/decode for a default `Item`.
    #[test]
    fn encode_decode_roundtrip_item() {
        let original = core::types::Item::default();
        let bytes = encode(&original).expect("encode Item");
        let (decoded, _): (core::types::Item, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard()).expect("decode Item");
        assert_eq!(original, decoded);
    }

    /// Round-trip encode/decode for a default `Character`.
    #[test]
    fn encode_decode_roundtrip_character() {
        let original = core::types::Character::default();
        let bytes = encode(&original).expect("encode Character");
        let (decoded, _): (core::types::Character, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard())
                .expect("decode Character");
        assert_eq!(original, decoded);
    }

    /// Round-trip encode/decode for a default `Effect`.
    #[test]
    fn encode_decode_roundtrip_effect() {
        let original = core::types::Effect::default();
        let bytes = encode(&original).expect("encode Effect");
        let (decoded, _): (core::types::Effect, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard()).expect("decode Effect");
        assert_eq!(original, decoded);
    }

    /// Round-trip encode/decode for a default `Global`.
    #[test]
    fn encode_decode_roundtrip_global() {
        let original = core::types::Global::default();
        let bytes = encode(&original).expect("encode Global");
        let (decoded, _): (core::types::Global, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard()).expect("decode Global");
        assert_eq!(original, decoded);
    }

    /// Round-trip encode/decode for a `Vec<String>` (used for bad_names / bad_words).
    #[test]
    fn encode_decode_roundtrip_string_vec() {
        let original = vec!["alpha".to_owned(), "bravo".to_owned(), "charlie".to_owned()];
        let bytes = encode(&original).expect("encode Vec<String>");
        let (decoded, _): (Vec<String>, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard())
                .expect("decode Vec<String>");
        assert_eq!(original, decoded);
    }

    /// Encoding an empty `Vec<String>` should succeed and round-trip.
    #[test]
    fn encode_decode_roundtrip_empty_string_vec() {
        let original: Vec<String> = vec![];
        let bytes = encode(&original).expect("encode empty Vec<String>");
        let (decoded, _): (Vec<String>, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard())
                .expect("decode empty Vec<String>");
        assert_eq!(original, decoded);
    }
}
