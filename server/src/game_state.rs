use crate::path_finding::PathFinder;
use crate::server::ServerPlayer;

use core::constants::{CharacterFlags, ItemFlags, USE_EMPTY};
use core::talent_trees::total_points_spent;
use redis::Commands;
use std::collections::HashMap;

/// Runtime state for the Harakim Element Switching passive.
///
/// This is intentionally separate from spell items. Spell items may be used to
/// show a client icon, but the server tracks the actual last-cast element here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElementSwitchState {
    /// Last elemental spell type cast by the character.
    pub last_element: u32,
    /// Server tick at which this transient memory expires.
    pub expires_at_tick: i32,
}

/// Cached talent-derived percent bonuses that are too expensive to recompute
/// every tick from the packed talent bits (unlike the attribute/skill/armor
/// bonuses, which are cheap and recomputed directly in `really_update_char`).
///
/// Refreshed once per `really_update_char` call and read by `do_regenerate`,
/// spell resistance checks, and physical attack rolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TalentRuntimeBonuses {
    /// HP regeneration rate bonus from talents, in percent.
    pub hp_regen_percent: i32,
    /// Endurance regeneration rate bonus from talents, in percent.
    pub end_regen_percent: i32,
    /// Mana regeneration rate bonus from talents, in percent.
    pub mana_regen_percent: i32,
    /// Spell penetration bonus from talents, in percent.
    pub spell_penetration_percent: i32,
    /// Critical strike chance from talents, out of 100.
    pub crit_chance_percent: i32,
    /// Critical strike damage multiplier from talents, in percent.
    pub crit_damage_percent: i32,
}

/// Unified game state container for all server-side world data.
///
/// `GameState` consolidates data previously spread across three global
/// singletons (`Repository`, `State`, `PathFinder`) into a single owned
/// struct.  It is created in `main()` and threaded through the call chain
/// as `&mut GameState`, eliminating ~4,400 closure-based accessor calls
/// and all nested closure patterns.
///
/// # Lifecycle
///
/// ```text
/// main():
///   let mut gs = GameState::initialize()?;
///   server.initialize(&mut gs)?;
///   loop { server.tick(&mut gs); }
///   gs.shutdown();
/// ```
///
/// All persistence is backed by Valkey.  Use the `world-snapshot` binary to
/// export or import the complete world state as a portable `.wsnap` file.
use server::valkey::connection as valkey;
use server::valkey::store;
use server::valkey::tick_worker::{BanWriteRequest, TickValkeyClient};

/// The unified in-memory game state for the server.
///
/// Owns all world data (maps, items, characters, effects, globals), visibility
/// computation state, pathfinding state, and persistence metadata.  Created
/// once in `main()` via [`GameState::initialize`] and passed by mutable
/// reference throughout the server's call chain.
pub struct GameState {
    // -- World data (formerly Repository) --
    /// Map tiles indexed by `x + y * SERVER_MAPX`.
    pub map: Vec<core::types::Map>,
    /// All item instances (size `MAXITEM`).
    pub items: Vec<core::types::Item>,
    /// Item templates for creating/resetting items (size `MAXTITEM`).
    pub item_templates: Vec<core::types::Item>,
    /// All character instances — players and NPCs (size `MAXCHARS`).
    pub characters: Vec<core::types::Character>,
    /// Character templates for NPC spawning (size `MAXTCHARS`).
    pub character_templates: Vec<core::types::Character>,
    /// Transient/persistent world effects (size `MAXEFFECT`).
    pub effects: Vec<core::types::Effect>,
    /// Global server state (ticker, counters, flags, etc.).
    pub globals: core::types::Global,
    /// Transient conversations keyed by (player, speaker), never saved with world data.
    pub(crate) conversations: HashMap<(usize, usize), crate::dialogue::Conversation>,
    /// Per-character visibility information (size `MAXCHARS`).
    pub see_map: Vec<core::types::SeeMap>,
    /// Banned name patterns loaded from `badnames.txt`.
    pub bad_names: Vec<String>,
    /// Banned chat words loaded from `badwords.txt`.
    pub bad_words: Vec<String>,
    /// Message of the day text.
    pub message_of_the_day: String,
    /// Runtime ban list.
    pub ban_list: Vec<core::types::Ban>,

