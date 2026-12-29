pub use mag_core::quests::CompletionSnapshot;
use mag_core::{
    circular_buffer::CircularBuffer,
    constants::{MAX_SPEEDTAB_INDEX, MF_BANK, TICKS, TILEX, TILEY},
    logout_reasons::get_exit_reason,
    server_commands::{ItemCountArea, ServerCommand, ServerCommandData, ServerCommandType},
    types::ClientPlayer,
};

use crate::{
    game_map::GameMap,
    types::{log_message::LogMessage, look::Look},
};

/// Central per-character gameplay state on the client side.
///
/// Owns the visible tile map, look/shop panels, character stats, the chat log,
/// and all incremental state streamed from the server via `ServerCommand`s.
/// A new instance is created each time the player enters the game and is
/// dropped when they disconnect.
pub struct PlayerState {
    map: GameMap,
    /// Staging buffer for the Look1–6 sequence currently being received.
    /// Committed to `look_target` at Look5 termination only when the sequence
    /// is user-initiated (autoflag == 0).
    incoming_look: Look,
    look_target: Look,
    shop_target: Look,
    message_log: CircularBuffer<LogMessage>,
    should_show_look: bool,
    should_show_shop: bool,
    /// `true` when the currently open shop is a corpse grave, not a depot.
    shop_is_grave: bool,
    /// `true` when the open depot was opened on a bank tile, so stepping off
    /// bank tiles closes it. Gods may open the depot anywhere, which leaves
    /// this `false`.
    depot_needs_bank: bool,
    /// Active 0-based bank depot tab index (`0..7`).
    depot_active_tab: u8,
    /// Total unlocked bank depot tabs (`1..=7`).
    depot_unlocked_tabs: u8,
    /// Player's bank balance in silver (`data[13]`), refreshed with depot updates.
    depot_bank_balance: i32,
    shop_refresh_requested: bool,
    look_timer: f32,
    character_info: ClientPlayer,

    selected_char: u16,
    selected_char_id: u16,

    look_names: Vec<Option<LookNameEntry>>,
    pending_log: String,
    server_version: u32,
    load_percentage: u32,

    server_ctick: u8,
    server_ctick_pending: bool,
    local_ctick: u8,

    exit_requested_reason: Option<u32>,

    /// Latest server snapshot of the 25-byte packed talent state.
    ///
    /// `talents[0]` is the unspent points pool; `talents[1..24]` are the
    /// per-layer bit fields (8 nodes per byte). See `core::talent_trees`.
    talents: [u8; 25],

    /// Latest server snapshot of the active Seyan'Du rune (`0..=3`).
    active_rune: u8,
    /// Latest server snapshot of the remaining rune-swap cooldown, in ticks.
    rune_cooldown_remaining_ticks: u16,

    /// Latest server snapshot of Journal completion-tracking state.
    completion: CompletionSnapshot,
}

/// A cached (nr --> name) entry used by the auto-look name overlay.
#[derive(Clone, Debug)]
struct LookNameEntry {
    id: u16,
    name: String,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            map: GameMap::default(),
            incoming_look: Look::default(),
            look_target: Look::default(),
            shop_target: Look::default(),
            message_log: CircularBuffer::new(300),
            should_show_look: false,
            should_show_shop: false,
            shop_is_grave: false,
            depot_needs_bank: false,
            depot_active_tab: 0,
            depot_unlocked_tabs: 1,
            depot_bank_balance: 0,
            shop_refresh_requested: false,
            look_timer: 0.0,
            character_info: ClientPlayer::default(),

            selected_char: 0,
            selected_char_id: 0,

            look_names: Vec::new(),

            pending_log: String::new(),

            server_version: 0,
            load_percentage: 0,

            server_ctick: 0,
            server_ctick_pending: false,
            local_ctick: 0,

            exit_requested_reason: None,

            talents: [0; 25],

            active_rune: 0,
            rune_cooldown_remaining_ticks: 0,

            completion: CompletionSnapshot::default(),
        }
    }
}

impl PlayerState {
    /// Returns the number of messages currently stored in the chat log.
    ///
    /// # Returns
    ///
    /// * Value returned by `log_len`.
    pub fn log_len(&self) -> usize {
        self.message_log.len()
    }

    /// Returns the total number of messages ever pushed to the chat log.
    ///
    /// Unlike `log_len()`, this counter increases monotonically and does not
    /// saturate at the buffer capacity.
    ///
    /// # Returns
    ///
    /// * Value returned by `log_total_pushed`.
    pub fn log_total_pushed(&self) -> usize {
        self.message_log.total_pushed()
    }

    /// Takes and returns the pending server-requested exit reason, if any.
    ///
    /// # Returns
    /// * `Some(reason_code)` the first time, `None` thereafter.
    pub fn take_exit_requested_reason(&mut self) -> Option<u32> {
        self.exit_requested_reason.take()
    }

    /// Returns a shared reference to the visible tile map.
    ///
    /// # Returns
    ///
    /// * Value returned by `map`.
    pub fn map(&self) -> &GameMap {
        &self.map
    }

    /// Returns a mutable reference to the visible tile map.
    ///
    /// # Returns
    ///
    /// * Value returned by `map_mut`.
    pub fn map_mut(&mut self) -> &mut GameMap {
        &mut self.map
    }

    /// Returns a shared reference to the player's own character stats.
    ///
    /// # Returns
    ///
    /// * Value returned by `character_info`.
    pub fn character_info(&self) -> &ClientPlayer {
        &self.character_info
    }

    /// Returns the latest server snapshot of the 25-byte packed talent state.
    ///
    /// `[0]` is the unspent points pool; `[1..24]` are the per-layer bit
    /// fields (8 nodes per byte). See `core::talent_trees`.
    ///
    /// # Returns
    ///
    /// * Value returned by `talents`.
    pub fn talents(&self) -> &[u8; 25] {
        &self.talents
    }

