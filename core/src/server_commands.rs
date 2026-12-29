use crate::string_operations::c_string_to_str;

/// `SetCompletionData::tutorial_step` value meaning the character has left
/// the starting area (portal, Zoetje's fallback, or a pre-tutorial character).
pub const TUTORIAL_STEP_LEFT: u8 = u8::MAX;

/// Opcode values for incoming server commands.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ServerCommandType {
    Empty = 0,
    SetCharName1 = 3,
    SetCharName2 = 4,
    SetCharName3 = 5,
    SetCharMode = 6,
    SetCharAttrib = 7,
    SetCharSkill = 8,
    SetCharHp = 12,
    SetCharEndur = 13,
    SetCharMana = 14,
    SetCharAHP = 20,
    SetCharPts = 21,
    SetCharGold = 22,
    SetCharItem = 23,
    SetCharWorn = 24,
    SetCharObj = 25,
    Tick = 27,
    Look1 = 29,
    ScrollRight = 30,
    ScrollLeft = 31,
    ScrollUp = 32,
    ScrollDown = 33,
    LoginOk = 34,
    ScrollRightUp = 35,
    ScrollRightDown = 36,
    ScrollLeftUp = 37,
    ScrollLeftDown = 38,
    Look2 = 39,
    Look3 = 40,
    Look4 = 41,
    SetTarget = 42,
    SetMap2 = 43,
    SetOrigin = 44,
    SetCharSpell = 46,
    PlaySound = 47,
    Exit = 48,
    Msg = 49,
    Look5 = 50,
    Look6 = 51,
    Log0 = 52,
    Log1 = 53,
    Log2 = 54,
    Log3 = 55,
    Load = 56,
    Cap = 57,
    Mod1 = 58,
    Mod2 = 59,
    Mod3 = 60,
    Mod4 = 61,
    Mod5 = 62,
    Mod6 = 63,
    Mod7 = 64,
    Mod8 = 65,
    SetCharAEnd = 69,
    SetCharAMana = 70,
    SetCharDir = 71,
    Ignore = 73,
    Pong = 74,
    /// Full snapshot of the character's 25-byte packed talent state.
    ///
    /// Wire format: opcode (1 byte) + 25 bytes copied directly from
    /// the server's packed `Character::future1` talent state.
    ///
    /// Total length: 26 bytes.  See `client::network::tick_stream::sv_cmd_len`.
    SetCharTalents = 75,
    /// Per-player weather / ambient effect state.
    ///
    /// Wire format: opcode (1) + kind (1) + intensity (1) + duration_ticks
    /// (u16 LE) + tint_r (1) + tint_g (1) + tint_b (1) + tint_a (1) + flags
    /// (1) = **10 bytes total**. See [`crate::weather::WeatherKind`].
    SetWeather = 76,
    /// Full snapshot of the character's Journal completion state.
    ///
    /// Wire format: opcode (1) + labyrinth_progress (1) + pentagram_solves
    /// (u32 LE) + first_kill_bits (4x u32 LE) + explorer_point_bits (4x u32
    /// LE) + quest_completion_bits (u32 LE) + quest_started_bits (u32 LE) +
    /// quest_item_obtained_bits (u32 LE) + tutorial_step (1) +
    /// quest_subitem_bits (u32 LE) = **55 bytes total**. Always sent as a full snapshot (no delta mode) since the
    /// payload is small.
    SetCompletionData = 77,
    /// Active Seyan'Du rune and remaining swap cooldown.
    ///
    /// Wire format: opcode (1) + active_rune (1, `0..=3`, see
    /// `core::seyan_runes::SeyanRune`) + cooldown_remaining_ticks (u16 LE)
    /// = **4 bytes total**.
    SetCharRuneState = 78,
    /// Run of 8-bit per-tile light values (see [`crate::lighting`]).
    ///
    /// Wire format: opcode (1) + start_index (u16 LE) + count (1, `1..=255`)
    /// + `count` light bytes (each `0..=LIGHT_MAX`) = **4 + count bytes**.
    /// Replaces the retired nibble-packed `SV_SETMAP3/4/5/6` (opcodes 45 and
    /// 66-68), which are no longer sent or accepted.
    SetLight8 = 79,
    /// Run of 8-bit per-tile ambient (daylight) light values.
    ///
    /// Same layout as [`ServerCommandType::SetLight8`]. The value is the
    /// perception-adjusted daylight reaching the tile, i.e. the tile's light
    /// with item/character sources removed.
    SetAmbient8 = 80,
    /// Full list of light sources in the player's view.
    ///
    /// Wire format: opcode (1) + count (u16 LE) + `count` entries of
    /// [`crate::lighting::LIGHT_SOURCE_WIRE_LEN`] bytes
    /// (see [`crate::lighting::LightSource::encode`]) = **3 + 5 * count bytes**.
    SetLightSources = 81,
    /// Operator announcement shown in a client popup window.
    ///
    /// Wire format: opcode (1) + kind (1, see [`AnnouncementKind`]) +
    /// seconds_remaining (u32 LE, `0` = no countdown) + message_len (u16 LE)
    /// + `message_len` UTF-8 bytes = **8 + message_len bytes**. Build with
    /// [`encode_announcement`].
    Announcement = 82,
    /// Stack size of one item slot.
    ///
    /// Wire format: opcode (1) + area (1, see [`ItemCountArea`]) + slot index
    /// (1) + count (u16 LE) = **5 bytes**. Build with [`encode_item_count`].
    /// A count of `0` or `1` means a single, unstacked item.
    SetItemCount = 83,
    /// Bank depot metadata sent before depot `Look1..Look6` updates.
    ///
    /// Wire format: opcode (1) + active_tab (1) + unlocked_tabs (1) +
    /// reserved (1) + bank_balance_silver (i32 LE) = **8 bytes**. Build with
    /// [`encode_depot_meta`].
    SetDepotMeta = 84,
    SetMap = 128,
}

/// Byte length of a [`ServerCommandType::SetDepotMeta`] packet.
pub const DEPOT_META_PACKET_LEN: usize = 8;

/// Encode a [`ServerCommandType::SetDepotMeta`] packet.
///
/// # Arguments
///
/// * `active_tab` - 0-based index of the depot tab currently displayed (`0..7`).
/// * `unlocked_tabs` - Number of unlocked depot tabs (`1..=7`).
/// * `bank_balance` - Character's bank balance in silver (`data[13]`).
///
/// # Returns
///
/// * The encoded 8-byte packet.
pub fn encode_depot_meta(
    active_tab: u8,
    unlocked_tabs: u8,
    bank_balance: i32,
) -> [u8; DEPOT_META_PACKET_LEN] {
    let bank = bank_balance.to_le_bytes();
    [
        ServerCommandType::SetDepotMeta as u8,
        active_tab,
        unlocked_tabs,
        0,
        bank[0],
        bank[1],
        bank[2],
        bank[3],
    ]
}

/// Byte length of a [`ServerCommandType::SetItemCount`] packet.
pub const ITEM_COUNT_PACKET_LEN: usize = 5;

/// Which slot array a [`ServerCommandType::SetItemCount`] packet refers to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ItemCountArea {
    /// Backpack slot `0..40`.
    Inventory = 0,
    /// The item held on the mouse cursor (index is always `0`).
    Cursor = 1,
    /// Slot `0..62` of the shop/depot/corpse window currently being looked at.
    Look = 2,
}