    // -- Network player slots --
    /// Per-connection player data (sockets, buffers, client-side caches).
    pub players: Vec<ServerPlayer>,

    // -- Counters (formerly Repository fields) --
    /// Tick at which the last population reset occurred.
    pub last_population_reset_tick: u32,
    /// Caller, action name, and tick of the last unconfirmed destructive creator command.
    pub pending_creator_confirm: Option<(usize, &'static str, u32)>,
    /// Ice cloak timing clock.
    pub ice_cloak_clock: u32,
    /// Item tick GC offset counter.
    pub item_tick_gc_off: u32,
    /// Item tick GC count accumulator.
    pub item_tick_gc_count: u32,
    /// Item tick expiration counter.
    pub item_tick_expire_counter: u32,
    /// Carry-over budget for legacy item-expire passes.
    ///
    /// Legacy item expiration was authored around 18 TPS with 4 expire passes
    /// per game tick. This accumulator allows us to preserve that same
    /// wall-clock pacing at any current `TICKS` value.
    pub item_tick_expire_budget: i32,

    // -- Visibility state (formerly State) --
    /// Scratch visibility buffer (underscore prefix preserved from original).
    pub _visi: [i8; core::constants::VISI_BUFFER_LEN],
    /// Whether `_visi`/`ox`/`oy` hold a reusable global see/go map; cleared
    /// by per-character lookups to keep the legacy invalidation.
    pub vis_is_global: bool,
    /// Cache miss counter for visibility lookups.
    pub see_miss: u64,
    /// Cache hit counter for visibility lookups.
    pub see_hit: u64,
    /// Current visibility origin X.
    pub ox: i32,
    /// Current visibility origin Y.
    pub oy: i32,
    /// Number of pentagram items needed for a quest completion.
    pub penta_needed: usize,

    /// Runtime-only landed primary-hit counters for talent passives.
    pub talent_primary_hit_counts: Vec<u8>,
    /// Runtime-only cache of talent-derived regen/penetration/crit percent
    /// bonuses, refreshed by `really_update_char`.
    pub talent_runtime: Vec<TalentRuntimeBonuses>,
    /// Runtime-only last-element state for the Harakim Element Switching passive.
    pub element_switch_states: HashMap<usize, ElementSwitchState>,
    /// Runtime-only per-area weather state, parallel to
    /// `core::weather_areas::AREA_WEATHER_PROFILES`.
    pub area_weather: Vec<crate::state::weather::AreaWeatherRuntime>,

    /// Runtime-only active aura sources keyed by character index.
    pub aura_states: HashMap<usize, crate::aura::AuraState>,

    // -- Labyrinth 9 --
    pub lab9: crate::lab9::Labyrinth9,

    // -- Pathfinding --
    /// A* pathfinder with pre-allocated node/visited buffers.
    pub pathfinder: PathFinder,

    // -- Persistence (private) --
    /// Set to `true` until loaded runtime data needs a final persistence pass.
    saved_cleanly: bool,

    // -- Runtime mode flags --
    /// When `true`, playtest-only commands such as `/equip` are available to all players.
    ///
    /// Enabled by passing `--playtest` on the command line.  Has no effect on
    /// normal gameplay behaviour outside of commands explicitly gated on this flag.
    pub playtest_mode: bool,

    /// God-mode activation password loaded from the `MAG_GOD_PASSWORD` environment variable.
    ///
    /// Any player who types this string in chat is immediately granted all god-level flags.
    /// The server refuses to start if this field is empty (i.e. the env var was not provided).
    pub god_password: String,

    /// Operator-scheduled shutdown/restart countdown (runtime only, not persisted).
    pub pending_shutdown: Option<crate::shutdown::PendingShutdown>,

    /// Non-blocking Valkey request sender installed by the server after startup.
    tick_valkey_client: Option<TickValkeyClient>,
}

impl GameState {
    const TIMER_MIGRATION_KEY: &'static str = "game:meta:timers_migrated_v1";
    const COMPLETION_SCRATCH_MIGRATION_KEY: &'static str = "game:meta:completion_future3_reset_v1";
    const QUEST_PROGRESS_MIGRATION_KEY: &'static str = "game:meta:quest_progress_future3_reset_v1";
    const QUEST_SUBITEM_MIGRATION_KEY: &'static str = "game:meta:quest_subitem_future3_reset_v1";