    /// Returns the latest server snapshot of the active Seyan'Du rune and
    /// remaining swap cooldown.
    ///
    /// # Returns
    ///
    /// * `(active_rune, cooldown_remaining_ticks)`.
    pub fn rune_state(&self) -> (u8, u16) {
        (self.active_rune, self.rune_cooldown_remaining_ticks)
    }

    /// Returns the latest server snapshot of Journal completion-tracking
    /// state (labyrinth progress, pentagram solves, first-kill/explorer-point
    /// bitsets, and hand-authored quest-completion bitset).
    ///
    /// # Returns
    ///
    /// * Value returned by `completion`.
    pub fn completion(&self) -> &CompletionSnapshot {
        &self.completion
    }

    /// Returns `true` when the shop overlay should be displayed.
    ///
    /// # Returns
    ///
    /// * `true` when `should_show_shop` succeeds or the condition is met, otherwise `false`.
    pub fn should_show_shop(&self) -> bool {
        self.should_show_shop
    }

    /// Returns `true` when the currently open shop represents a corpse/grave
    /// rather than a merchant.
    ///
    /// Depots are identified by their target flag. Other shops with no
    /// non-zero item prices are treated as graves.
    ///
    /// # Returns
    ///
    /// * `true` when `shop_is_grave` succeeds or the condition is met, otherwise `false`.
    pub fn shop_is_grave(&self) -> bool {
        self.shop_is_grave
    }

    /// Returns the currently displayed 0-based bank depot tab (`0..7`).
    pub fn depot_active_tab(&self) -> u8 {
        self.depot_active_tab
    }

    /// Returns how many bank depot tabs this character has unlocked (`1..=7`).
    pub fn depot_unlocked_tabs(&self) -> u8 {
        self.depot_unlocked_tabs
    }

    /// Returns the character's latest known bank balance in silver (`100` = 1g).
    pub fn depot_bank_balance(&self) -> i32 {
        self.depot_bank_balance
    }

    /// Closes the shop overlay if it is open.
    pub fn close_shop(&mut self) {
        if self.should_show_shop {
            self.should_show_shop = false;
            self.shop_refresh_requested = false;
            self.depot_needs_bank = false;
        }
    }

    /// Returns whether the player's own tile (the map center) is a bank tile.
    ///
    /// # Returns
    ///
    /// * `true` when the center tile carries [`MF_BANK`], otherwise `false`.
    fn on_bank_tile(&self) -> bool {
        self.map
            .tile_at_xy(TILEX / 2, TILEY / 2)
            .is_some_and(|tile| tile.flags2 & MF_BANK != 0)
    }

    /// Closes a depot that was opened on a bank tile once the player is no
    /// longer standing on one.
    fn close_depot_if_left_bank(&mut self) {
        if self.should_show_shop && self.depot_needs_bank && !self.on_bank_tile() {
            self.close_shop();
        }
    }

    /// Returns `true` when the "look at" info panel should be displayed.
    ///
    /// # Returns
    ///
    /// * `true` when `should_show_look` succeeds or the condition is met, otherwise `false`.
    pub fn should_show_look(&self) -> bool {
        self.should_show_look
    }

    /// Closes the look panel and resets its display timer.
    pub fn close_look(&mut self) {
        if self.should_show_look {
            self.should_show_look = false;
            self.look_timer = 0.0;
        }
    }

    /// Returns a shared reference to the current "look at" target data.
    ///
    /// # Returns
    ///
    /// * Value returned by `look_target`.
    pub fn look_target(&self) -> &Look {
        &self.look_target
    }

    /// Returns a shared reference to the current shop target data.
    ///
    /// # Returns
    ///
    /// * Value returned by `shop_target`.
    pub fn shop_target(&self) -> &Look {
        &self.shop_target
    }

    /// Looks up a cached character name by tile `nr` and optional `id`.
    ///
    /// # Arguments
    /// * `nr` - Tile character number.
    /// * `id` - Character ID (0 matches any).
    ///
    /// # Returns
    /// * `Some(&str)` if a matching name is cached, `None` otherwise.
    pub fn lookup_name(&self, nr: u16, id: u16) -> Option<&str> {
        self.look_names
            .get(nr as usize)
            .and_then(|e| e.as_ref())
            .filter(|e| id == 0 || e.id == id)
            .map(|e| e.name.as_str())
    }

    /// Returns the `ch_nr` of the currently selected (clicked) character tile.
    ///
    /// # Returns
    ///
    /// * Value returned by `selected_char`.
    pub fn selected_char(&self) -> u16 {
        self.selected_char
    }

    /// Sets both the selected character `nr` and `id`.
    ///
    /// # Arguments
    ///
    /// * `selected_char` - Value passed to `set_selected_char_with_id`.
    /// * `selected_char_id` - Identifier passed to `set_selected_char_with_id`.
    pub fn set_selected_char_with_id(&mut self, selected_char: u16, selected_char_id: u16) {
        self.selected_char = selected_char;
        self.selected_char_id = selected_char_id;
    }

    /// Clears the character selection.
    pub fn clear_selected_char(&mut self) {
        self.selected_char = 0;
        self.selected_char_id = 0;
    }

    fn set_known_name(&mut self, nr: u16, id: u16, name: &str) {
        let idx = nr as usize;
        if self.look_names.len() <= idx {
            self.look_names.resize_with(idx + 1, || None);
        }
        self.look_names[idx] = Some(LookNameEntry {
            id,
            name: name.to_owned(),
        });
    }

    /// Advances per-tick UI timers that are tied to local simulation cadence.
    fn advance_simulation_timers(&mut self) {
        if self.should_show_look {
            if self.look_timer > 0.0 {
                self.look_timer -= 1.0;
            }
            if self.look_timer <= 0.0 {
                self.close_look();
            }
        }
    }