impl ItemCountArea {
    /// Decode a wire byte.
    ///
    /// # Arguments
    ///
    /// * `value` - Raw area byte from the packet.
    ///
    /// # Returns
    ///
    /// * The matching area, or `None` for unknown values.
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Inventory),
            1 => Some(Self::Cursor),
            2 => Some(Self::Look),
            _ => None,
        }
    }
}

/// Encode a [`ServerCommandType::SetItemCount`] packet.
///
/// # Arguments
///
/// * `area` - Slot array the index refers to.
/// * `index` - Slot index within `area`.
/// * `count` - Stack size; saturates at `u16::MAX`.
///
/// # Returns
///
/// * The encoded packet bytes.
pub fn encode_item_count(
    area: ItemCountArea,
    index: u8,
    count: u32,
) -> [u8; ITEM_COUNT_PACKET_LEN] {
    let count = u16::try_from(count).unwrap_or(u16::MAX).to_le_bytes();
    [
        ServerCommandType::SetItemCount as u8,
        area as u8,
        index,
        count[0],
        count[1],
    ]
}

/// Fixed header length of a [`ServerCommandType::Announcement`] packet.
pub const ANNOUNCEMENT_HEADER_LEN: usize = 8;

/// Maximum announcement message length in bytes.
pub const MAX_ANNOUNCEMENT_LEN: usize = 500;

/// Purpose of a [`ServerCommandType::Announcement`] packet.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AnnouncementKind {
    /// Free-form operator notice.
    Notice = 0,
    /// The server will shut down when the countdown reaches zero.
    Shutdown = 1,
    /// The server will restart when the countdown reaches zero.
    Restart = 2,
    /// A previously announced shutdown/restart was cancelled.
    Cancelled = 3,
}

impl AnnouncementKind {
    /// Decode a wire byte, mapping unknown values to [`AnnouncementKind::Notice`].
    ///
    /// # Arguments
    ///
    /// * `value` - Raw kind byte from the packet.
    ///
    /// # Returns
    ///
    /// * The matching kind.
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Shutdown,
            2 => Self::Restart,
            3 => Self::Cancelled,
            _ => Self::Notice,
        }
    }
}

/// Encode a [`ServerCommandType::Announcement`] packet.
///
/// Messages longer than [`MAX_ANNOUNCEMENT_LEN`] bytes are truncated at a
/// character boundary so the packet always frames correctly.
///
/// # Arguments
///
/// * `kind` - Purpose of the announcement.
/// * `seconds_remaining` - Countdown in seconds, `0` for none.
/// * `message` - Operator-supplied text.
///
/// # Returns
///
/// * The encoded packet bytes.
pub fn encode_announcement(
    kind: AnnouncementKind,
    seconds_remaining: u32,
    message: &str,
) -> Vec<u8> {
    let mut end = message.len().min(MAX_ANNOUNCEMENT_LEN);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let text = &message.as_bytes()[..end];
    let mut buf = Vec::with_capacity(ANNOUNCEMENT_HEADER_LEN + text.len());
    buf.push(ServerCommandType::Announcement as u8);
    buf.push(kind as u8);
    buf.extend_from_slice(&seconds_remaining.to_le_bytes());
    buf.extend_from_slice(&(text.len() as u16).to_le_bytes());
    buf.extend_from_slice(text);
    buf
}

/// Computes the total byte length of a variable-length `SV_SETMAP` command
/// given its flags byte and delta offset.
///
/// # Arguments
/// * `bytes` - The raw command bytes (starting at the opcode).
/// * `off` - The delta offset from the opcode (0 = absolute index follows).
/// * `lastn` - Mutable tracker for the last absolute tile index.
///
/// # Returns
/// * `Ok(length)` — the number of bytes this command occupies.
/// * `Err(msg)` on truncated input.
fn sv_setmap_len(bytes: &[u8], off: u8, lastn: &mut i32) -> Result<usize, String> {
    if bytes.len() < 2 {
        return Err("SV_SETMAP truncated (need at least 2 bytes)".to_owned());
    }

    let mut p: usize;
    let n: i32;
    if off != 0 {
        n = *lastn + i32::from(off);
        p = 2;
    } else {
        if bytes.len() < 4 {
            return Err("SV_SETMAP truncated (need 4 bytes for index)".to_owned());
        }
        n = i32::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        p = 4;
    }

    *lastn = n;

    let flags = bytes[1];
    if flags == 0 {
        return Err("SV_SETMAP has zero flags".to_owned());
    }

    if flags & 1 != 0 {
        p += 2;
    }
    if flags & 2 != 0 {
        p += 4;
    }
    if flags & 4 != 0 {
        p += 4;
    }
    if flags & 8 != 0 {
        p += 2;
    }
    if flags & 16 != 0 {
        p += 1;
    }
    if flags & 32 != 0 {
        p += 4;
    }
    if flags & 64 != 0 {
        p += 6;
    }
    if flags & 128 != 0 {
        p += 1;
    }

    Ok(p)
}

impl ServerCommandType {
    /// Returns the expected packet length for a server command buffer.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Packet bytes beginning with a server command opcode.
    /// * `last_setmap_n` - Mutable state used to resolve delta-encoded map packet lengths.
    ///
    /// # Returns
    ///
    /// * `Ok(length)` with the expected packet byte length, or `Err(String)` for invalid/incomplete input.
    pub fn get_expected_length(bytes: &[u8], last_setmap_n: &mut i32) -> Result<usize, String> {
        if bytes.is_empty() {
            return Err("sv_cmd_len called with empty buffer".to_owned());
        }

        let op = bytes[0];

        if (op & ServerCommandType::SetMap as u8) != 0 {
            let off = op & !(ServerCommandType::SetMap as u8);
            return sv_setmap_len(bytes, off, last_setmap_n);
        }

        let parsed_op = ServerCommandType::from(op);

        let len = match parsed_op {
            ServerCommandType::SetCharMode => 2,
            ServerCommandType::SetCharAttrib => 14,
            ServerCommandType::SetCharSkill => 14,
            ServerCommandType::SetCharHp => 13,
            ServerCommandType::SetCharEndur => 13,
            ServerCommandType::SetCharMana => 13,
            ServerCommandType::SetCharAHP => 3,
            ServerCommandType::SetCharAEnd => 3,
            ServerCommandType::SetCharAMana => 3,
            ServerCommandType::SetCharDir => 2,
            ServerCommandType::SetCharTalents => 26,
            ServerCommandType::SetCharRuneState => 4,
            ServerCommandType::SetWeather => 10,
            ServerCommandType::SetCompletionData => 55,
            ServerCommandType::SetCharPts => 13,
            ServerCommandType::SetCharGold => 13,
            ServerCommandType::SetCharItem => 9,
            ServerCommandType::SetCharWorn => 9,
            ServerCommandType::SetCharSpell => 13,
            ServerCommandType::SetCharObj => 5,
            ServerCommandType::SetItemCount => ITEM_COUNT_PACKET_LEN,
            ServerCommandType::SetDepotMeta => DEPOT_META_PACKET_LEN,
            ServerCommandType::SetLight8 => {
                if bytes.len() < 4 {
                    return Err("SV_SETLIGHT8 truncated (need 4 header bytes)".to_owned());
                }
                4 + usize::from(bytes[3])
            }
            ServerCommandType::SetAmbient8 => {
                if bytes.len() < 4 {
                    return Err("SV_SETAMBIENT8 truncated (need 4 header bytes)".to_owned());
                }
                4 + usize::from(bytes[3])
            }
            ServerCommandType::SetLightSources => {
                if bytes.len() < 3 {
                    return Err("SV_SETLIGHTSOURCES truncated (need 3 header bytes)".to_owned());
                }
                3 + usize::from(u16::from_le_bytes([bytes[1], bytes[2]]))
                    * crate::lighting::LIGHT_SOURCE_WIRE_LEN
            }
            ServerCommandType::Announcement => {
                if bytes.len() < ANNOUNCEMENT_HEADER_LEN {
                    return Err("SV_ANNOUNCEMENT truncated (need 8 header bytes)".to_owned());
                }
                ANNOUNCEMENT_HEADER_LEN + usize::from(u16::from_le_bytes([bytes[6], bytes[7]]))
            }
            ServerCommandType::SetOrigin => 5,
            ServerCommandType::Tick => 2,
            ServerCommandType::ScrollRight => 1,
            ServerCommandType::ScrollLeft => 1,
            ServerCommandType::ScrollDown => 1,
            ServerCommandType::ScrollUp => 1,
            ServerCommandType::ScrollRightDown => 1,
            ServerCommandType::ScrollRightUp => 1,
            ServerCommandType::ScrollLeftDown => 1,
            ServerCommandType::ScrollLeftUp => 1,
            ServerCommandType::SetTarget => 13,
            ServerCommandType::PlaySound => 13,
            ServerCommandType::Load => 5,
            ServerCommandType::Exit => {
                if bytes.len() >= 16 {
                    16
                } else {
                    5
                }
            }
            ServerCommandType::Ignore => {
                if bytes.len() < 5 {
                    return Err("SV_IGNORE truncated (need 5 bytes for size)".to_owned());
                }
                u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize
            }
            _ => 16,
        };

        Ok(len)
    }
}