    /// Normalize MOTD text for safe client display.
    ///
    /// Applies the historical maximum length constraint to avoid client
    /// issues with oversized MOTD payloads.
    ///
    /// # Arguments
    ///
    /// * `message_of_the_day` - The raw MOTD string to normalize.
    ///
    /// # Returns
    ///
    /// * The MOTD string, truncated to 130 characters if necessary.
    pub fn normalize_message_of_the_day(mut message_of_the_day: String) -> String {
        let char_count = message_of_the_day.chars().count();
        if char_count > 130 {
            log::warn!(
                "Message of the day is too long ({} characters). Truncating to 130 characters.",
                char_count
            );
            message_of_the_day = message_of_the_day.chars().take(130).collect();
        }
        message_of_the_day
    }

    /// Create a new `GameState` initialized with default values.
    ///
    /// Allocates and initializes all in-memory collections with sizes based on
    /// constants (for example `MAXITEM`, `MAXCHARS`, `SERVER_MAPX` × `SERVER_MAPY`).
    ///
    /// # Returns
    ///
    /// * A freshly allocated `GameState` with all fields at their defaults.
    pub(crate) fn new() -> Self {
        Self {
            map: vec![
                core::types::Map::default();
                core::constants::SERVER_MAPX as usize * core::constants::SERVER_MAPY as usize
            ],
            items: vec![core::types::Item::default(); core::constants::MAXITEM],
            item_templates: vec![core::types::Item::default(); core::constants::MAXTITEM],
            characters: vec![core::types::Character::default(); core::constants::MAXCHARS],
            character_templates: vec![
                core::types::Character::default();
                core::constants::MAXTCHARS
            ],
            effects: vec![core::types::Effect::default(); core::constants::MAXEFFECT],
            globals: core::types::Global::default(),
            conversations: HashMap::new(),
            see_map: vec![core::types::SeeMap::default(); core::constants::MAXCHARS],
            bad_names: Vec::new(),
            bad_words: Vec::new(),
            message_of_the_day: String::new(),
            ban_list: Vec::new(),
            players: (0..core::constants::MAXPLAYER)
                .map(|_| ServerPlayer::new())
                .collect(),
            last_population_reset_tick: 0,
            pending_creator_confirm: None,
            ice_cloak_clock: 0,
            item_tick_gc_off: 0,
            item_tick_gc_count: 0,
            item_tick_expire_counter: 0,
            item_tick_expire_budget: 0,
            // Visibility state
            _visi: [0; core::constants::VISI_BUFFER_LEN],
            vis_is_global: true,
            see_miss: 0,
            see_hit: 0,
            ox: 0,
            oy: 0,
            penta_needed: 5,
            talent_primary_hit_counts: vec![0; core::constants::MAXCHARS],
            talent_runtime: vec![TalentRuntimeBonuses::default(); core::constants::MAXCHARS],
            element_switch_states: HashMap::new(),
            area_weather: vec![
                crate::state::weather::AreaWeatherRuntime::default();
                core::weather_areas::AREA_WEATHER_PROFILES.len()
            ],
            aura_states: HashMap::new(),
            // Labyrinth 9
            lab9: crate::lab9::Labyrinth9::new(),
            // Pathfinding
            pathfinder: PathFinder::new(),
            // Persistence is enabled only after Valkey data loads successfully.
            saved_cleanly: true,
            // Runtime mode flags
            playtest_mode: false,
            god_password: String::new(),
            pending_shutdown: None,
            tick_valkey_client: None,
        }
    }

    /// Removes expired Element Switching state entries.
    ///
    /// # Arguments
    ///
    /// * `current_tick` - Current server tick used as the expiry threshold.
    pub(crate) fn tick_element_switch_states(&mut self, current_tick: i32) {
        self.element_switch_states
            .retain(|_, state| state.expires_at_tick > current_tick);
    }

    /// Initialize a new `GameState` by loading all data from Valkey.
    ///
    /// Allocates the struct, connects to Valkey, and loads all world data.
    /// Returns the fully populated game state or an error if loading fails.
    ///
    /// Requires Valkey to have been seeded with `world-snapshot import` before
    /// the server starts.
    ///
    /// # Returns
    ///
    /// * `Ok(GameState)` on success.
    /// * `Err(String)` if the Valkey connection or data load fails.
    pub fn initialize() -> Result<GameState, String> {
        let mut gs = Self::new();
        gs.load_from_valkey()?;
        gs.saved_cleanly = false;
        Ok(gs)
    }