    /// Advances the local animation ctick, using the next server ctick as a
    /// correction anchor when one has arrived.
    fn advance_local_ctick(&mut self) {
        if self.server_ctick_pending {
            self.local_ctick = self.server_ctick.min(MAX_SPEEDTAB_INDEX as u8);
            self.server_ctick_pending = false;
        } else {
            self.local_ctick = (self.local_ctick + 1) % (MAX_SPEEDTAB_INDEX as u8 + 1);
        }
    }

    /// Runs the legacy map/item/character animation step for the current local ctick.
    ///
    /// # Arguments
    ///
    /// * `simulation_ticker` - Local simulation ticker used for frame-based animations.
    fn run_legacy_engine_tick(&mut self, simulation_ticker: u32) {
        crate::legacy_engine::engine_tick(self, simulation_ticker, self.local_ctick as usize);
    }

    /// Advances one local simulation tick.
    ///
    /// This is intentionally separate from network tick receipt: server packets
    /// update authoritative state as they arrive, while this method advances
    /// cadence-sensitive timers and visual animation at the client simulation rate.
    ///
    /// # Arguments
    ///
    /// * `simulation_ticker` - Local simulation ticker used for frame-based animations.
    pub fn advance_local_simulation_tick(&mut self, simulation_ticker: u32) {
        self.advance_simulation_timers();
        self.advance_local_ctick();
        self.run_legacy_engine_tick(simulation_ticker);
    }

    /// Compatibility wrapper for older call sites that still treat processed
    /// server ticks as the simulation driver.
    ///
    /// # Arguments
    ///
    /// * `client_ticker` - Tick value used as the local simulation ticker.
    pub fn on_tick_packet(&mut self, client_ticker: u32) {
        self.advance_local_simulation_tick(client_ticker);
    }

    /// Maps a network font index to a [`LogMessageColor`](crate::types::log_message::LogMessageColor).
    fn log_color_from_font(font: u8) -> crate::types::log_message::LogMessageColor {
        use crate::types::log_message::LogMessageColor;
        match font {
            0 => LogMessageColor::Red,
            1 => LogMessageColor::Yellow,
            2 => LogMessageColor::Green,
            3 => LogMessageColor::Blue,
            _ => LogMessageColor::Yellow,
        }
    }

    fn push_log_message(&mut self, text: String, font: u8) {
        // Scripted UI tests assert on server replies; never echo chat outside automation.
        if std::env::var_os(crate::automation::SCRIPT_ENV_VAR).is_some() {
            log::info!("AUTOMATION_CHAT {}", text);
        }
        let msg = LogMessage {
            message: text,
            color: Self::log_color_from_font(font),
        };
        self.message_log.push(msg);
    }

    /// Returns the log message at `index` in insertion order (0 = oldest).
    ///
    /// The underlying `CircularBuffer` stores newest-first (`get(0)` = newest).
    /// This helper reverses the index so callers can iterate oldest-to-newest,
    /// which is what `ChatBox::push_messages` expects.
    ///
    /// # Arguments
    ///
    /// * `index` - Zero-based offset where 0 is the oldest message.
    ///
    /// # Returns
    ///
    /// The message at that position, or `None` if `index >= log_len()`.
    pub fn log_message(&self, index: usize) -> Option<&LogMessage> {
        let len = self.message_log.len();
        if index >= len {
            return None;
        }
        self.message_log.get(len - 1 - index)
    }

    /// Appends one canonical message to the chat log.
    ///
    /// Visual line wrapping is intentionally deferred to the chat widget so
    /// it can reflow messages when its width changes.
    ///
    /// # Arguments
    /// * `font` - Network font index (0=red, 1=yellow, 2=green, 3=blue).
    /// * `text` - The message text.
    pub fn tlog(&mut self, font: u8, text: impl AsRef<str>) {
        let text = text.as_ref().trim_end_matches('\r');
        if !text.is_empty() {
            self.push_log_message(text.to_owned(), font);
        }
    }

    fn write_name_chunk(&mut self, offset: usize, max_len: usize, chunk: &str) {
        let end = std::cmp::min(offset + max_len, self.character_info.name.len());
        self.character_info.name[offset..end].fill(0);

        let bytes = chunk.as_bytes();
        let n = std::cmp::min(bytes.len(), end - offset);
        self.character_info.name[offset..offset + n].copy_from_slice(&bytes[..n]);
    }

    fn handle_log_chunk(&mut self, font: u8, chunk: &str) {
        if self.pending_log.len() > 1024 {
            self.pending_log.clear();
        }

        self.pending_log.push_str(chunk);

        while let Some(idx) = self.pending_log.find('\n') {
            let line = self.pending_log[..idx].to_string();
            self.tlog(font, line);
            self.pending_log.drain(..=idx);
        }
    }