impl From<u8> for ServerCommandType {
    fn from(value: u8) -> Self {
        match value {
            0 => ServerCommandType::Empty,
            3 => ServerCommandType::SetCharName1,
            4 => ServerCommandType::SetCharName2,
            5 => ServerCommandType::SetCharName3,
            6 => ServerCommandType::SetCharMode,
            7 => ServerCommandType::SetCharAttrib,
            8 => ServerCommandType::SetCharSkill,
            12 => ServerCommandType::SetCharHp,
            13 => ServerCommandType::SetCharEndur,
            14 => ServerCommandType::SetCharMana,
            20 => ServerCommandType::SetCharAHP,
            21 => ServerCommandType::SetCharPts,
            22 => ServerCommandType::SetCharGold,
            23 => ServerCommandType::SetCharItem,
            24 => ServerCommandType::SetCharWorn,
            25 => ServerCommandType::SetCharObj,
            27 => ServerCommandType::Tick,
            29 => ServerCommandType::Look1,
            30 => ServerCommandType::ScrollRight,
            31 => ServerCommandType::ScrollLeft,
            32 => ServerCommandType::ScrollUp,
            33 => ServerCommandType::ScrollDown,
            34 => ServerCommandType::LoginOk,
            35 => ServerCommandType::ScrollRightUp,
            36 => ServerCommandType::ScrollRightDown,
            37 => ServerCommandType::ScrollLeftUp,
            38 => ServerCommandType::ScrollLeftDown,
            39 => ServerCommandType::Look2,
            40 => ServerCommandType::Look3,
            41 => ServerCommandType::Look4,
            42 => ServerCommandType::SetTarget,
            43 => ServerCommandType::SetMap2,
            44 => ServerCommandType::SetOrigin,
            46 => ServerCommandType::SetCharSpell,
            47 => ServerCommandType::PlaySound,
            48 => ServerCommandType::Exit,
            49 => ServerCommandType::Msg,
            50 => ServerCommandType::Look5,
            51 => ServerCommandType::Look6,
            52 => ServerCommandType::Log0,
            53 => ServerCommandType::Log1,
            54 => ServerCommandType::Log2,
            55 => ServerCommandType::Log3,
            56 => ServerCommandType::Load,
            57 => ServerCommandType::Cap,
            58 => ServerCommandType::Mod1,
            59 => ServerCommandType::Mod2,
            60 => ServerCommandType::Mod3,
            61 => ServerCommandType::Mod4,
            62 => ServerCommandType::Mod5,
            63 => ServerCommandType::Mod6,
            64 => ServerCommandType::Mod7,
            65 => ServerCommandType::Mod8,
            69 => ServerCommandType::SetCharAEnd,
            70 => ServerCommandType::SetCharAMana,
            71 => ServerCommandType::SetCharDir,
            73 => ServerCommandType::Ignore,
            74 => ServerCommandType::Pong,
            75 => ServerCommandType::SetCharTalents,
            76 => ServerCommandType::SetWeather,
            77 => ServerCommandType::SetCompletionData,
            78 => ServerCommandType::SetCharRuneState,
            79 => ServerCommandType::SetLight8,
            80 => ServerCommandType::SetAmbient8,
            81 => ServerCommandType::SetLightSources,
            82 => ServerCommandType::Announcement,
            83 => ServerCommandType::SetItemCount,
            84 => ServerCommandType::SetDepotMeta,
            128 => ServerCommandType::SetMap,
            _ => {
                log::error!("Unknown server command opcode: {value}");
                ServerCommandType::Empty
            }
        }
    }
}