    /// Fetch the latest MOTD from Valkey for login-time display.
    ///
    /// Re-reads `game:motd` on each call so that operators can update the
    /// message without restarting the server.  Falls back to the
    /// boot-cached value if the Valkey read fails.
    ///
    /// # Returns
    ///
    /// * The current message of the day string.
    pub fn latest_message_of_the_day(&self) -> String {
        match valkey::load_message_of_the_day() {
            Ok(motd) => Self::normalize_message_of_the_day(motd),
            Err(error) => {
                log::warn!(
                    "Falling back to cached MOTD after Valkey read failure: {}",
                    error
                );
                self.message_of_the_day.clone()
            }
        }
    }

    /// Load all data from Valkey.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success.
    /// * `Err(String)` if the Valkey connection or load fails.
    fn load_from_valkey(&mut self) -> Result<(), String> {
        let mut con = valkey::connect()?;
        let mut data = store::load_all(&mut con)?;

        self.migrate_legacy_timer_data_once(&mut con, &mut data)?;
        self.migrate_completion_scratch_once(&mut con, &mut data)?;
        Self::migrate_quest_progress_scratch_once(
            &mut con,
            &mut data,
            Self::QUEST_PROGRESS_MIGRATION_KEY,
            &[
                crate::quest_completion::QUEST_STARTED_IDX,
                crate::quest_completion::QUEST_ITEM_OBTAINED_IDX,
            ],
        )?;
        Self::migrate_quest_progress_scratch_once(
            &mut con,
            &mut data,
            Self::QUEST_SUBITEM_MIGRATION_KEY,
            &[crate::quest_completion::QUEST_SUBITEM_OBTAINED_IDX],
        )?;

        self.map = data.map;
        self.items = data.items;
        self.item_templates = data.item_templates;
        self.characters = data.characters;
        self.character_templates = data.character_templates;
        self.effects = data.effects;
        self.globals = data.globals;
        self.bad_names = data.bad_names;
        self.bad_words = data.bad_words;
        self.message_of_the_day = data.message_of_the_day;

        self.mark_talent_characters_for_stat_recompute();

        log::info!(
            "Globals data: dirty={}, character_cnt={}, ticker={}, fullmoon={}, newmoon={}, unique={}, cap={}",
            self.globals.is_dirty(),
            self.globals.character_cnt,
            self.globals.ticker,
            self.globals.fullmoon,
            self.globals.newmoon,
            self.globals.unique,
            self.globals.cap
        );

        Ok(())
    }

    /// Performs a one-time migration that rescales persisted legacy spell/item
    /// countdown timers from 18 TPS units to current TPS units.
    ///
    /// # Arguments
    ///
    /// * `con` - Open Valkey connection used to read/write migration marker.
    /// * `data` - Loaded snapshot data that may need timer normalization.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if migration is complete or already applied.
    /// * `Err(String)` if marker read/write fails.
    fn migrate_legacy_timer_data_once(
        &self,
        con: &mut redis::Connection,
        data: &mut store::GameData,
    ) -> Result<(), String> {
        let already_migrated: bool = con
            .exists(Self::TIMER_MIGRATION_KEY)
            .map_err(|e| format!("Valkey EXISTS {}: {e}", Self::TIMER_MIGRATION_KEY))?;

        if already_migrated {
            return Ok(());
        }

        // TODO: We will eventually want to take this migration out once we are updating the templates
        let runtime_count = Self::normalize_legacy_runtime_item_timers(&mut data.items);
        let template_count = Self::normalize_legacy_spell_template_timers(&mut data.item_templates);

        con.set::<_, _, ()>(Self::TIMER_MIGRATION_KEY, 1)
            .map_err(|e| format!("Valkey SET {}: {e}", Self::TIMER_MIGRATION_KEY))?;

        log::info!(
            "Applied timer migration v1: normalized {} runtime items and {} item templates",
            runtime_count,
            template_count
        );

        Ok(())
    }