    /// Applies a single parsed server command to this player state,
    /// updating the map, stats, look panel, chat log, and other fields
    /// as appropriate.
    ///
    /// # Arguments
    /// * `command` - The parsed [`ServerCommand`] to apply.
    pub fn update_from_server_command(&mut self, command: &ServerCommand) {
        let scrolled = match command.header {
            ServerCommandType::ScrollDown => {
                self.map.scroll_down();
                true
            }
            ServerCommandType::ScrollUp => {
                self.map.scroll_up();
                true
            }
            ServerCommandType::ScrollLeft => {
                self.map.scroll_left();
                true
            }
            ServerCommandType::ScrollRight => {
                self.map.scroll_right();
                true
            }
            ServerCommandType::ScrollLeftDown => {
                self.map.scroll_left_down();
                true
            }
            ServerCommandType::ScrollLeftUp => {
                self.map.scroll_left_up();
                true
            }
            ServerCommandType::ScrollRightDown => {
                self.map.scroll_right_down();
                true
            }
            ServerCommandType::ScrollRightUp => {
                self.map.scroll_right_up();
                true
            }
            _ => false,
        };
        if scrolled {
            self.close_depot_if_left_bank();
            return;
        }

        match &command.structured_data {
            ServerCommandData::LoginOk { server_version } => {
                self.server_version = *server_version;
            }
            ServerCommandData::SetCharName1 { chunk } => {
                self.write_name_chunk(0, 15, chunk);
            }
            ServerCommandData::SetCharName2 { chunk } => {
                self.write_name_chunk(15, 15, chunk);
            }
            ServerCommandData::SetCharName3 { chunk, race: _ } => {
                self.write_name_chunk(30, 10, chunk);
                // TODO: Race here is only needed for the legacy login flow; we should remove it eventually
            }
            ServerCommandData::SetCharMode { mode } => {
                self.character_info.mode = i32::from(*mode);
            }
            ServerCommandData::SetCharAttrib { index, values } => {
                let idx = *index as usize;
                if idx < self.character_info.attrib.len() {
                    self.character_info.attrib[idx] = *values;
                }
            }
            ServerCommandData::SetCharSkill { index, values } => {
                let idx = *index as usize;
                if idx < self.character_info.skill.len() {
                    self.character_info.skill[idx] = *values;
                }
            }
            ServerCommandData::SetCharTalents { values } => {
                self.talents = *values;
            }
            ServerCommandData::SetCharRuneState {
                active_rune,
                cooldown_remaining_ticks,
            } => {
                self.active_rune = *active_rune;
                self.rune_cooldown_remaining_ticks = *cooldown_remaining_ticks;
            }
            ServerCommandData::SetCompletionData {
                labyrinth_progress,
                pentagram_solves,
                first_kill_bits,
                explorer_point_bits,
                quest_completion_bits,
                quest_started_bits,
                quest_item_obtained_bits,
                tutorial_step,
                quest_subitem_bits,
            } => {
                self.completion = CompletionSnapshot {
                    labyrinth_progress: *labyrinth_progress,
                    pentagram_solves: *pentagram_solves,
                    first_kill_bits: *first_kill_bits,
                    explorer_point_bits: *explorer_point_bits,
                    quest_completion_bits: *quest_completion_bits,
                    quest_started_bits: *quest_started_bits,
                    quest_item_obtained_bits: *quest_item_obtained_bits,
                    tutorial_step: *tutorial_step,
                    quest_subitem_bits: *quest_subitem_bits,
                };
            }
            ServerCommandData::SetCharHp { values } => {
                self.character_info.hp = *values;
            }
            ServerCommandData::SetCharEndur { values } => {
                self.character_info.end = (*values).map(|v| v.max(0) as u16);
            }
            ServerCommandData::SetCharMana { values } => {
                self.character_info.mana = (*values).map(|v| v.max(0) as u16);
            }
            ServerCommandData::SetCharAHP { value } => {
                self.character_info.a_hp = i32::from(*value);
            }
            ServerCommandData::SetCharAEnd { value } => {
                self.character_info.a_end = i32::from(*value);
            }
            ServerCommandData::SetCharAMana { value } => {
                self.character_info.a_mana = i32::from(*value);
            }
            ServerCommandData::SetCharDir { dir } => {
                self.character_info.dir = i32::from(*dir);
            }
            ServerCommandData::SetCharPts {
                points,
                points_total,
                kindred,
            } => {
                self.character_info.points = *points as i32;
                self.character_info.points_tot = *points_total as i32;
                self.character_info.kindred = *kindred as i32;
            }
            ServerCommandData::SetCharGold {
                gold,
                armor,
                weapon,
            } => {
                self.character_info.gold = *gold as i32;
                self.character_info.armor = *armor as i32;
                self.character_info.weapon = *weapon as i32;
            }
            ServerCommandData::SetCharItem {
                index,
                item,
                item_p,
            } => {
                let idx = *index as usize;
                if idx < self.character_info.item.len() {
                    self.character_info.item[idx] = i32::from(*item);
                    self.character_info.item_p[idx] = i32::from(*item_p);
                }
            }
            ServerCommandData::SetCharWorn {
                index,
                worn,
                worn_p,
            } => {
                let idx = *index as usize;
                if idx < self.character_info.worn.len() {
                    self.character_info.worn[idx] = i32::from(*worn);
                    self.character_info.worn_p[idx] = i32::from(*worn_p);
                }
            }
            ServerCommandData::SetCharSpell {
                index,
                spell,
                active,
                skill_nr,
                power,
            } => {
                let idx = *index as usize;
                if idx < self.character_info.spell.len() {
                    self.character_info.spell[idx] = i32::from(*spell);
                    self.character_info.active[idx] = *active as i8;
                    self.character_info.spell_type[idx] = *skill_nr;
                    self.character_info.spell_power[idx] = *power;
                }
            }
            ServerCommandData::SetCharObj { citem, citem_p } => {
                self.character_info.citem = i32::from(*citem);
                self.character_info.citem_p = i32::from(*citem_p);
            }
            ServerCommandData::SetItemCount { area, index, count } => match area {
                ItemCountArea::Inventory => {
                    if let Some(slot) = self.character_info.item_count.get_mut(*index as usize) {
                        *slot = *count;
                    }
                }
                ItemCountArea::Cursor => self.character_info.citem_count = *count,
                ItemCountArea::Look => self.incoming_look.set_count(*index as usize, *count),
            },
            ServerCommandData::SetDepotMeta {
                active_tab,
                unlocked_tabs,
                bank_balance,
            } => {
                let unlocked = (*unlocked_tabs).clamp(1, mag_core::depot::DEPOT_TAB_COUNT as u8);
                self.depot_unlocked_tabs = unlocked;
                self.depot_active_tab = (*active_tab).min(unlocked - 1);
                self.depot_bank_balance = *bank_balance;
            }
            ServerCommandData::Tick { ctick } => {
                self.server_ctick = *ctick;
                self.server_ctick_pending = true;
            }
            ServerCommandData::SetOrigin { x, y } => {
                self.map.set_origin(*x, *y);
            }
            ServerCommandData::SetTarget {
                attack_cn,
                goto_x,
                goto_y,
                misc_action,
                misc_target1,
                misc_target2,
            } => {
                self.character_info.attack_cn = i32::from(*attack_cn);
                self.character_info.goto_x = i32::from(*goto_x);
                self.character_info.goto_y = i32::from(*goto_y);
                self.character_info.misc_action = i32::from(*misc_action);
                self.character_info.misc_target1 = i32::from(*misc_target1);
                self.character_info.misc_target2 = i32::from(*misc_target2);
            }
            ServerCommandData::Load { load } => {
                self.load_percentage = *load;
            }
            ServerCommandData::Log { font, chunk } => {
                self.handle_log_chunk(*font, chunk);
            }
            ServerCommandData::Mod1 { text }
            | ServerCommandData::Mod2 { text }
            | ServerCommandData::Mod3 { text }
            | ServerCommandData::Mod4 { text }
            | ServerCommandData::Mod5 { text }
            | ServerCommandData::Mod6 { text }
            | ServerCommandData::Mod7 { text }
            | ServerCommandData::Mod8 { text } => {
                self.handle_log_chunk(0, text);
            }
            ServerCommandData::Look1 {
                worn0,
                worn2,
                worn3,
                worn5,
                worn6,
                worn7,
                worn8,
                autoflag,
            } => {
                // Start a fresh incoming sequence so stale data from a previous
                // look doesn't bleed through if any Look2-6 packets are missing.
                self.incoming_look = Look::default();
                self.incoming_look.set_worn(0, *worn0);
                self.incoming_look.set_worn(2, *worn2);
                self.incoming_look.set_worn(3, *worn3);
                self.incoming_look.set_worn(5, *worn5);
                self.incoming_look.set_worn(6, *worn6);
                self.incoming_look.set_worn(7, *worn7);
                self.incoming_look.set_worn(8, *worn8);
                self.incoming_look.set_autoflag(*autoflag);
            }
            ServerCommandData::Look2 {
                worn9,
                sprite,
                points,
                hp,
                worn10,
            } => {
                self.incoming_look.set_worn(9, *worn9);
                self.incoming_look.set_sprite(*sprite);
                self.incoming_look.set_points(*points);
                self.incoming_look.set_hp(*hp);
                self.incoming_look.set_worn(10, *worn10);
            }
            ServerCommandData::Look3 {
                end,
                a_hp,
                a_end,
                nr,
                id,
                mana,
                a_mana,
            } => {
                self.incoming_look.set_end(*end);
                self.incoming_look.set_a_hp(*a_hp);
                self.incoming_look.set_a_end(*a_end);
                self.incoming_look.set_nr(*nr);
                self.incoming_look.set_id(*id);
                self.incoming_look.set_mana(*mana);
                self.incoming_look.set_a_mana(*a_mana);
            }
            ServerCommandData::Look4 {
                worn1,
                worn4,
                extended,
                pl_price,
                worn11,
                worn12,
                worn13,
            } => {
                self.incoming_look.set_worn(1, *worn1);
                self.incoming_look.set_worn(4, *worn4);
                self.incoming_look.set_extended(*extended);
                self.incoming_look.set_pl_price(*pl_price);
                self.incoming_look.set_worn(11, *worn11);
                self.incoming_look.set_worn(12, *worn12);
                self.incoming_look.set_worn(13, *worn13);
            }
            ServerCommandData::Look5 { name } => {
                self.incoming_look.set_name(name);

                let nr = self.incoming_look.nr();
                let id = self.incoming_look.id();
                // Always cache the name — autolook responses are for nameplate display.
                if !name.is_empty() {
                    self.set_known_name(nr, id, name);
                }

                // Only commit to look_target (and show the look panel) when this
                // is a user-initiated look (autoflag == 0). Autolook responses
                // must not overwrite the data the player explicitly requested.
                if self.incoming_look.autoflag() == 0 {
                    self.look_target = self.incoming_look;
                    if !self.look_target.is_extended() {
                        self.should_show_look = true;
                        self.look_timer = (10 * TICKS) as f32;
                    }
                }
            }
            ServerCommandData::Look6 { start, entries } => {
                for e in entries {
                    self.incoming_look.set_shop_entry(e.index, e.item, e.price);
                }

                if start.saturating_add(2) >= 62 {
                    let is_same_open_shop = self.should_show_shop
                        && self.shop_target.nr() == self.incoming_look.nr()
                        && self.shop_target.id() == self.incoming_look.id();
                    let should_commit_shop =
                        self.incoming_look.autoflag() == 0 || is_same_open_shop;

                    if should_commit_shop {
                        let is_depot = self.incoming_look.nr() & 0x8000 != 0;
                        let is_empty = (0..62usize).all(|i| self.incoming_look.item(i) == 0);
                        let is_grave = if is_same_open_shop && !is_depot && !self.shop_is_grave {
                            // Keep an already-open merchant classified as a merchant
                            // even if its last item is bought out.
                            false
                        } else {
                            !is_depot
                                && !(0..62usize).any(|i| {
                                    self.incoming_look.item(i) != 0
                                        && self.incoming_look.price(i) != 0
                                })
                        };

                        self.shop_target = self.incoming_look;
                        if is_same_open_shop && is_grave && is_empty {
                            self.close_shop();
                        } else {
                            self.should_show_shop = true;
                            self.shop_is_grave = is_grave;
                            self.depot_needs_bank = is_depot && self.on_bank_tile();
                        }
                    }
                }
            }
            ServerCommandData::SetMap {
                off,
                absolute_tile_index,
                flags: _flags,
                ba_sprite,
                flags1,
                flags2,
                it_sprite,
                it_status,
                ch_sprite,
                ch_status,
                ch_stat_off,
                ch_nr,
                ch_id,
                ch_speed,
                ch_aspeed,
                ch_proz,
            } => {
                self.map.apply_set_map(
                    *off,
                    *absolute_tile_index,
                    *ba_sprite,
                    *flags1,
                    *flags2,
                    *it_sprite,
                    *it_status,
                    *ch_sprite,
                    *ch_status,
                    *ch_stat_off,
                    *ch_nr,
                    *ch_id,
                    *ch_speed,
                    *ch_aspeed,
                    *ch_proz,
                );
                // Teleports redraw the map in place instead of scrolling it.
                self.close_depot_if_left_bank();
            }
            ServerCommandData::SetLight8 {
                start_index,
                values,
            } => {
                self.map.apply_set_light8(*start_index, values);
            }
            ServerCommandData::SetAmbient8 {
                start_index,
                values,
            } => {
                self.map.apply_set_ambient8(*start_index, values);
            }
            ServerCommandData::SetLightSources { sources } => {
                self.map.set_light_sources(sources);
            }
            ServerCommandData::Exit { reason } => {
                self.tlog(
                    3,
                    format!(
                        "Server requested exit (reason={})",
                        get_exit_reason((*reason as u8).into())
                    ),
                );
                self.exit_requested_reason = Some(*reason);
            }
            _ => {
                log::debug!("PlayerState ignoring server command: {:?}", command.header);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mag_core::server_commands::Look6Entry;

    use super::*;

    /// Builds a minimal look/shop packet sequence for the given target.
    ///
    /// # Arguments
    ///
    /// * `autoflag` - Look autoflag propagated from the server.
    /// * `nr` - Target character slot number.
    /// * `id` - Target character instance id.
    /// * `entries` - Final shop entries carried by the Look6 packet.
    ///
    /// # Returns
    ///
    /// * A complete `Look1`..`Look6` sequence suitable for `update_from_server_command`.
    fn shop_sequence(
        autoflag: u8,
        nr: u16,
        id: u16,
        entries: Vec<Look6Entry>,
    ) -> [ServerCommand; 6] {
        [
            ServerCommand {
                header: ServerCommandType::Look1,
                structured_data: ServerCommandData::Look1 {
                    worn0: 0,
                    worn2: 0,
                    worn3: 0,
                    worn5: 0,
                    worn6: 0,
                    worn7: 0,
                    worn8: 0,
                    autoflag,
                },
                _payload: Vec::new(),
            },
            ServerCommand {
                header: ServerCommandType::Look2,
                structured_data: ServerCommandData::Look2 {
                    worn9: 0,
                    sprite: 0,
                    points: 0,
                    hp: 0,
                    worn10: 0,
                },
                _payload: Vec::new(),
            },
            ServerCommand {
                header: ServerCommandType::Look3,
                structured_data: ServerCommandData::Look3 {
                    end: 0,
                    a_hp: 0,
                    a_end: 0,
                    nr,
                    id,
                    mana: 0,
                    a_mana: 0,
                },
                _payload: Vec::new(),
            },
            ServerCommand {
                header: ServerCommandType::Look4,
                structured_data: ServerCommandData::Look4 {
                    worn1: 0,
                    worn4: 0,
                    extended: 0,
                    pl_price: 0,
                    worn11: 0,
                    worn12: 0,
                    worn13: 0,
                },
                _payload: Vec::new(),
            },
            ServerCommand {
                header: ServerCommandType::Look5,
                structured_data: ServerCommandData::Look5 {
                    name: "Corpse".to_owned(),
                },
                _payload: Vec::new(),
            },
            ServerCommand {
                header: ServerCommandType::Look6,
                structured_data: ServerCommandData::Look6 { start: 60, entries },
                _payload: Vec::new(),
            },
        ]
    }

    /// Applies every command in `commands` to `ps` in order.
    ///
    /// # Arguments
    ///
    /// * `ps` - Player state receiving the packets.
    /// * `commands` - Parsed server commands to apply.
    fn apply_commands(ps: &mut PlayerState, commands: &[ServerCommand]) {
        for command in commands {
            ps.update_from_server_command(command);
        }
    }

    #[test]
    fn log_color_from_font_matches_expected_mapping() {
        use crate::types::log_message::LogMessageColor;
        assert!(matches!(
            PlayerState::log_color_from_font(0),
            LogMessageColor::Red
        ));
        assert!(matches!(
            PlayerState::log_color_from_font(1),
            LogMessageColor::Yellow
        ));
        assert!(matches!(
            PlayerState::log_color_from_font(2),
            LogMessageColor::Green
        ));
        assert!(matches!(
            PlayerState::log_color_from_font(3),
            LogMessageColor::Blue
        ));
        assert!(matches!(
            PlayerState::log_color_from_font(99),
            LogMessageColor::Yellow
        ));
    }

    #[test]
    fn lookup_name_requires_matching_id() {
        let mut ps = PlayerState::default();
        ps.set_known_name(5, 42, "Bob");
        assert_eq!(ps.lookup_name(5, 42), Some("Bob"));
        assert_eq!(ps.lookup_name(5, 43), None);
        assert_eq!(ps.lookup_name(6, 42), None);
    }

    #[test]
    fn tlog_stores_one_unwrapped_message() {
        let mut ps = PlayerState::default();
        let text = "a message long enough that visual wrapping belongs to the chat widget";
        ps.tlog(0, text);
        let msg = ps.log_message(0).expect("expected first log message");
        assert_eq!(msg.message, text);
        assert_eq!(ps.log_len(), 1);
    }

    #[test]
    fn tlog_preserves_embedded_newlines_and_color() {
        let mut ps = PlayerState::default();
        ps.tlog(2, "first\nsecond");

        let msg = ps.log_message(0).expect("expected log message");
        assert_eq!(msg.message, "first\nsecond");
        assert!(matches!(
            msg.color,
            crate::types::log_message::LogMessageColor::Green
        ));
        assert_eq!(ps.log_len(), 1);
    }

    #[test]
    fn take_exit_requested_reason() {
        let mut ps = PlayerState::default();
        assert_eq!(ps.take_exit_requested_reason(), None);
        // Directly set the private field (inline test module has access)
        ps.exit_requested_reason = Some(42);
        assert_eq!(ps.take_exit_requested_reason(), Some(42));
        // Second take should return None
        assert_eq!(ps.take_exit_requested_reason(), None);
    }

    #[test]
    fn selected_char_roundtrip() {
        let mut ps = PlayerState::default();
        assert_eq!(ps.selected_char(), 0);
        ps.set_selected_char_with_id(5, 10);
        assert_eq!(ps.selected_char(), 5);
        ps.clear_selected_char();
        assert_eq!(ps.selected_char(), 0);
    }

    #[test]
    fn server_ctick_anchor_is_consumed_by_the_matching_simulation_step() {
        let mut ps = PlayerState::default();
        let command = ServerCommand::from_bytes(&[ServerCommandType::Tick as u8, 17])
            .expect("valid tick command");

        ps.update_from_server_command(&command);
        ps.advance_local_simulation_tick(1);

        assert_eq!(ps.local_ctick, 17);
        assert!(!ps.server_ctick_pending);
    }

    #[test]
    fn consecutive_server_cticks_anchor_distinct_simulation_steps() {
        let mut ps = PlayerState::default();

        for (simulation_ticker, ctick) in [(1, 9), (2, 23)] {
            let command = ServerCommand::from_bytes(&[ServerCommandType::Tick as u8, ctick])
                .expect("valid tick command");
            ps.update_from_server_command(&command);
            ps.advance_local_simulation_tick(simulation_ticker);
            assert_eq!(ps.local_ctick, ctick);
        }
    }

    #[test]
    fn simulation_without_server_anchor_advances_local_ctick() {
        let mut ps = PlayerState {
            local_ctick: 11,
            ..Default::default()
        };

        ps.advance_local_simulation_tick(1);

        assert_eq!(ps.local_ctick, 12);
    }

    #[test]
    fn auto_loot_shop_sequence_does_not_open_closed_shop_panel() {
        let mut ps = PlayerState::default();
        let commands = shop_sequence(
            1,
            17,
            33,
            vec![Look6Entry {
                index: 0,
                item: 170,
                price: 0,
            }],
        );

        apply_commands(&mut ps, &commands);

        assert!(!ps.should_show_shop());
        assert!(!ps.shop_is_grave());
    }

    #[test]
    fn auto_loot_shop_sequence_refreshes_matching_open_shop_panel() {
        let mut ps = PlayerState::default();
        let manual_open = shop_sequence(
            0,
            17,
            33,
            vec![
                Look6Entry {
                    index: 0,
                    item: 170,
                    price: 0,
                },
                Look6Entry {
                    index: 1,
                    item: 171,
                    price: 0,
                },
            ],
        );
        apply_commands(&mut ps, &manual_open);

        // Removing one item while another remains keeps the grave open and updated.
        let partial_refresh = shop_sequence(
            1,
            17,
            33,
            vec![
                Look6Entry {
                    index: 0,
                    item: 0,
                    price: 0,
                },
                Look6Entry {
                    index: 1,
                    item: 171,
                    price: 0,
                },
            ],
        );
        apply_commands(&mut ps, &partial_refresh);

        assert!(ps.should_show_shop());
        assert_eq!(ps.shop_target().item(0), 0);
        assert_eq!(ps.shop_target().item(1), 171);
        assert!(ps.shop_is_grave());
    }

    #[test]
    fn grave_auto_closes_when_all_items_are_removed() {
        let mut ps = PlayerState::default();
        let open_grave = shop_sequence(
            0,
            17,
            33,
            vec![Look6Entry {
                index: 0,
                item: 170,
                price: 0,
            }],
        );
        apply_commands(&mut ps, &open_grave);
        assert!(ps.should_show_shop());
        assert!(ps.shop_is_grave());

        let emptied_grave = shop_sequence(
            0,
            17,
            33,
            vec![Look6Entry {
                index: 0,
                item: 0,
                price: 0,
            }],
        );
        apply_commands(&mut ps, &emptied_grave);

        assert!(!ps.should_show_shop());
    }

    #[test]
    fn merchant_and_depot_stay_open_when_emptied() {
        // Merchant whose last item is bought out stays open.
        let mut ps = PlayerState::default();
        apply_commands(
            &mut ps,
            &shop_sequence(
                0,
                17,
                33,
                vec![Look6Entry {
                    index: 0,
                    item: 170,
                    price: 50,
                }],
            ),
        );
        assert!(ps.should_show_shop());
        assert!(!ps.shop_is_grave());

        apply_commands(&mut ps, &shop_sequence(0, 17, 33, vec![]));
        assert!(ps.should_show_shop());
        assert!(!ps.shop_is_grave());

        // Depot whose last item is withdrawn stays open.
        let mut ps = PlayerState::default();
        apply_commands(
            &mut ps,
            &shop_sequence(
                0,
                0x8001,
                33,
                vec![Look6Entry {
                    index: 0,
                    item: 170,
                    price: 0,
                }],
            ),
        );
        apply_commands(&mut ps, &shop_sequence(0, 0x8001, 33, vec![]));
        assert!(ps.should_show_shop());
        assert!(!ps.shop_is_grave());
    }

    /// Marks the player's center map tile as a bank tile.
    ///
    /// # Arguments
    ///
    /// * `ps` - Player state whose map is edited.
    fn set_center_bank(ps: &mut PlayerState) {
        let idx = GameMap::tile_index(TILEX / 2, TILEY / 2).unwrap();
        ps.map_mut().tile_at_index_mut(idx).unwrap().flags2 = MF_BANK;
    }

    /// Builds a scroll packet, as sent when the player steps one tile.
    ///
    /// # Returns
    ///
    /// * A `ScrollRight` server command.
    fn scroll_right() -> ServerCommand {
        ServerCommand {
            header: ServerCommandType::ScrollRight,
            structured_data: ServerCommandData::Empty,
            _payload: Vec::new(),
        }
    }

    #[test]
    fn depot_closes_when_stepping_off_bank_tiles() {
        let mut ps = PlayerState::default();
        set_center_bank(&mut ps);
        apply_commands(&mut ps, &shop_sequence(0, 0x8001, 33, vec![]));
        assert!(ps.should_show_shop());

        // Every tile around the center is a bank tile, so the next step stays inside.
        let mark_all = |ps: &mut PlayerState, flags2| {
            for idx in 0..ps.map().len() {
                ps.map_mut().tile_at_index_mut(idx).unwrap().flags2 = flags2;
            }
        };
        mark_all(&mut ps, MF_BANK);
        ps.update_from_server_command(&scroll_right());
        assert!(ps.should_show_shop());

        mark_all(&mut ps, 0);
        ps.update_from_server_command(&scroll_right());
        assert!(!ps.should_show_shop());
    }

    #[test]
    fn depot_opened_off_bank_and_merchant_shops_stay_open_while_walking() {
        // Gods may open the depot anywhere.
        let mut ps = PlayerState::default();
        apply_commands(&mut ps, &shop_sequence(0, 0x8001, 33, vec![]));
        ps.update_from_server_command(&scroll_right());
        assert!(ps.should_show_shop());

        let mut ps = PlayerState::default();
        set_center_bank(&mut ps);
        let item = Look6Entry {
            index: 0,
            item: 170,
            price: 5,
        };
        apply_commands(&mut ps, &shop_sequence(0, 7, 33, vec![item]));
        ps.update_from_server_command(&scroll_right());
        assert!(ps.should_show_shop());
    }

    #[test]
    fn depot_is_not_a_grave_even_when_items_are_free_or_empty() {
        for entries in [
            vec![],
            vec![Look6Entry {
                index: 0,
                item: 170,
                price: 0,
            }],
            vec![Look6Entry {
                index: 0,
                item: 170,
                price: 5,
            }],
        ] {
            let mut ps = PlayerState::default();
            apply_commands(&mut ps, &shop_sequence(0, 0x8001, 33, entries));
            assert!(ps.should_show_shop());
            assert!(!ps.shop_is_grave());
        }
    }

    #[test]
    fn depot_allows_inventory_scroll_and_clicks_without_closing() {
        use crate::ui::{
            hud::{
                inventory_panel::{InventoryPanel, InventoryPanelData},
                shop_panel::{ShopPanel, ShopPanelData},
            },
            keymodifiers::KeyModifiers,
            widget::{Bounds, EventResponse, MouseButton, UiEvent, Widget, WidgetAction},
        };
        use sdl2::pixels::Color;

        let mut ps = PlayerState::default();
        apply_commands(&mut ps, &shop_sequence(0, 0x8001, 33, vec![]));
        let mut panel = ShopPanel::new(Bounds::new(100, 100, 300, 300), Color::RGBA(0, 0, 0, 180));
        panel.update_data(ShopPanelData {
            items: [0; 62],
            prices: [0; 62],
            counts: [0; 62],
            pl_price: 0,
            shop_nr: ps.shop_target().nr(),
            citem: 0,
            visible: ps.should_show_shop(),
            is_grave: ps.shop_is_grave(),
            depot_active_tab: ps.depot_active_tab(),
            depot_unlocked_tabs: ps.depot_unlocked_tabs(),
            depot_bank_balance: ps.depot_bank_balance(),
            player_gold: ps.character_info().gold,
        });
        let mut inventory =
            InventoryPanel::new(Bounds::new(500, 100, 250, 300), Color::RGBA(0, 0, 0, 180));
        inventory.update_data(InventoryPanelData {
            items: [0; 40],
            items_p: [0; 40],
            item_counts: [0; 40],
            worn: [0; 20],
            worn_p: [0; 20],
            citem: 0,
            citem_p: 0,
            gold: 0,
            selected_char: 0,
            shift_held: false,
        });
        inventory.toggle();

        panel.handle_event(&UiEvent::MouseMove { x: 150, y: 150 });
        let scroll = UiEvent::MouseWheel {
            x: 515,
            y: 140,
            delta: -1,
        };
        assert_eq!(panel.handle_event(&scroll), EventResponse::Ignored);
        assert_eq!(inventory.handle_event(&scroll), EventResponse::Consumed);

        let click = UiEvent::MouseClick {
            x: 515,
            y: 140,
            button: MouseButton::Left,
            modifiers: KeyModifiers::default(),
        };
        assert_eq!(panel.handle_event(&click), EventResponse::Ignored);
        assert_eq!(inventory.handle_event(&click), EventResponse::Consumed);
        assert!(matches!(
            inventory.take_actions().as_slice(),
            [WidgetAction::InvAction { b: 2, .. }]
        ));
        assert!(panel.take_actions().is_empty());
        assert!(ps.should_show_shop());
    }
}