/// Parsed payload variants for each [`ServerCommandType`].
#[derive(Debug)]
pub enum ServerCommandData {
    Empty,
    Pong {
        seq: u32,
        client_time_ms: u32,
    },
    SetMap {
        off: u8,
        absolute_tile_index: Option<u16>,
        flags: u8,
        ba_sprite: Option<u16>,
        flags1: Option<u32>,
        flags2: Option<u32>,
        it_sprite: Option<u16>,
        it_status: Option<u8>,
        ch_sprite: Option<u16>,
        ch_status: Option<u8>,
        ch_stat_off: Option<u8>,
        ch_nr: Option<u16>,
        ch_id: Option<u16>,
        ch_speed: Option<u8>,
        ch_aspeed: Option<u8>,
        ch_proz: Option<u8>,
    },
    SetLight8 {
        start_index: u16,
        values: Vec<u8>,
    },
    SetAmbient8 {
        start_index: u16,
        values: Vec<u8>,
    },
    SetLightSources {
        sources: Vec<crate::lighting::LightSource>,
    },
    SetCharName1 {
        chunk: String,
    },
    SetCharName2 {
        chunk: String,
    },
    SetCharName3 {
        chunk: String,
        race: u32,
    },
    SetCharMode {
        mode: u8,
    },
    SetCharAttrib {
        index: u8,
        values: [u16; 6],
    },
    SetCharSkill {
        index: u8,
        values: [u16; 6],
    },
    SetCharHp {
        values: [u16; 6],
    },
    SetCharEndur {
        values: [i16; 6],
    },
    SetCharMana {
        values: [i16; 6],
    },
    SetCharAHP {
        value: u16,
    },
    SetCharAEnd {
        value: u16,
    },
    SetCharAMana {
        value: u16,
    },
    SetCharDir {
        dir: u8,
    },
    /// Full snapshot of the character's 25-byte packed talent state.
    ///
    /// `values[0]` is the unspent points pool; `values[1..24]` are the
    /// per-layer bit fields (8 nodes per byte).
    SetCharTalents {
        values: [u8; 25],
    },
    /// Active Seyan'Du rune and remaining swap cooldown.
    SetCharRuneState {
        active_rune: u8,
        cooldown_remaining_ticks: u16,
    },
    SetCharPts {
        points: u32,
        points_total: u32,
        kindred: u32,
    },
    SetCharGold {
        gold: u32,
        armor: u32,
        weapon: u32,
    },
    SetCharItem {
        index: u32,
        item: i16,
        item_p: i16,
    },
    SetCharWorn {
        index: u32,
        worn: i16,
        worn_p: i16,
    },
    SetCharSpell {
        index: u32,
        spell: i16,
        active: i16,
        /// Template number of the skill that created this effect (matches `SK_*` constants).
        skill_nr: i16,
        /// Spell item power; lets the client tell apart effects sharing a `skill_nr` and sprite (eye ranks).
        power: i16,
    },
    SetCharObj {
        citem: i16,
        citem_p: i16,
    },
    Tick {
        ctick: u8,
    },
    SetOrigin {
        x: i16,
        y: i16,
    },
    Log {
        font: u8,
        chunk: String,
    },
    Look1 {
        worn0: u16,
        worn2: u16,
        worn3: u16,
        worn5: u16,
        worn6: u16,
        worn7: u16,
        worn8: u16,
        autoflag: u8,
    },
    Look2 {
        worn9: u16,
        sprite: u16,
        points: u32,
        hp: u32,
        worn10: u16,
    },
    Look3 {
        end: u16,
        a_hp: u16,
        a_end: u16,
        nr: u16,
        id: u16,
        mana: u16,
        a_mana: u16,
    },
    Look4 {
        worn1: u16,
        worn4: u16,
        extended: u8,
        pl_price: u32,
        worn11: u16,
        worn12: u16,
        worn13: u16,
    },
    Look5 {
        name: String,
    },
    Look6 {
        start: u8,
        entries: Vec<Look6Entry>,
    },
    SetTarget {
        attack_cn: u16,
        goto_x: u16,
        goto_y: u16,
        misc_action: u16,
        misc_target1: u16,
        misc_target2: u16,
    },
    PlaySound {
        nr: u32,
        vol: i32,
        pan: i32,
    },
    /// Per-player weather / ambient effect state.
    ///
    /// `kind` is a [`crate::weather::WeatherKind`] discriminant; `intensity`
    /// (0..=255) scales particle density and shake amplitude; `duration_ticks`
    /// of `0` means "persistent until replaced"; `tint` is RGBA where alpha
    /// `0` means "use the kind's default tint"; `flags` is a bitmask
    /// (`WEATHER_FLAG_*` in [`crate::weather`]).
    SetWeather {
        kind: u8,
        intensity: u8,
        duration_ticks: u16,
        tint: [u8; 4],
        flags: u8,
    },
    /// Full snapshot of Journal completion state. See
    /// [`ServerCommandType::SetCompletionData`] for the wire layout.
    SetCompletionData {
        labyrinth_progress: u8,
        pentagram_solves: u32,
        first_kill_bits: [u32; 4],
        explorer_point_bits: [u32; 4],
        quest_completion_bits: u32,
        quest_started_bits: u32,
        quest_item_obtained_bits: u32,
        /// Zoetje starting-area tutorial step, or [`TUTORIAL_STEP_LEFT`] once
        /// the character has left the starting area.
        tutorial_step: u8,
        /// Quest sub-items (e.g. Gordon's flowers) picked up while their
        /// quest was started; bit index = server `QuestSubItem::bit`.
        quest_subitem_bits: u32,
    },
    Load {
        load: u32,
    },
    Ignore {
        _size: u32,
    },
    LoginOk {
        server_version: u32,
    },
    Mod1 {
        text: String,
    },
    Mod2 {
        text: String,
    },
    Mod3 {
        text: String,
    },
    Mod4 {
        text: String,
    },
    Mod5 {
        text: String,
    },
    Mod6 {
        text: String,
    },
    Mod7 {
        text: String,
    },
    Mod8 {
        text: String,
    },
    Exit {
        reason: u32,
    },
    /// Operator announcement; see [`ServerCommandType::Announcement`].
    Announcement {
        kind: AnnouncementKind,
        seconds_remaining: u32,
        message: String,
    },
    /// Stack size of one slot; see [`ServerCommandType::SetItemCount`].
    SetItemCount {
        area: ItemCountArea,
        index: u8,
        count: u16,
    },
    /// Bank depot metadata; see [`ServerCommandType::SetDepotMeta`].
    SetDepotMeta {
        active_tab: u8,
        unlocked_tabs: u8,
        bank_balance: i32,
    },
}