    /// Performs a one-time migration that zeroes `Character::future3[0]` and
    /// `future3[1]`, the two slots newly repurposed for Journal completion
    /// tracking (pentagram solve count / quest completion bitset).
    ///
    /// `future3` was undocumented legacy expansion space in the original C
    /// server and was never guaranteed to contain zeroed bytes for
    /// already-persisted characters, so existing saves can carry meaningless
    /// leftover values in these slots. This migration clears them exactly
    /// once so completion tracking starts from a known-good baseline.
    ///
    /// # Arguments
    ///
    /// * `con` - Open Valkey connection used to read/write migration marker.
    /// * `data` - Loaded snapshot data that may need scratch-slot clearing.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if migration is complete or already applied.
    /// * `Err(String)` if marker read/write fails.
    fn migrate_completion_scratch_once(
        &self,
        con: &mut redis::Connection,
        data: &mut store::GameData,
    ) -> Result<(), String> {
        let already_migrated: bool =
            con.exists(Self::COMPLETION_SCRATCH_MIGRATION_KEY)
                .map_err(|e| {
                    format!(
                        "Valkey EXISTS {}: {e}",
                        Self::COMPLETION_SCRATCH_MIGRATION_KEY
                    )
                })?;

        if already_migrated {
            return Ok(());
        }

        let changed = Self::clear_completion_scratch_slots(&mut data.characters);

        con.set::<_, _, ()>(Self::COMPLETION_SCRATCH_MIGRATION_KEY, 1)
            .map_err(|e| format!("Valkey SET {}: {e}", Self::COMPLETION_SCRATCH_MIGRATION_KEY))?;

        log::info!(
            "Applied completion-scratch migration v1: cleared future3[0..2] on {} characters",
            changed
        );

        Ok(())
    }

    /// Performs a one-time migration (marked by `key`) that zeroes quest
    /// progress bitsets in `future3` (see [`crate::quest_completion`]).
    ///
    /// Characters copied from templates during a race change inherited
    /// template garbage in these previously unused slots, which would show
    /// up as bogus quest progress. Each newly used slot gets its own `key` so
    /// earlier slots' real progress is never cleared again.
    ///
    /// # Arguments
    ///
    /// * `con` - Open Valkey connection used to read/write migration marker.
    /// * `data` - Loaded snapshot data whose characters are cleared.
    /// * `key` - Valkey marker key recording that this migration ran.
    /// * `slots` - `future3` indices to zero.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if migration is complete or already applied.
    /// * `Err(String)` if marker read/write fails.
    fn migrate_quest_progress_scratch_once(
        con: &mut redis::Connection,
        data: &mut store::GameData,
        key: &str,
        slots: &[usize],
    ) -> Result<(), String> {
        let already_migrated: bool = con
            .exists(key)
            .map_err(|e| format!("Valkey EXISTS {key}: {e}"))?;
        if already_migrated {
            return Ok(());
        }

        let changed = Self::clear_quest_progress_slots(&mut data.characters, slots);
        con.set::<_, _, ()>(key, 1)
            .map_err(|e| format!("Valkey SET {key}: {e}"))?;
        log::info!(
            "Applied quest-progress migration {key}: cleared future3{slots:?} on {changed} characters"
        );
        Ok(())
    }

    /// Zeroes the given `future3` slots on every non-empty character.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character slots to clear in-place.
    /// * `slots` - `future3` indices to zero.
    ///
    /// # Returns
    ///
    /// * Number of characters that had a nonzero value cleared.
    pub(crate) fn clear_quest_progress_slots(
        characters: &mut [core::types::Character],
        slots: &[usize],
    ) -> usize {
        let mut changed = 0usize;
        for character in characters.iter_mut().filter(|c| c.used != USE_EMPTY) {
            if slots.iter().any(|&i| character.future3[i] != 0) {
                slots.iter().for_each(|&i| character.future3[i] = 0);
                changed += 1;
            }
        }
        changed
    }

    /// Zeroes `future3[0]` and `future3[1]` on every non-empty character that
    /// has a nonzero value in either slot.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character slots to clear in-place.
    ///
    /// # Returns
    ///
    /// * Number of characters that had a nonzero value cleared.
    pub(crate) fn clear_completion_scratch_slots(
        characters: &mut [core::types::Character],
    ) -> usize {
        let mut changed = 0usize;
        for character in characters.iter_mut() {
            if character.used == USE_EMPTY {
                continue;
            }
            for i in 0..character.future3.len() {
                if character.future3[i] != 0 {
                    character.future3[i] = 0;
                    changed += 1;
                }
            }
        }
        changed
    }

