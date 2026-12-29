/// Opcode byte for outgoing client commands (first byte of the 16-byte wire
/// packet).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ClientCommandType {
    _Empty = 0,
    CmdMove = 5,
    CmdPickup = 6,
    CmdAttack = 7,
    CmdMode = 8,
    CmdInv = 9,
    CmdStat = 10,
    CmdDrop = 11,
    CmdGive = 12,
    CmdLook = 13,
    CmdInput1 = 14,
    CmdInput2 = 15,
    CmdInvLook = 16,
    CmdLookItem = 17,
    CmdUse = 18,
    CmdTurn = 20,
    CmdAutoLook = 21,
    CmdInput3 = 22,
    CmdInput4 = 23,
    CmdReset = 24,
    CmdShop = 25,
    CmdSkill = 26,
    CmdInput5 = 27,
    CmdInput6 = 28,
    CmdInput7 = 29,
    CmdInput8 = 30,
    CmdExit = 31,
    Ping = 34,
    ApiLogin = 35,
    /// Auto-loot a grave at the given tile coordinates.
    ///
    /// Encoded identically to `CmdUse` (i16 x + i32 y). The server silently
    /// transfers every item matching the player's uploaded
    /// [`AutolootConfig`](crate::autoloot::AutolootConfig) (plus gold when
    /// enabled) from the tombstone corpse at that position.
    CmdAutoloot = 36,
    /// Spend one talent point on the node identified by `(layer, mask)`.
    ///
    /// Wire format:
    /// * byte 0: opcode `37`
    /// * byte 1: `layer: u8`
    /// * byte 2: `mask: u8`
    /// * bytes 3..16: zero-padding
    CmdLearnTalent = 37,
    /// Refund all spent talent points.  No payload (all-zero past the opcode).
    CmdResetTalents = 38,
    /// Set the caller's active Seyan'Du rune.
    ///
    /// Wire format:
    /// * byte 0: opcode `39`
    /// * byte 1: rune slot index (`0..=3`, see `core::seyan_runes::SeyanRune`)
    /// * bytes 2..16: zero-padding
    CmdSetActiveRune = 39,
    /// Upload the caller's grave auto-loot preferences.
    ///
    /// Wire format:
    /// * byte 0: opcode `40`
    /// * bytes 1..5: [`AutolootConfig::to_wire_bytes`](crate::autoloot::AutolootConfig::to_wire_bytes)
    /// * bytes 5..16: zero-padding
    CmdAutolootConfig = 40,
    /// Bank depot tab management (select tab, unlock next tab, sort active tab).
    ///
    /// Wire format:
    /// * byte 0: opcode `41`
    /// * byte 1: [`crate::depot::DepotActionKind`] as `u8`
    /// * byte 2: target 0-based tab index (`0..7`)
    /// * bytes 3..16: zero-padding
    CmdDepotAction = 41,
    CmdCTick = 255,
}

impl From<u8> for ClientCommandType {
    fn from(value: u8) -> Self {
        match value {
            0 => ClientCommandType::_Empty,
            5 => ClientCommandType::CmdMove,
            6 => ClientCommandType::CmdPickup,
            7 => ClientCommandType::CmdAttack,
            8 => ClientCommandType::CmdMode,
            9 => ClientCommandType::CmdInv,
            10 => ClientCommandType::CmdStat,
            11 => ClientCommandType::CmdDrop,
            12 => ClientCommandType::CmdGive,
            13 => ClientCommandType::CmdLook,
            14 => ClientCommandType::CmdInput1,
            15 => ClientCommandType::CmdInput2,
            16 => ClientCommandType::CmdInvLook,
            17 => ClientCommandType::CmdLookItem,
            18 => ClientCommandType::CmdUse,
            20 => ClientCommandType::CmdTurn,
            21 => ClientCommandType::CmdAutoLook,
            22 => ClientCommandType::CmdInput3,
            23 => ClientCommandType::CmdInput4,
            24 => ClientCommandType::CmdReset,
            25 => ClientCommandType::CmdShop,
            26 => ClientCommandType::CmdSkill,
            27 => ClientCommandType::CmdInput5,
            28 => ClientCommandType::CmdInput6,
            29 => ClientCommandType::CmdInput7,
            30 => ClientCommandType::CmdInput8,
            31 => ClientCommandType::CmdExit,
            34 => ClientCommandType::Ping,
            35 => ClientCommandType::ApiLogin,
            36 => ClientCommandType::CmdAutoloot,
            37 => ClientCommandType::CmdLearnTalent,
            38 => ClientCommandType::CmdResetTalents,
            39 => ClientCommandType::CmdSetActiveRune,
            40 => ClientCommandType::CmdAutolootConfig,
            41 => ClientCommandType::CmdDepotAction,
            255 => ClientCommandType::CmdCTick,
            _ => {
                log::error!("Unknown client command type: {}", value);
                ClientCommandType::_Empty
            }
        }
    }
}