#[derive(Debug)]
pub struct Look6Entry {
    pub index: u8,
    pub item: u16,
    pub price: u32,
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_i16(bytes: &[u8], offset: usize) -> Option<i16> {
    Some(i16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    Some(i32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn from_bytes(bytes: &[u8]) -> Option<(ServerCommandType, ServerCommandData)> {
    if bytes.is_empty() {
        return None;
    }

    if (bytes[0] & 128) != 0 {
        let off = bytes[0] & 127;
        let flags = *bytes.get(1)?;

        let mut p = if off == 0 { 4 } else { 2 };
        let absolute_tile_index = if off == 0 {
            Some(read_u16(bytes, 2)?)
        } else {
            None
        };

        let mut ba_sprite = None;
        let mut flags1 = None;
        let mut flags2 = None;
        let mut it_sprite = None;
        let mut it_status = None;
        let mut ch_sprite = None;
        let mut ch_status = None;
        let mut ch_stat_off = None;
        let mut ch_nr = None;
        let mut ch_id = None;
        let mut ch_speed = None;
        let mut ch_aspeed = None;
        let mut ch_proz = None;

        if (flags & 1) != 0 {
            ba_sprite = Some(read_u16(bytes, p)?);
            p += 2;
        }
        if (flags & 2) != 0 {
            flags1 = Some(read_u32(bytes, p)?);
            p += 4;
        }
        if (flags & 4) != 0 {
            flags2 = Some(read_u32(bytes, p)?);
            p += 4;
        }
        if (flags & 8) != 0 {
            it_sprite = Some(read_u16(bytes, p)?);
            p += 2;
        }
        if (flags & 16) != 0 {
            it_status = Some(*bytes.get(p)?);
            p += 1;
        }
        if (flags & 32) != 0 {
            ch_sprite = Some(read_u16(bytes, p)?);
            p += 2;
            ch_status = Some(*bytes.get(p)?);
            p += 1;
            ch_stat_off = Some(*bytes.get(p)?);
            p += 1;
        }
        if (flags & 64) != 0 {
            ch_nr = Some(read_u16(bytes, p)?);
            p += 2;
            ch_id = Some(read_u16(bytes, p)?);
            p += 2;
            ch_speed = Some(*bytes.get(p)?);
            p += 1;
            ch_aspeed = Some(*bytes.get(p)?);
            p += 1;
        }
        if (flags & 128) != 0 {
            ch_proz = Some(*bytes.get(p)?);
        }

        return Some((
            ServerCommandType::SetMap,
            ServerCommandData::SetMap {
                off,
                absolute_tile_index,
                flags,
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
            },
        ));
    }

    match bytes[0] {
        0 => Some((ServerCommandType::Empty, ServerCommandData::Empty)),
        3 => Some((
            ServerCommandType::SetCharName1,
            ServerCommandData::SetCharName1 {
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        4 => Some((
            ServerCommandType::SetCharName2,
            ServerCommandData::SetCharName2 {
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        5 => Some((
            ServerCommandType::SetCharName3,
            ServerCommandData::SetCharName3 {
                chunk: c_string_to_str(bytes.get(1..11)?).to_owned(),
                race: read_u32(bytes, 11)?,
            },
        )),
        6 => Some((
            ServerCommandType::SetCharMode,
            ServerCommandData::SetCharMode {
                mode: *bytes.get(1)?,
            },
        )),
        7 => Some((
            ServerCommandType::SetCharAttrib,
            ServerCommandData::SetCharAttrib {
                index: *bytes.get(1)?,
                values: [
                    read_u16(bytes, 2)?,
                    read_u16(bytes, 4)?,
                    read_u16(bytes, 6)?,
                    read_u16(bytes, 8)?,
                    read_u16(bytes, 10)?,
                    read_u16(bytes, 12)?,
                ],
            },
        )),
        8 => Some((
            ServerCommandType::SetCharSkill,
            ServerCommandData::SetCharSkill {
                index: *bytes.get(1)?,
                values: [
                    read_u16(bytes, 2)?,
                    read_u16(bytes, 4)?,
                    read_u16(bytes, 6)?,
                    read_u16(bytes, 8)?,
                    read_u16(bytes, 10)?,
                    read_u16(bytes, 12)?,
                ],
            },
        )),
        12 => Some((
            ServerCommandType::SetCharHp,
            ServerCommandData::SetCharHp {
                values: [
                    read_u16(bytes, 1)?,
                    read_u16(bytes, 3)?,
                    read_u16(bytes, 5)?,
                    read_u16(bytes, 7)?,
                    read_u16(bytes, 9)?,
                    read_u16(bytes, 11)?,
                ],
            },
        )),
        13 => Some((
            ServerCommandType::SetCharEndur,
            ServerCommandData::SetCharEndur {
                values: [
                    read_i16(bytes, 1)?,
                    read_i16(bytes, 3)?,
                    read_i16(bytes, 5)?,
                    read_i16(bytes, 7)?,
                    read_i16(bytes, 9)?,
                    read_i16(bytes, 11)?,
                ],
            },
        )),
        14 => Some((
            ServerCommandType::SetCharMana,
            ServerCommandData::SetCharMana {
                values: [
                    read_i16(bytes, 1)?,
                    read_i16(bytes, 3)?,
                    read_i16(bytes, 5)?,
                    read_i16(bytes, 7)?,
                    read_i16(bytes, 9)?,
                    read_i16(bytes, 11)?,
                ],
            },
        )),
        20 => Some((
            ServerCommandType::SetCharAHP,
            ServerCommandData::SetCharAHP {
                value: read_u16(bytes, 1)?,
            },
        )),
        21 => Some((
            ServerCommandType::SetCharPts,
            ServerCommandData::SetCharPts {
                points: read_u32(bytes, 1)?,
                points_total: read_u32(bytes, 5)?,
                kindred: read_u32(bytes, 9)?,
            },
        )),
        22 => Some((
            ServerCommandType::SetCharGold,
            ServerCommandData::SetCharGold {
                gold: read_u32(bytes, 1)?,
                armor: read_u32(bytes, 5)?,
                weapon: read_u32(bytes, 9)?,
            },
        )),
        23 => Some((
            ServerCommandType::SetCharItem,
            ServerCommandData::SetCharItem {
                index: read_u32(bytes, 1)?,
                item: read_i16(bytes, 5)?,
                item_p: read_i16(bytes, 7)?,
            },
        )),
        24 => Some((
            ServerCommandType::SetCharWorn,
            ServerCommandData::SetCharWorn {
                index: read_u32(bytes, 1)?,
                worn: read_i16(bytes, 5)?,
                worn_p: read_i16(bytes, 7)?,
            },
        )),
        25 => Some((
            ServerCommandType::SetCharObj,
            ServerCommandData::SetCharObj {
                citem: read_i16(bytes, 1)?,
                citem_p: read_i16(bytes, 3)?,
            },
        )),
        27 => Some((
            ServerCommandType::Tick,
            ServerCommandData::Tick {
                ctick: *bytes.get(1)?,
            },
        )),
        29 => Some((
            ServerCommandType::Look1,
            ServerCommandData::Look1 {
                worn0: read_u16(bytes, 1)?,
                worn2: read_u16(bytes, 3)?,
                worn3: read_u16(bytes, 5)?,
                worn5: read_u16(bytes, 7)?,
                worn6: read_u16(bytes, 9)?,
                worn7: read_u16(bytes, 11)?,
                worn8: read_u16(bytes, 13)?,
                autoflag: *bytes.get(15)?,
            },
        )),
        30 => Some((ServerCommandType::ScrollRight, ServerCommandData::Empty)),
        31 => Some((ServerCommandType::ScrollLeft, ServerCommandData::Empty)),
        32 => Some((ServerCommandType::ScrollUp, ServerCommandData::Empty)),
        33 => Some((ServerCommandType::ScrollDown, ServerCommandData::Empty)),
        34 => Some((
            ServerCommandType::LoginOk,
            ServerCommandData::LoginOk {
                server_version: u32::from_le_bytes(bytes.get(1..5)?.try_into().ok()?),
            },
        )),
        35 => Some((ServerCommandType::ScrollRightUp, ServerCommandData::Empty)),
        36 => Some((ServerCommandType::ScrollRightDown, ServerCommandData::Empty)),
        37 => Some((ServerCommandType::ScrollLeftUp, ServerCommandData::Empty)),
        38 => Some((ServerCommandType::ScrollLeftDown, ServerCommandData::Empty)),
        39 => Some((
            ServerCommandType::Look2,
            ServerCommandData::Look2 {
                worn9: read_u16(bytes, 1)?,
                sprite: read_u16(bytes, 3)?,
                points: read_u32(bytes, 5)?,
                hp: read_u32(bytes, 9)?,
                worn10: read_u16(bytes, 13)?,
            },
        )),
        40 => Some((
            ServerCommandType::Look3,
            ServerCommandData::Look3 {
                end: read_u16(bytes, 1)?,
                a_hp: read_u16(bytes, 3)?,
                a_end: read_u16(bytes, 5)?,
                nr: read_u16(bytes, 7)?,
                id: read_u16(bytes, 9)?,
                mana: read_u16(bytes, 11)?,
                a_mana: read_u16(bytes, 13)?,
            },
        )),
        41 => Some((
            ServerCommandType::Look4,
            ServerCommandData::Look4 {
                worn1: read_u16(bytes, 1)?,
                worn4: read_u16(bytes, 3)?,
                extended: *bytes.get(5)?,
                pl_price: read_u32(bytes, 6)?,
                worn11: read_u16(bytes, 10)?,
                worn12: read_u16(bytes, 12)?,
                worn13: read_u16(bytes, 14)?,
            },
        )),
        42 => Some((
            ServerCommandType::SetTarget,
            ServerCommandData::SetTarget {
                attack_cn: read_u16(bytes, 1)?,
                goto_x: read_u16(bytes, 3)?,
                goto_y: read_u16(bytes, 5)?,
                misc_action: read_u16(bytes, 7)?,
                misc_target1: read_u16(bytes, 9)?,
                misc_target2: read_u16(bytes, 11)?,
            },
        )),
        43 => Some((ServerCommandType::SetMap2, ServerCommandData::Empty)),
        44 => Some((
            ServerCommandType::SetOrigin,
            ServerCommandData::SetOrigin {
                x: read_i16(bytes, 1)?,
                y: read_i16(bytes, 3)?,
            },
        )),
        46 => Some((
            ServerCommandType::SetCharSpell,
            ServerCommandData::SetCharSpell {
                index: read_u32(bytes, 1)?,
                spell: read_i16(bytes, 5)?,
                active: read_i16(bytes, 7)?,
                skill_nr: read_i16(bytes, 9)?,
                power: read_i16(bytes, 11)?,
            },
        )),
        47 => Some((
            ServerCommandType::PlaySound,
            ServerCommandData::PlaySound {
                nr: read_u32(bytes, 1)?,
                vol: read_i32(bytes, 5)?,
                pan: read_i32(bytes, 9)?,
            },
        )),
        48 => Some((
            ServerCommandType::Exit,
            ServerCommandData::Exit {
                reason: if bytes.len() >= 5 {
                    u32::from_le_bytes(bytes.get(1..5)?.try_into().ok()?)
                } else {
                    u32::from(*bytes.get(1)?)
                },
            },
        )),
        49 => Some((ServerCommandType::Msg, ServerCommandData::Empty)),
        50 => Some((
            ServerCommandType::Look5,
            ServerCommandData::Look5 {
                name: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        51 => {
            let start = *bytes.get(1)?;
            let mut entries = Vec::new();
            let max = std::cmp::min(62u8, start.saturating_add(2));
            for (i, idx) in (start..max).enumerate() {
                let base = 2 + i * 6;
                let item = read_u16(bytes, base)?;
                let price = read_u32(bytes, base + 2)?;
                entries.push(Look6Entry {
                    index: idx,
                    item,
                    price,
                });
            }
            Some((
                ServerCommandType::Look6,
                ServerCommandData::Look6 { start, entries },
            ))
        }
        52 => Some((
            ServerCommandType::Log0,
            ServerCommandData::Log {
                font: 0,
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        53 => Some((
            ServerCommandType::Log1,
            ServerCommandData::Log {
                font: 1,
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        54 => Some((
            ServerCommandType::Log2,
            ServerCommandData::Log {
                font: 2,
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        55 => Some((
            ServerCommandType::Log3,
            ServerCommandData::Log {
                font: 3,
                chunk: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        56 => Some((
            ServerCommandType::Load,
            ServerCommandData::Load {
                load: read_u32(bytes, 1)?,
            },
        )),
        57 => Some((ServerCommandType::Cap, ServerCommandData::Empty)),
        58 => Some((
            ServerCommandType::Mod1,
            ServerCommandData::Mod1 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        59 => Some((
            ServerCommandType::Mod2,
            ServerCommandData::Mod2 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        60 => Some((
            ServerCommandType::Mod3,
            ServerCommandData::Mod3 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        61 => Some((
            ServerCommandType::Mod4,
            ServerCommandData::Mod4 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        62 => Some((
            ServerCommandType::Mod5,
            ServerCommandData::Mod5 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        63 => Some((
            ServerCommandType::Mod6,
            ServerCommandData::Mod6 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        64 => Some((
            ServerCommandType::Mod7,
            ServerCommandData::Mod7 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        65 => Some((
            ServerCommandType::Mod8,
            ServerCommandData::Mod8 {
                text: c_string_to_str(bytes.get(1..16)?).to_owned(),
            },
        )),
        69 => Some((
            ServerCommandType::SetCharAEnd,
            ServerCommandData::SetCharAEnd {
                value: read_u16(bytes, 1)?,
            },
        )),
        70 => Some((
            ServerCommandType::SetCharAMana,
            ServerCommandData::SetCharAMana {
                value: read_u16(bytes, 1)?,
            },
        )),
        71 => Some((
            ServerCommandType::SetCharDir,
            ServerCommandData::SetCharDir {
                dir: *bytes.get(1)?,
            },
        )),
        73 => Some((
            ServerCommandType::Ignore,
            ServerCommandData::Ignore {
                _size: read_u32(bytes, 1)?,
            },
        )),
        74 => Some((
            ServerCommandType::Pong,
            ServerCommandData::Pong {
                seq: read_u32(bytes, 1)?,
                client_time_ms: read_u32(bytes, 5)?,
            },
        )),
        75 => Some((
            ServerCommandType::SetCharTalents,
            ServerCommandData::SetCharTalents {
                values: bytes.get(1..26)?.try_into().ok()?,
            },
        )),
        76 => Some((
            ServerCommandType::SetWeather,
            ServerCommandData::SetWeather {
                kind: *bytes.get(1)?,
                intensity: *bytes.get(2)?,
                duration_ticks: read_u16(bytes, 3)?,
                tint: [
                    *bytes.get(5)?,
                    *bytes.get(6)?,
                    *bytes.get(7)?,
                    *bytes.get(8)?,
                ],
                flags: *bytes.get(9)?,
            },
        )),
        77 => Some((
            ServerCommandType::SetCompletionData,
            ServerCommandData::SetCompletionData {
                labyrinth_progress: *bytes.get(1)?,
                pentagram_solves: read_u32(bytes, 2)?,
                first_kill_bits: [
                    read_u32(bytes, 6)?,
                    read_u32(bytes, 10)?,
                    read_u32(bytes, 14)?,
                    read_u32(bytes, 18)?,
                ],
                explorer_point_bits: [
                    read_u32(bytes, 22)?,
                    read_u32(bytes, 26)?,
                    read_u32(bytes, 30)?,
                    read_u32(bytes, 34)?,
                ],
                quest_completion_bits: read_u32(bytes, 38)?,
                quest_started_bits: read_u32(bytes, 42)?,
                quest_item_obtained_bits: read_u32(bytes, 46)?,
                tutorial_step: *bytes.get(50)?,
                quest_subitem_bits: read_u32(bytes, 51)?,
            },
        )),
        78 => Some((
            ServerCommandType::SetCharRuneState,
            ServerCommandData::SetCharRuneState {
                active_rune: *bytes.get(1)?,
                cooldown_remaining_ticks: read_u16(bytes, 2)?,
            },
        )),
        79 => {
            let start_index = read_u16(bytes, 1)?;
            let count = usize::from(*bytes.get(3)?);
            Some((
                ServerCommandType::SetLight8,
                ServerCommandData::SetLight8 {
                    start_index,
                    values: bytes.get(4..4 + count)?.to_vec(),
                },
            ))
        }
        80 => {
            let start_index = read_u16(bytes, 1)?;
            let count = usize::from(*bytes.get(3)?);
            Some((
                ServerCommandType::SetAmbient8,
                ServerCommandData::SetAmbient8 {
                    start_index,
                    values: bytes.get(4..4 + count)?.to_vec(),
                },
            ))
        }
        81 => {
            let count = usize::from(read_u16(bytes, 1)?);
            let body = bytes.get(3..3 + count * crate::lighting::LIGHT_SOURCE_WIRE_LEN)?;
            let sources = body
                .chunks_exact(crate::lighting::LIGHT_SOURCE_WIRE_LEN)
                .map(crate::lighting::LightSource::decode)
                .collect::<Option<Vec<_>>>()?;
            Some((
                ServerCommandType::SetLightSources,
                ServerCommandData::SetLightSources { sources },
            ))
        }
        82 => {
            let len = usize::from(read_u16(bytes, 6)?);
            let text = bytes.get(ANNOUNCEMENT_HEADER_LEN..ANNOUNCEMENT_HEADER_LEN + len)?;
            Some((
                ServerCommandType::Announcement,
                ServerCommandData::Announcement {
                    kind: AnnouncementKind::from_u8(*bytes.get(1)?),
                    seconds_remaining: read_u32(bytes, 2)?,
                    message: String::from_utf8_lossy(text).into_owned(),
                },
            ))
        }
        83 => Some((
            ServerCommandType::SetItemCount,
            ServerCommandData::SetItemCount {
                area: ItemCountArea::from_u8(*bytes.get(1)?)?,
                index: *bytes.get(2)?,
                count: read_u16(bytes, 3)?,
            },
        )),
        84 => Some((
            ServerCommandType::SetDepotMeta,
            ServerCommandData::SetDepotMeta {
                active_tab: *bytes.get(1)?,
                unlocked_tabs: *bytes.get(2)?,
                bank_balance: read_i32(bytes, 4)?,
            },
        )),
        _ => None,
    }
}

#[derive(Debug)]
pub struct ServerCommand {
    pub header: ServerCommandType,
    pub structured_data: ServerCommandData,
    pub _payload: Vec<u8>,
}

impl ServerCommand {
    /// Decodes a structured server command from raw packet bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Raw packet bytes including the command opcode.
    ///
    /// # Returns
    ///
    /// * `Some(ServerCommand)` when decoding succeeds, otherwise `None`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        let header = from_bytes(bytes)?;
        let _payload = bytes[1..].to_vec();
        Some(ServerCommand {
            header: header.0,
            structured_data: header.1,
            _payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_packet(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 16];
        bytes[0] = opcode;
        for (i, &b) in payload.iter().enumerate() {
            if i + 1 < 16 {
                bytes[i + 1] = b;
            }
        }
        bytes
    }

    #[test]
    fn parse_empty_opcode() {
        let pkt = make_packet(0, &[]);
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert!(matches!(cmd.structured_data, ServerCommandData::Empty));
    }

    #[test]
    fn parse_tick() {
        let mut pkt = vec![0u8; 16];
        pkt[0] = 27; // Tick opcode
        pkt[1] = 42; // ctick value
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        match cmd.structured_data {
            ServerCommandData::Tick { ctick } => assert_eq!(ctick, 42),
            _ => panic!("Expected Tick variant"),
        }
    }

    #[test]
    fn parse_set_char_mode() {
        let pkt = make_packet(6, &[3]); // Mode=3
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        match cmd.structured_data {
            ServerCommandData::SetCharMode { mode } => assert_eq!(mode, 3),
            _ => panic!("Expected SetCharMode variant"),
        }
    }

    #[test]
    fn parse_scroll_right() {
        let pkt = make_packet(30, &[]);
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert!(matches!(cmd.header, ServerCommandType::ScrollRight));
    }

    #[test]
    fn parse_set_origin() {
        let mut pkt = vec![0u8; 16];
        pkt[0] = 44; // SetOrigin
        let x: i16 = 100;
        let y: i16 = 200;
        pkt[1..3].copy_from_slice(&x.to_le_bytes());
        pkt[3..5].copy_from_slice(&y.to_le_bytes());
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        match cmd.structured_data {
            ServerCommandData::SetOrigin { x: ox, y: oy } => {
                assert_eq!(ox, 100);
                assert_eq!(oy, 200);
            }
            _ => panic!("Expected SetOrigin variant"),
        }
    }

    #[test]
    fn parse_empty_bytes_returns_none() {
        assert!(ServerCommand::from_bytes(&[]).is_none());
    }

    #[test]
    fn parse_login_ok() {
        let pkt = make_packet(34, &[]);
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert!(matches!(cmd.header, ServerCommandType::LoginOk));
    }

    // -- SV_SETLIGHT8 (opcode 79) --

    #[test]
    fn parse_set_light8_run() {
        let pkt = [79u8, 0x00, 0x10, 3, 65, 12, 0];
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert_eq!(cmd.header, ServerCommandType::SetLight8);
        match cmd.structured_data {
            ServerCommandData::SetLight8 {
                start_index,
                values,
            } => {
                assert_eq!(start_index, 0x1000);
                assert_eq!(values, vec![65, 12, 0]);
            }
            other => panic!("Expected SetLight8, got {other:?}"),
        }
    }

    #[test]
    fn item_count_encode_parse_roundtrip() {
        let pkt = encode_item_count(ItemCountArea::Look, 61, 250);
        let mut last = -1;
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last).unwrap(),
            ITEM_COUNT_PACKET_LEN
        );
        match ServerCommand::from_bytes(&pkt).unwrap().structured_data {
            ServerCommandData::SetItemCount { area, index, count } => {
                assert_eq!((area, index, count), (ItemCountArea::Look, 61, 250));
            }
            other => panic!("Expected SetItemCount, got {other:?}"),
        }
        let huge = encode_item_count(ItemCountArea::Cursor, 0, 1_000_000);
        assert_eq!(u16::from_le_bytes([huge[3], huge[4]]), u16::MAX);
        let mut bad_area = pkt;
        bad_area[1] = 9;
        assert!(ServerCommand::from_bytes(&bad_area).is_none());
    }

    #[test]
    fn depot_meta_encode_parse_roundtrip() {
        let pkt = encode_depot_meta(2, 4, 123_456);
        let mut last = -1;
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last).unwrap(),
            DEPOT_META_PACKET_LEN
        );
        match ServerCommand::from_bytes(&pkt).unwrap().structured_data {
            ServerCommandData::SetDepotMeta {
                active_tab,
                unlocked_tabs,
                bank_balance,
            } => {
                assert_eq!((active_tab, unlocked_tabs, bank_balance), (2, 4, 123_456));
            }
            other => panic!("Expected SetDepotMeta, got {other:?}"),
        }
    }

    #[test]
    fn announcement_encode_parse_roundtrip() {
        let pkt = encode_announcement(AnnouncementKind::Restart, 600, "Patch day — back soon");
        let mut last = -1;
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last).unwrap(),
            pkt.len()
        );
        assert!(ServerCommandType::get_expected_length(&pkt[..7], &mut last).is_err());
        match ServerCommand::from_bytes(&pkt).unwrap().structured_data {
            ServerCommandData::Announcement {
                kind,
                seconds_remaining,
                message,
            } => {
                assert_eq!(kind, AnnouncementKind::Restart);
                assert_eq!(seconds_remaining, 600);
                assert_eq!(message, "Patch day — back soon");
            }
            other => panic!("Expected Announcement, got {other:?}"),
        }
        assert!(ServerCommand::from_bytes(&pkt[..pkt.len() - 1]).is_none());
    }

    #[test]
    fn announcement_truncates_long_message_at_char_boundary() {
        let message = "é".repeat(MAX_ANNOUNCEMENT_LEN);
        let pkt = encode_announcement(AnnouncementKind::Notice, 0, &message);
        assert!(pkt.len() - ANNOUNCEMENT_HEADER_LEN <= MAX_ANNOUNCEMENT_LEN);
        match ServerCommand::from_bytes(&pkt).unwrap().structured_data {
            ServerCommandData::Announcement { message, .. } => {
                assert!(message.chars().all(|c| c == 'é'));
            }
            other => panic!("Expected Announcement, got {other:?}"),
        }
    }

    #[test]
    fn parse_set_light8_rejects_truncated_run() {
        let pkt = [79u8, 0x05, 0x00, 4, 1, 2];
        assert!(ServerCommand::from_bytes(&pkt).is_none());
    }

    #[test]
    fn set_light8_expected_length_uses_count() {
        let mut last = -1;
        let pkt = [79u8, 0, 0, 200];
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last).unwrap(),
            204
        );
        assert!(ServerCommandType::get_expected_length(&pkt[..3], &mut last).is_err());
    }

    #[test]
    fn parse_set_ambient8_run() {
        let pkt = [80u8, 0x02, 0x00, 2, 65, 9];
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        match cmd.structured_data {
            ServerCommandData::SetAmbient8 {
                start_index,
                values,
            } => {
                assert_eq!(start_index, 2);
                assert_eq!(values, vec![65, 9]);
            }
            other => panic!("Expected SetAmbient8, got {other:?}"),
        }
    }

    #[test]
    fn parse_set_light_sources_and_length() {
        use crate::lighting::{LightSource, LightSourceKind};
        let a = LightSource {
            x: 40,
            y: 41,
            kind: LightSourceKind::Item,
            strength: 120,
        };
        let b = LightSource {
            x: 3,
            y: 4,
            kind: LightSourceKind::Character,
            strength: 60,
        };
        let mut pkt = vec![81u8, 2, 0];
        pkt.extend(a.encode());
        pkt.extend(b.encode());
        let mut last = -1;
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last).unwrap(),
            pkt.len()
        );
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        match cmd.structured_data {
            ServerCommandData::SetLightSources { sources } => assert_eq!(sources, vec![a, b]),
            other => panic!("Expected SetLightSources, got {other:?}"),
        }
        assert!(ServerCommand::from_bytes(&pkt[..pkt.len() - 1]).is_none());
    }

    #[test]
    fn retired_nibble_light_opcodes_are_unknown() {
        for op in [45u8, 66, 67, 68] {
            assert_eq!(ServerCommandType::from(op), ServerCommandType::Empty);
        }
    }

    // -- SV_WEATHER (opcode 76) --

    #[test]
    fn parse_set_weather_roundtrip() {
        let pkt: [u8; 10] = [76, 4, 200, 0x10, 0x00, 220, 60, 30, 90, 0b1000_0001];
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert_eq!(cmd.header, ServerCommandType::SetWeather);
        match cmd.structured_data {
            ServerCommandData::SetWeather {
                kind,
                intensity,
                duration_ticks,
                tint,
                flags,
            } => {
                assert_eq!(kind, 4);
                assert_eq!(intensity, 200);
                assert_eq!(duration_ticks, 0x0010);
                assert_eq!(tint, [220, 60, 30, 90]);
                assert_eq!(flags, 0b1000_0001);
            }
            _ => panic!("Expected SetWeather variant"),
        }
    }

    #[test]
    fn set_weather_expected_length_is_ten() {
        let pkt = make_packet(76, &[0; 9]);
        let mut last_n = 0i32;
        let len = ServerCommandType::get_expected_length(&pkt, &mut last_n).unwrap();
        assert_eq!(len, 10);
    }

    #[test]
    fn set_weather_opcode_decodes_from_u8() {
        assert_eq!(ServerCommandType::from(76), ServerCommandType::SetWeather);
    }

    // -- SV_COMPLETIONDATA (opcode 77) --

    #[test]
    fn parse_set_completion_data_roundtrip() {
        let mut pkt = [0u8; 55];
        pkt[0] = 77;
        pkt[1] = 7; // labyrinth_progress
        pkt[2..6].copy_from_slice(&42u32.to_le_bytes()); // pentagram_solves
        pkt[6..10].copy_from_slice(&1u32.to_le_bytes());
        pkt[10..14].copy_from_slice(&2u32.to_le_bytes());
        pkt[14..18].copy_from_slice(&3u32.to_le_bytes());
        pkt[18..22].copy_from_slice(&4u32.to_le_bytes()); // first_kill_bits
        pkt[22..26].copy_from_slice(&5u32.to_le_bytes());
        pkt[26..30].copy_from_slice(&6u32.to_le_bytes());
        pkt[30..34].copy_from_slice(&7u32.to_le_bytes());
        pkt[34..38].copy_from_slice(&8u32.to_le_bytes()); // explorer_point_bits
        pkt[38..42].copy_from_slice(&9u32.to_le_bytes()); // quest_completion_bits
        pkt[42..46].copy_from_slice(&10u32.to_le_bytes()); // quest_started_bits
        pkt[46..50].copy_from_slice(&11u32.to_le_bytes()); // quest_item_obtained_bits
        pkt[50] = 5; // tutorial_step
        pkt[51..55].copy_from_slice(&12u32.to_le_bytes()); // quest_subitem_bits

        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert_eq!(cmd.header, ServerCommandType::SetCompletionData);
        match cmd.structured_data {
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
                assert_eq!(labyrinth_progress, 7);
                assert_eq!(pentagram_solves, 42);
                assert_eq!(first_kill_bits, [1, 2, 3, 4]);
                assert_eq!(explorer_point_bits, [5, 6, 7, 8]);
                assert_eq!(quest_completion_bits, 9);
                assert_eq!(quest_started_bits, 10);
                assert_eq!(quest_item_obtained_bits, 11);
                assert_eq!(tutorial_step, 5);
                assert_eq!(quest_subitem_bits, 12);
            }
            _ => panic!("Expected SetCompletionData variant"),
        }
    }

    #[test]
    fn set_completion_data_expected_length_is_55() {
        let pkt = make_packet(77, &[0; 54]);
        let mut last_n = 0i32;
        let len = ServerCommandType::get_expected_length(&pkt, &mut last_n).unwrap();
        assert_eq!(len, 55);
    }

    #[test]
    fn set_completion_data_opcode_decodes_from_u8() {
        assert_eq!(
            ServerCommandType::from(77),
            ServerCommandType::SetCompletionData
        );
    }

    #[test]
    fn set_char_spell_roundtrip_carries_power() {
        let pkt = make_packet(46, &[3, 0, 0, 0, 0x65, 0x41, 16, 0, 0xfe, 0, 105, 0]);
        let mut last_n = 0i32;
        assert_eq!(
            ServerCommandType::get_expected_length(&pkt, &mut last_n).unwrap(),
            13
        );
        match ServerCommand::from_bytes(&pkt).unwrap().structured_data {
            ServerCommandData::SetCharSpell {
                index,
                spell,
                skill_nr,
                power,
                ..
            } => {
                assert_eq!((index, spell, skill_nr, power), (3, 16741, 254, 105));
            }
            _ => panic!("Expected SetCharSpell variant"),
        }
    }

    #[test]
    fn set_char_rune_state_roundtrip() {
        let pkt = make_packet(78, &[2, 0x34, 0x12]);
        let cmd = ServerCommand::from_bytes(&pkt).unwrap();
        assert_eq!(cmd.header, ServerCommandType::SetCharRuneState);
        match cmd.structured_data {
            ServerCommandData::SetCharRuneState {
                active_rune,
                cooldown_remaining_ticks,
            } => {
                assert_eq!(active_rune, 2);
                assert_eq!(cooldown_remaining_ticks, 0x1234);
            }
            _ => panic!("Expected SetCharRuneState variant"),
        }
    }

    #[test]
    fn set_char_rune_state_expected_length_is_4() {
        let pkt = make_packet(78, &[0; 3]);
        let mut last_n = 0i32;
        let len = ServerCommandType::get_expected_length(&pkt, &mut last_n).unwrap();
        assert_eq!(len, 4);
    }

    #[test]
    fn set_char_rune_state_opcode_decodes_from_u8() {
        assert_eq!(
            ServerCommandType::from(78),
            ServerCommandType::SetCharRuneState
        );
    }
}