    /// Normalizes runtime item timers that represent active countdown-based spell effects.
    ///
    /// # Arguments
    ///
    /// * `items` - Runtime item slots to normalize in-place.
    ///
    /// # Returns
    ///
    /// * Number of items modified.
    pub(crate) fn normalize_legacy_runtime_item_timers(items: &mut [core::types::Item]) -> usize {
        let mut changed = 0usize;

        for item in items.iter_mut() {
            if item.used == USE_EMPTY {
                continue;
            }
            if (item.flags & ItemFlags::IF_SPELL.bits()) == 0 {
                continue;
            }

            let mut item_changed = false;

            if item.duration > 0 {
                item.duration = core::constants::scale_legacy_ticks_u32(item.duration);
                item_changed = true;
            }

            if item.active > 0 && item.active != u32::MAX {
                item.active = core::constants::scale_legacy_ticks_u32(item.active);
                item_changed = true;
            }

            if item_changed {
                changed += 1;
            }
        }

        changed
    }

    /// Normalizes spell-related item-template timers from legacy 18 TPS units.
    ///
    /// # Arguments
    ///
    /// * `item_templates` - Item templates to normalize in-place.
    ///
    /// # Returns
    ///
    /// * Number of templates modified.
    pub(crate) fn normalize_legacy_spell_template_timers(
        item_templates: &mut [core::types::Item],
    ) -> usize {
        let mut changed = 0usize;

        for template in item_templates.iter_mut() {
            if template.used == USE_EMPTY {
                continue;
            }
            if (template.flags & ItemFlags::IF_SPELL.bits()) == 0 {
                continue;
            }
            if template.duration == 0 {
                continue;
            }

            template.duration = core::constants::scale_legacy_ticks_u32(template.duration);
            changed += 1;
        }

        changed
    }

    /// Mark loaded characters with learned talents for one stat recompute.
    ///
    /// Talent effects are derived from the persisted talent bitset. Setting the
    /// update flag after loading ensures a clean server restart recalculates
    /// those bonuses from current base stats even if the saved total fields are
    /// stale. This intentionally does not set `SaveMe`; the recompute itself
    /// will decide whether normal runtime state needs persistence later.
    fn mark_talent_characters_for_stat_recompute(&mut self) {
        for character in &mut self.characters {
            if character.used == USE_EMPTY {
                continue;
            }
            if total_points_spent(&character.future1) > 0 {
                character.flags |= CharacterFlags::Update.bits();
            }
        }
    }

    /// Save mutable runtime game data to Valkey.
    ///
    /// Bad names, bad words, and MOTD are externally-managed content and are
    /// intentionally excluded from runtime saves.  Use `world-snapshot import`
    /// to update them.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success.
    /// * `Err(String)` if the Valkey connection or save fails.
    pub fn save(&mut self) -> Result<(), String> {
        self.save_to_valkey()
    }

    /// Save all mutable runtime game data to Valkey.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success.
    /// * `Err(String)` if the Valkey connection or save fails.
    fn save_to_valkey(&self) -> Result<(), String> {
        let mut con = valkey::connect()?;
        store::save_runtime_data(
            &mut con,
            &self.map,
            &self.items,
            &self.characters,
            &self.effects,
            &self.globals,
        )
    }