/// A single outgoing command to the game server.
///
/// Serialised to a fixed 16-byte packet by [`to_bytes`](Self::to_bytes).
#[derive(Debug)]
pub struct ClientCommand {
    pub header: ClientCommandType,
    payload: Vec<u8>,
    context: Option<String>,
}

impl ClientCommand {
    fn new(header: ClientCommandType, payload: Vec<u8>) -> Self {
        Self {
            header,
            payload,
            context: None,
        }
    }

    /// Returns a human-readable description of this command for logging.
    ///
    /// # Returns
    ///
    /// * Value returned by `get_description`.
    pub fn get_description(&self) -> String {
        if let Some(ctx) = &self.context {
            format!("{:?} ({})", self.header, ctx)
        } else {
            format!("{:?}", self.header)
        }
    }

    /// Serializes the command into the on-wire 16-byte packet format.
    ///
    /// # Returns
    ///
    /// * Value returned by `to_bytes`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + self.payload.len());
        bytes.push(self.header as u8);
        bytes.extend_from_slice(&self.payload);
        while bytes.len() < 16 {
            bytes.push(0);
        }
        bytes
    }

    fn cmd_xy_i16_i32(cmd: ClientCommandType, x: i16, y: i32) -> Self {
        let mut payload = Vec::with_capacity(6);
        payload.extend_from_slice(&x.to_le_bytes());
        payload.extend_from_slice(&y.to_le_bytes());
        Self::new(cmd, payload)
    }

    fn cmd_u32(cmd: ClientCommandType, x: u32) -> Self {
        let mut payload = Vec::with_capacity(4);
        payload.extend_from_slice(&x.to_le_bytes());
        Self::new(cmd, payload)
    }

    fn cmd_u32_u32_u32(cmd: ClientCommandType, x: u32, y: u32, z: u32) -> Self {
        let mut payload = Vec::with_capacity(12);
        payload.extend_from_slice(&x.to_le_bytes());
        payload.extend_from_slice(&y.to_le_bytes());
        payload.extend_from_slice(&z.to_le_bytes());
        Self::new(cmd, payload)
    }

    fn cmd_u32_u32(cmd: ClientCommandType, x: u32, y: u32) -> Self {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&x.to_le_bytes());
        payload.extend_from_slice(&y.to_le_bytes());
        Self::new(cmd, payload)
    }

    /// Creates an API-ticket login packet.
    ///
    /// # Arguments
    ///
    /// * `ticket` - Value passed to `new_api_login`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_api_login`.
    pub fn new_api_login(ticket: u64) -> Self {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&ticket.to_le_bytes());
        let mut cmd = Self::new(ClientCommandType::ApiLogin, payload);
        cmd.context = Some(format!("ticket={ticket}"));
        cmd
    }

    /// Creates a chat input chunk packet.
    ///
    /// # Arguments
    ///
    /// * `kind` - Value passed to `new_input_chunk`.
    /// * `chunk` - Value passed to `new_input_chunk`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_input_chunk`.
    pub fn new_input_chunk(kind: ClientCommandType, chunk: &[u8]) -> Self {
        let mut payload = vec![0u8; 15];
        let n = chunk.len().min(15);
        payload[..n].copy_from_slice(&chunk[..n]);
        Self::new(kind, payload)
    }

    /// Splits up to 120 bytes across 8 CmdInput packets (mirrors main.c `say`).
    ///
    /// # Arguments
    ///
    /// * `text` - Text used by this function.
    ///
    /// # Returns
    ///
    /// * Value returned by `new_say_packets`.
    pub fn new_say_packets(text: &[u8]) -> Vec<Self> {
        let kinds = [
            ClientCommandType::CmdInput1,
            ClientCommandType::CmdInput2,
            ClientCommandType::CmdInput3,
            ClientCommandType::CmdInput4,
            ClientCommandType::CmdInput5,
            ClientCommandType::CmdInput6,
            ClientCommandType::CmdInput7,
            ClientCommandType::CmdInput8,
        ];

        let mut out = Vec::with_capacity(8);
        for (i, kind) in kinds.into_iter().enumerate() {
            let start = i * 15;
            if start >= text.len() {
                out.push(Self::new_input_chunk(kind, &[]));
                continue;
            }
            let end = (start + 15).min(text.len());
            out.push(Self::new_input_chunk(kind, &text[start..end]));
        }
        out
    }

    /// Creates a `CL_CTICK` synchronisation packet.
    ///
    /// # Arguments
    ///
    /// * `rtick` - Value passed to `new_tick`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_tick`.
    pub fn new_tick(rtick: u32) -> Self {
        Self::cmd_u32(ClientCommandType::CmdCTick, rtick)
    }

    /// Creates a `CL_PING` packet for latency measurement.
    ///
    /// # Arguments
    ///
    /// * `seq` - Value passed to `new_ping`.
    /// * `client_time_ms` - Value passed to `new_ping`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_ping`.
    pub fn new_ping(seq: u32, client_time_ms: u32) -> Self {
        Self::cmd_u32_u32(ClientCommandType::Ping, seq, client_time_ms)
    }

    /// Creates a movement command toward the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_move`.
    pub fn new_move(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdMove, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a pick-up-item command at the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_pickup`.
    pub fn new_pickup(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdPickup, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a drop-item command at the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_drop`.
    pub fn new_drop(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdDrop, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a turn-toward command at the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_turn`.
    pub fn new_turn(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdTurn, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a use-item command at the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_use`.
    pub fn new_use(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdUse, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a look-at-item command at the given map coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_look_item`.
    pub fn new_look_item(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdLookItem, x, y);
        cmd.context = Some(format!("x={} y={}", x, y));
        cmd
    }

    /// Creates a mode-change command (e.g. fight/protect/normal).
    ///
    /// # Arguments
    ///
    /// * `mode` - Value passed to `new_mode`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_mode`.
    pub fn new_mode(mode: i16) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdMode, mode, 0);
        cmd.context = Some(format!("mode={}", mode));
        cmd
    }

    /// Creates a reset command to clear the server-side movement target.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_reset`.
    pub fn new_reset() -> Self {
        Self::cmd_xy_i16_i32(ClientCommandType::CmdReset, 0, 0)
    }

    /// Creates a shop interaction command (buy/sell).
    ///
    /// # Arguments
    ///
    /// * `shop_nr` - Value passed to `new_shop`.
    /// * `action` - Value passed to `new_shop`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_shop`.
    pub fn new_shop(shop_nr: i16, action: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdShop, shop_nr, action);
        cmd.context = Some(format!("shop_nr={} action={}", shop_nr, action));
        cmd
    }

    /// Creates a stat-raise command for attributes, HP, endurance, or mana.
    ///
    /// # Arguments
    ///
    /// * `which` - Value passed to `new_stat`.
    /// * `value` - Value used by this function.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_stat`.
    pub fn new_stat(which: i16, value: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdStat, which, value);
        cmd.context = Some(format!("which={} value={}", which, value));
        cmd
    }

    /// Creates an attack command targeting a character by number.
    ///
    /// # Arguments
    ///
    /// * `target` - Value passed to `new_attack`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_attack`.
    pub fn new_attack(target: u32) -> Self {
        let mut cmd = Self::cmd_u32(ClientCommandType::CmdAttack, target);
        cmd.context = Some(format!("target={}", target));
        cmd
    }

    /// Creates a give-to-character command.
    ///
    /// # Arguments
    ///
    /// * `target` - Value passed to `new_give`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_give`.
    pub fn new_give(target: u32) -> Self {
        let mut cmd = Self::cmd_u32(ClientCommandType::CmdGive, target);
        cmd.context = Some(format!("target={}", target));
        cmd
    }

    /// Creates a look-at command for a character by number.
    ///
    /// # Arguments
    ///
    /// * `target` - Value passed to `new_look`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_look`.
    pub fn new_look(target: u32) -> Self {
        let mut cmd = Self::cmd_u32(ClientCommandType::CmdLook, target);
        cmd.context = Some(format!("target={}", target));
        cmd
    }

    /// Creates a graceful disconnect command.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_exit`.
    pub fn new_exit() -> Self {
        Self::cmd_u32(ClientCommandType::CmdExit, 0)
    }

    /// Creates an auto-look request for a specific target.
    ///
    /// # Arguments
    ///
    /// * `lookat` - Value passed to `new_autolook`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_autolook`.
    pub fn new_autolook(lookat: u32) -> Self {
        Self::cmd_u32(ClientCommandType::CmdAutoLook, lookat)
    }

    /// Creates an inventory interaction command.
    ///
    /// # Arguments
    ///
    /// * `a` - Value passed to `new_inv`.
    /// * `b` - Value passed to `new_inv`.
    /// * `selected_char` - Value passed to `new_inv`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_inv`.
    pub fn new_inv(a: u32, b: u32, selected_char: u32) -> Self {
        let mut cmd = Self::cmd_u32_u32_u32(ClientCommandType::CmdInv, a, b, selected_char);
        cmd.context = Some(format!("a={} b={} selected_char={}", a, b, selected_char));

        cmd
    }

    /// Creates an inventory-look command to inspect an item.
    ///
    /// # Arguments
    ///
    /// * `a` - Value passed to `new_inv_look`.
    /// * `b` - Value passed to `new_inv_look`.
    /// * `c` - Value passed to `new_inv_look`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_inv_look`.
    pub fn new_inv_look(a: u32, b: u32, c: u32) -> Self {
        let mut cmd = Self::cmd_u32_u32_u32(ClientCommandType::CmdInvLook, a, b, c);
        cmd.context = Some(format!("a={} b={} c={}", a, b, c));
        cmd
    }

    /// Creates an auto-loot graves command targeting the tombstone at `(x, y)`.
    ///
    /// The server will silently take every item matching the player's
    /// uploaded [`AutolootConfig`](crate::autoloot::AutolootConfig) from the
    /// corpse whose tombstone is at the given world tile coordinates.
    ///
    /// # Arguments
    ///
    /// * `x` - World tile X coordinate of the tombstone.
    /// * `y` - World tile Y coordinate of the tombstone.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_autoloot_graves`.
    pub fn new_autoloot_graves(x: i16, y: i32) -> Self {
        let mut cmd = Self::cmd_xy_i16_i32(ClientCommandType::CmdAutoloot, x, y);
        cmd.context = Some(format!("x={x} y={y}"));
        cmd
    }

    /// Creates a skill-use command.
    ///
    /// # Arguments
    ///
    /// * `skill` - Value passed to `new_skill`.
    /// * `selected_char` - Value passed to `new_skill`.
    /// * `attrib0` - Value passed to `new_skill`.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_skill`.
    pub fn new_skill(skill: u32, selected_char: u32, attrib0: u32) -> Self {
        let mut cmd =
            Self::cmd_u32_u32_u32(ClientCommandType::CmdSkill, skill, selected_char, attrib0);
        cmd.context = Some(format!(
            "skill={} selected_char={} attrib0={}",
            skill, selected_char, attrib0
        ));
        cmd
    }

    /// Creates a learn-talent command for the given packed slot.
    ///
    /// # Arguments
    ///
    /// * `slot` - Packed talent-tree slot of the node to learn.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_learn_talent`.
    pub fn new_learn_talent(slot: crate::talent_trees::TalentRef) -> Self {
        let payload = vec![slot.layer, slot.mask];
        let mut cmd = Self::new(ClientCommandType::CmdLearnTalent, payload);
        cmd.context = Some(format!("layer={} mask=0x{:02x}", slot.layer, slot.mask));
        cmd
    }

    /// Creates a reset-all-talents command.  Has no payload.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_reset_talents`.
    pub fn new_reset_talents() -> Self {
        Self::new(ClientCommandType::CmdResetTalents, Vec::new())
    }

    /// Creates a set-active-rune command for the given Seyan'Du rune slot.
    ///
    /// # Arguments
    ///
    /// * `rune_idx` - Rune slot index (`0..=3`).
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_set_active_rune`.
    pub fn new_set_active_rune(rune_idx: u8) -> Self {
        let mut cmd = Self::new(ClientCommandType::CmdSetActiveRune, vec![rune_idx]);
        cmd.context = Some(format!("rune_idx={rune_idx}"));
        cmd
    }

    /// Creates an auto-loot configuration upload packet.
    ///
    /// # Arguments
    ///
    /// * `config` - Preferences to send to the server.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_autoloot_config`.
    pub fn new_autoloot_config(config: &crate::autoloot::AutolootConfig) -> Self {
        let mut cmd = Self::new(
            ClientCommandType::CmdAutolootConfig,
            config.to_wire_bytes().to_vec(),
        );
        cmd.context = Some(format!(
            "categories=0x{:03x} ratling>={:?} greenling>={:?}",
            config.categories.bits(),
            config.ratling_min_rank,
            config.greenling_min_rank
        ));
        cmd
    }

    /// Creates a bank depot action command (select tab, unlock tab, or sort tab).
    ///
    /// # Arguments
    ///
    /// * `action` - Depot action to perform.
    /// * `tab` - 0-based depot tab index (`0..7`).
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new_depot_action`.
    pub fn new_depot_action(action: crate::depot::DepotActionKind, tab: u8) -> Self {
        let mut cmd = Self::new(ClientCommandType::CmdDepotAction, vec![action as u8, tab]);
        cmd.context = Some(format!("action={action:?} tab={tab}"));
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_bytes_always_16() {
        let cmd = ClientCommand::new_exit();
        assert_eq!(cmd.to_bytes().len(), 16);
    }

    #[test]
    fn autoloot_graves_opcode_and_coords() {
        let cmd = ClientCommand::new_autoloot_graves(100, 200);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdAutoloot as u8);
        assert_eq!(bytes[0], 36u8, "CmdAutoloot must be opcode 36");
        assert_eq!(
            i16::from_le_bytes([bytes[1], bytes[2]]),
            100i16,
            "x coordinate mismatch"
        );
        assert_eq!(
            i32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]),
            200i32,
            "y coordinate mismatch"
        );
    }

    #[test]
    fn autoloot_graves_roundtrip_negative_x() {
        let cmd = ClientCommand::new_autoloot_graves(-1, 999);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], 36u8);
        assert_eq!(i16::from_le_bytes([bytes[1], bytes[2]]), -1i16);
        assert_eq!(
            i32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]),
            999i32
        );
    }

    #[test]
    fn autoloot_config_opcode_and_payload_roundtrip() {
        use crate::autoloot::{AutolootCategories, AutolootConfig, EyeRank};

        let cfg = AutolootConfig {
            categories: AutolootCategories::GOLD | AutolootCategories::QUEST_ITEMS,
            ratling_min_rank: EyeRank::Baron,
            greenling_min_rank: EyeRank::King,
        };
        let bytes = ClientCommand::new_autoloot_config(&cfg).to_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], ClientCommandType::CmdAutolootConfig as u8);
        assert_eq!(bytes[0], 40u8, "CmdAutolootConfig must be opcode 40");
        assert_eq!(AutolootConfig::from_wire_bytes(&bytes[1..]), Some(cfg));
        assert_eq!(
            ClientCommandType::from(40u8),
            ClientCommandType::CmdAutolootConfig
        );
    }

    #[test]
    fn tick_opcode_and_payload() {
        let cmd = ClientCommand::new_tick(42);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdCTick as u8);
        assert_eq!(
            u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]),
            42
        );
    }

    #[test]
    fn ping_opcode_and_payload() {
        let cmd = ClientCommand::new_ping(1, 12345);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::Ping as u8);
        assert_eq!(
            u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]),
            1
        );
        assert_eq!(
            u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]),
            12345
        );
    }

    #[test]
    fn move_opcode_and_payload() {
        let cmd = ClientCommand::new_move(100, 200);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdMove as u8);
        assert_eq!(i16::from_le_bytes([bytes[1], bytes[2]]), 100);
        assert_eq!(
            i32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]),
            200
        );
    }

    #[test]
    fn api_login_opcode_and_payload() {
        let cmd = ClientCommand::new_api_login(0xDEAD_BEEF_CAFE_BABE);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::ApiLogin as u8);
        assert_eq!(
            u64::from_le_bytes([
                bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8],
            ]),
            0xDEAD_BEEF_CAFE_BABE
        );
    }

    #[test]
    fn say_packets_always_eight() {
        let pkts = ClientCommand::new_say_packets(b"Hello");
        assert_eq!(pkts.len(), 8);
        // First packet has CmdInput1 opcode
        assert_eq!(pkts[0].to_bytes()[0], ClientCommandType::CmdInput1 as u8);
        // Last packet has CmdInput8 opcode
        assert_eq!(pkts[7].to_bytes()[0], ClientCommandType::CmdInput8 as u8);
    }

    #[test]
    fn say_packets_first_chunk_content() {
        let pkts = ClientCommand::new_say_packets(b"Hi");
        let bytes = pkts[0].to_bytes();
        assert_eq!(bytes[1], b'H');
        assert_eq!(bytes[2], b'i');
    }

    #[test]
    fn exit_opcode() {
        let bytes = ClientCommand::new_exit().to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdExit as u8);
    }

    #[test]
    fn attack_opcode_and_target() {
        let cmd = ClientCommand::new_attack(999);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdAttack as u8);
        assert_eq!(
            u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]),
            999
        );
    }

    #[test]
    fn shop_opcode_and_payload() {
        let cmd = ClientCommand::new_shop(5, 10);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], ClientCommandType::CmdShop as u8);
        assert_eq!(i16::from_le_bytes([bytes[1], bytes[2]]), 5);
        assert_eq!(
            i32::from_le_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]),
            10
        );
    }

    #[test]
    fn get_description_with_context() {
        let cmd = ClientCommand::new_move(10, 20);
        let desc = cmd.get_description();
        assert!(desc.contains("CmdMove"));
        assert!(desc.contains("x=10"));
    }

    #[test]
    fn get_description_without_context() {
        let cmd = ClientCommand::new_exit();
        let desc = cmd.get_description();
        assert!(desc.contains("CmdExit"));
    }

    #[test]
    fn learn_talent_opcode_and_slot() {
        let cmd = ClientCommand::new_learn_talent(crate::talent_trees::TalentRef {
            layer: 1,
            mask: 0x02,
        });
        let bytes = cmd.to_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], 37u8, "CmdLearnTalent must be opcode 37");
        assert_eq!(bytes[0], ClientCommandType::CmdLearnTalent as u8);
        assert_eq!(bytes[1], 1);
        assert_eq!(bytes[2], 0x02);
        for b in &bytes[3..] {
            assert_eq!(*b, 0, "trailing bytes must be zero-padded");
        }
    }

    #[test]
    fn learn_talent_roundtrip_max_slot_bytes() {
        let cmd = ClientCommand::new_learn_talent(crate::talent_trees::TalentRef {
            layer: u8::MAX,
            mask: u8::MAX,
        });
        let bytes = cmd.to_bytes();
        assert_eq!(bytes[0], 37u8);
        assert_eq!(bytes[1], u8::MAX);
        assert_eq!(bytes[2], u8::MAX);
    }

    #[test]
    fn reset_talents_opcode_no_payload() {
        let cmd = ClientCommand::new_reset_talents();
        let bytes = cmd.to_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], 38u8, "CmdResetTalents must be opcode 38");
        assert_eq!(bytes[0], ClientCommandType::CmdResetTalents as u8);
        for b in &bytes[1..] {
            assert_eq!(*b, 0, "reset talents must have empty payload");
        }
    }

    #[test]
    fn learn_and_reset_talents_from_u8_roundtrip() {
        assert_eq!(
            ClientCommandType::from(37u8),
            ClientCommandType::CmdLearnTalent
        );
        assert_eq!(
            ClientCommandType::from(38u8),
            ClientCommandType::CmdResetTalents
        );
    }

    #[test]
    fn set_active_rune_opcode_and_payload() {
        let cmd = ClientCommand::new_set_active_rune(2);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], 39u8, "CmdSetActiveRune must be opcode 39");
        assert_eq!(bytes[0], ClientCommandType::CmdSetActiveRune as u8);
        assert_eq!(bytes[1], 2);
        for b in &bytes[2..] {
            assert_eq!(*b, 0, "trailing bytes must be zero-padded");
        }
    }

    #[test]
    fn set_active_rune_from_u8_roundtrip() {
        assert_eq!(
            ClientCommandType::from(39u8),
            ClientCommandType::CmdSetActiveRune
        );
    }

    #[test]
    fn retired_opcodes_decode_as_empty() {
        assert_eq!(ClientCommandType::from(4u8), ClientCommandType::_Empty);
        assert_eq!(ClientCommandType::from(19u8), ClientCommandType::_Empty);
    }

    #[test]
    fn depot_action_opcode_and_payload() {
        let cmd = ClientCommand::new_depot_action(crate::depot::DepotActionKind::UnlockTab, 2);
        let bytes = cmd.to_bytes();
        assert_eq!(bytes.len(), 16);
        assert_eq!(bytes[0], 41u8);
        assert_eq!(bytes[0], ClientCommandType::CmdDepotAction as u8);
        assert_eq!(bytes[1], crate::depot::DepotActionKind::UnlockTab as u8);
        assert_eq!(bytes[2], 2);
        assert!(bytes[3..].iter().all(|&b| b == 0));
        assert_eq!(
            ClientCommandType::from(41u8),
            ClientCommandType::CmdDepotAction
        );
    }
}