    /// Mirror an online character's selection metadata into its API-side record.
    ///
    /// The character-selection screen renders class, sex, portrait sprite, and
    /// rank sigil from the `character:{id}` hash owned by the API service, but
    /// gameplay holds the authoritative values. They therefore have to be pushed
    /// back whenever they change (rank-up, class rebuild) and again on
    /// logout/shutdown, otherwise the selection screen keeps showing a stale rank.
    ///
    /// Failures are logged and swallowed: selection metadata is cosmetic and must
    /// never break the tick loop or a logout.
    ///
    /// # Arguments
    ///
    /// * `cn` - Live gameplay character slot whose metadata should be mirrored.
    pub(crate) fn sync_character_selection_metadata(&self, cn: usize) {
        if !core::types::Character::is_sane_character(cn) {
            return;
        }

        let player_id = self.characters[cn].player;
        if player_id <= 0 {
            return;
        }

        let player_id = player_id as usize;
        if player_id >= core::constants::MAXPLAYER || player_id >= self.players.len() {
            return;
        }

        let api_character_id = self.players[player_id].api_character_id;
        if api_character_id == 0 {
            return;
        }

        let Some(client) = self.tick_valkey_client.as_ref() else {
            log::warn!(
                "Cannot queue selection metadata for live character {} (api id {}): Valkey worker unavailable",
                cn,
                api_character_id
            );
            return;
        };

        if client
            .submit_selection_metadata(api_character_id, self.characters[cn])
            .is_err()
        {
            log::warn!(
                "Failed to queue selection metadata for live character {} (api id {})",
                cn,
                api_character_id
            );
        }
    }

    /// Install the non-blocking Valkey client used by gameplay persistence.
    ///
    /// # Arguments
    ///
    /// * `client` - Request sender owned by the server's Valkey worker.
    pub(crate) fn set_tick_valkey_client(&mut self, client: TickValkeyClient) {
        self.tick_valkey_client = Some(client);
    }

    /// Queue a durable ban operation without waiting for Valkey.
    ///
    /// # Arguments
    ///
    /// * `request` - Ban operation and the issuing character context.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the worker accepted the request.
    /// * `Err(request)` when the worker is unavailable.
    pub(crate) fn submit_ban_write(
        &self,
        request: BanWriteRequest,
    ) -> Result<(), Box<BanWriteRequest>> {
        let Some(client) = self.tick_valkey_client.as_ref() else {
            return Err(Box::new(request));
        };
        client.submit_ban_write(request)
    }

    /// Queue deletion of the API character record linked to gameplay slot `cn`.
    ///
    /// Must be called whenever the server erases a slot that may belong to a
    /// player (expiry, invalid data), *before* the slot can be recycled by
    /// `God::create_char`. Failures are logged; the login path independently
    /// rejects stale links, so a missed delete only leaves a ghost entry on
    /// the character-selection screen.
    ///
    /// # Arguments
    ///
    /// * `cn` - Gameplay character slot being erased.
    pub(crate) fn erase_api_character_slot(&self, cn: usize) {
        let Some(client) = self.tick_valkey_client.as_ref() else {
            log::warn!("Cannot queue API unlink for erased slot {cn}: Valkey worker unavailable");
            return;
        };
        if client.submit_erase_character_slot(cn as u32).is_err() {
            log::warn!("Failed to queue API unlink for erased slot {cn}");
        }
    }

    /// Queue deletion of an API character record whose gameplay slot is gone
    /// or now belongs to someone else.
    ///
    /// # Arguments
    ///
    /// * `character_id` - API-side character identifier.
    pub(crate) fn delete_api_character(&self, character_id: u64) {
        let Some(client) = self.tick_valkey_client.as_ref() else {
            log::warn!(
                "Cannot queue deletion of API character {character_id}: Valkey worker unavailable"
            );
            return;
        };
        if client.submit_delete_api_character(character_id).is_err() {
            log::warn!("Failed to queue deletion of API character {character_id}");
        }
    }

    /// Perform a clean shutdown of the game state by clearing the dirty flag
    /// and saving all data to Valkey.
    pub fn shutdown(&mut self) {
        self.globals.set_dirty(false);
        if let Err(e) = self.save() {
            log::error!("Failed to save game state during shutdown: {}", e);
        } else {
            self.saved_cleanly = true;
            log::info!("GameState saved cleanly in shutdown()");
        }
    }
}

impl Drop for GameState {
    /// Safety-net save on drop if `shutdown()` was not called.
    ///
    /// If persistence has not been activated yet or `shutdown()` already
    /// performed a clean save, the drop is a no-op. Otherwise it attempts a
    /// last-ditch save to avoid data loss.
    fn drop(&mut self) {
        if self.saved_cleanly {
            log::info!("GameState drop: no pending persistence save, skipping.");
            return;
        }

        self.globals.set_dirty(false);
        if let Err(e) = self.save() {
            log::error!("Failed to save game state on drop: {}", e);
        } else {
            self.saved_cleanly = true;
            log::info!("GameState saved cleanly on drop.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_motd_short_unchanged() {
        let input = "Hello world!".to_owned();
        let result = GameState::normalize_message_of_the_day(input.clone());
        assert_eq!(result, input);
    }

    #[test]
    fn normalize_motd_exactly_130_unchanged() {
        let input: String = "A".repeat(130);
        let result = GameState::normalize_message_of_the_day(input.clone());
        assert_eq!(result, input);
    }

    #[test]
    fn normalize_motd_truncates_at_131() {
        let input: String = "B".repeat(200);
        let result = GameState::normalize_message_of_the_day(input);
        assert_eq!(result.chars().count(), 130);
        assert!(result.chars().all(|c| c == 'B'));
    }

    #[test]
    fn normalize_motd_empty() {
        let result = GameState::normalize_message_of_the_day(String::new());
        assert_eq!(result, "");
    }

    #[test]
    fn normalize_legacy_runtime_item_timers_scales_spell_items_only() {
        let mut items = vec![core::types::Item::default(); 4];

        items[1].used = core::constants::USE_ACTIVE;
        items[1].flags = core::constants::ItemFlags::IF_SPELL.bits();
        items[1].duration = 180;
        items[1].active = 90;

        items[2].used = core::constants::USE_ACTIVE;
        items[2].duration = 180;
        items[2].active = 90;

        items[3].used = core::constants::USE_ACTIVE;
        items[3].flags = core::constants::ItemFlags::IF_SPELL.bits();
        items[3].duration = 0;
        items[3].active = u32::MAX;

        let changed = GameState::normalize_legacy_runtime_item_timers(&mut items);
        assert_eq!(changed, 1);
        assert_eq!(items[1].duration, 360);
        assert_eq!(items[1].active, 180);
        assert_eq!(items[2].duration, 180);
        assert_eq!(items[2].active, 90);
        assert_eq!(items[3].duration, 0);
        assert_eq!(items[3].active, u32::MAX);
    }

    #[test]
    fn normalize_legacy_spell_template_timers_scales_spell_templates_only() {
        let mut templates = vec![core::types::Item::default(); 3];

        templates[1].used = core::constants::USE_ACTIVE;
        templates[1].flags = core::constants::ItemFlags::IF_SPELL.bits();
        templates[1].duration = 180;

        templates[2].used = core::constants::USE_ACTIVE;
        templates[2].duration = 180;

        let changed = GameState::normalize_legacy_spell_template_timers(&mut templates);
        assert_eq!(changed, 1);
        assert_eq!(templates[1].duration, 360);
        assert_eq!(templates[2].duration, 180);
    }

    #[test]
    fn clear_quest_progress_slots_only_touches_quest_slots_of_used_characters() {
        let mut characters = vec![core::types::Character::default(); 2];
        characters[0].used = core::constants::USE_ACTIVE;
        characters[0].future3 = [5; 12];
        // Empty slot: left untouched.
        characters[1].future3[7] = 9;

        assert_eq!(
            GameState::clear_quest_progress_slots(&mut characters, &[7, 8]),
            1
        );
        let mut expected = [5; 12];
        expected[7] = 0;
        expected[8] = 0;
        assert_eq!(characters[0].future3, expected);
        assert_eq!(characters[1].future3[7], 9);
    }

    #[test]
    fn clear_completion_scratch_slots_zeroes_nonzero_used_characters_only() {
        let mut characters = vec![core::types::Character::default(); 3];

        characters[0].used = core::constants::USE_ACTIVE;
        characters[0].future3[0] = 83_886_080;
        characters[0].future3[1] = 42;

        // Empty slot with garbage should be left untouched (nothing to migrate).
        characters[1].future3[0] = 7;

        // Used but already-zeroed character should not be counted as changed.
        characters[2].used = core::constants::USE_ACTIVE;

        let changed = GameState::clear_completion_scratch_slots(&mut characters);

        // The helper returns the number of cleared *slots*, not characters.
        // Character 0 has both future3[0] and future3[1] non-zero.
        assert_eq!(changed, 2);
        assert_eq!(characters[0].future3[0], 0);
        assert_eq!(characters[0].future3[1], 0);
        assert_eq!(characters[1].future3[0], 7);
        assert_eq!(characters[2].future3[0], 0);
    }
}
