use crate::state::combat::{may_attack_msg, remember_pvp};
use crate::state::inventory::{do_maygive, do_sort, do_trash_citem};
use crate::state::logging::{do_area_log, do_character_log};
use crate::state::player_actions::do_swap_item;
use crate::state::stacking::{merge_item_stack, split_item_stack};
use crate::state::stats::{
    do_raise_attrib, do_raise_end, do_raise_hp, do_raise_mana, do_raise_skill,
};
use crate::state::visibility::do_add_light;
use core::{
    constants::CharacterFlags, logout_reasons::LogoutReason, server_commands::ServerCommandType,
    string_operations::c_string_to_str,
};

use crate::{
    driver,
    game_state::GameState,
    god::God,
    network_manager,
    player::{
        connection::plr_logout,
        map::{plr_map_remove, plr_map_set},
        notify_character_tile,
    },
    player_logging,
};

/// Port of `plr_cmd_look` from `svr_tick.cpp`
///
/// Handles the client's LOOK command. If the high bit of the supplied id
/// (`co`) is set, the player requested to see a depot slot (bank); otherwise
/// it requests a character/NPC look. Delegates to `do_look_depot` or
/// `do_look_char` on the shared `GameState`.
///
/// # Arguments
/// * `nr` - Player slot index issuing the look
/// * `autoflag` - When true, treat the request as an automatic look
pub fn plr_cmd_look(gs: &mut GameState, nr: usize, autoflag: bool) {
    let co = u16::from_le_bytes([gs.players[nr].inbuf[1], gs.players[nr].inbuf[2]]) as usize;
    let cn = gs.players[nr].usnr;

    // Check if looking at depot (high bit set) or character
    if (co & 0x8000) != 0 {
        // Looking at depot slot
        let depot_slot = co & 0x7fff;
        gs.do_look_depot(cn, depot_slot);
    } else {
        // Looking at character
        let autoflag_int = if autoflag { 1 } else { 0 };
        gs.do_look_char(cn, co, 0, autoflag_int, 0);
    }
}

/// Handle stat change command
///
/// Applies attribute/HP/endurance/mana/skill raises requested by the
/// client. Validates indices and performs repeated raise operations via
/// `GameState` helpers, then requests a character update.
///
/// # Arguments
/// * `_nr` - Player slot index issuing the stat change
pub fn plr_cmd_stat(gs: &mut GameState, _nr: usize) {
    // Read stat index and value from inbuf and apply raises
    let cn = gs.players[_nr].usnr;
    let n = u16::from_le_bytes([gs.players[_nr].inbuf[1], gs.players[_nr].inbuf[2]]) as usize;
    let v = u16::from_le_bytes([gs.players[_nr].inbuf[3], gs.players[_nr].inbuf[4]]) as usize;

    // sanity checks
    if n > 107 || v > 250 {
        return;
    }

    // perform raises
    let points_before = gs.characters[cn].points;
    if n < 5 {
        for _ in 0..v {
            let _ = do_raise_attrib(&mut gs.characters, cn, n as i32);
        }
    } else if n == 5 {
        for _ in 0..v {
            let _ = do_raise_hp(&mut gs.characters, cn);
        }
    } else if n == 6 {
        for _ in 0..v {
            let _ = do_raise_end(&mut gs.characters, cn);
        }
    } else if n == 7 {
        for _ in 0..v {
            let _ = do_raise_mana(&mut gs.characters, cn);
        }
    } else {
        for _ in 0..v {
            let _ = do_raise_skill(&mut gs.characters, cn, (n - 8) as i32);
        }
    }
    if gs.characters[cn].points < points_before {
        crate::quest_completion::record_points_spent(gs, cn);
    }

    // request character update
    crate::state::stats::do_update_char(&mut gs.characters, cn);
}

/// Handle text input commands (1-8)
///
/// Receives a 15-byte chunk of textual input from the client. When the
/// eighth (final) chunk is received the function NUL-terminates the collected
/// input, decodes it to a UTF-8 string, and forwards it to `do_say` for
/// processing as a chat/message.
///
/// # Arguments
/// * `nr` - Player slot index sending the input
/// * `part` - Which 1..8 chunk this call contains
pub fn plr_cmd_input(gs: &mut GameState, nr: usize, part: u8) {
    // Copy 15 bytes of input from inbuf to player input buffer
    let offset = ((part - 1) as usize) * 15;
    for n in 0..15 {
        gs.players[nr].input[offset + n] = gs.players[nr].inbuf[1 + n];
    }

    if part == 8 {
        gs.players[nr].input[105 + 14] = 0;

        let cn = gs.players[nr].usnr;
        let raw = gs.players[nr].input.to_vec();

        let text = c_string_to_str(&raw);

        // Call the server state handler (port of C++ do_say)
        gs.do_say(cn, text);
    }
}

/// Handle client tick update
///
/// Updates server-side bookkeeping for client timing. Reads `rtick` from the
/// client's inbuf, stores it in `players[nr].rtick`, and refreshes the
/// player's `lasttick` timeout to avoid idle/disconnect handling.
///
/// # Arguments
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index sending the tick
pub fn plr_cmd_ctick(
    globals: &core::types::Global,
    players: &mut [crate::server::ServerPlayer],
    nr: usize,
) {
    let ticker = globals.ticker as u32;
    let rtick = u32::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]);
    players[nr].rtick = rtick;
    players[nr].lasttick = ticker;
}

/// Handle client ping request.
///
/// Reads `seq` and `client_time_ms` from the client's inbuf and replies with
/// `SV_PONG`, echoing both values back to the client so it can compute RTT.
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `nr` - Numeric identifier used by this function.
pub fn plr_cmd_ping(gs: &mut GameState, nr: usize) {
    let seq = u32::from_le_bytes([
        gs.players[nr].inbuf[1],
        gs.players[nr].inbuf[2],
        gs.players[nr].inbuf[3],
        gs.players[nr].inbuf[4],
    ]);
    let client_time_ms = u32::from_le_bytes([
        gs.players[nr].inbuf[5],
        gs.players[nr].inbuf[6],
        gs.players[nr].inbuf[7],
        gs.players[nr].inbuf[8],
    ]);

    let mut buf = [0u8; 16];
    buf[0] = ServerCommandType::Pong as u8;
    buf[1..5].copy_from_slice(&seq.to_le_bytes());
    buf[5..9].copy_from_slice(&client_time_ms.to_le_bytes());

    network_manager::xsend(gs, nr, &buf, 16);
}

/// Handle look at item on ground
///
/// Reads coordinates from the client's packet, validates them, and if the
/// tile contains an item calls `do_look_item` to present details to the
/// requesting character.
///
/// # Arguments
/// * `nr` - Player slot index issuing the request
pub fn plr_cmd_look_item(gs: &mut GameState, nr: usize) {
    let x = i32::from(u16::from_le_bytes([
        gs.players[nr].inbuf[1],
        gs.players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        gs.players[nr].inbuf[3],
        gs.players[nr].inbuf[4],
    ]));
    let cn = gs.players[nr].usnr;

    if !(0..core::constants::SERVER_MAPX).contains(&x)
        || !(0..core::constants::SERVER_MAPY).contains(&y)
    {
        log::error!("plr_cmd_look_item: cn={} invalid coords {},{}", cn, x, y);
        return;
    }

    let in_idx = gs.map[(x + y * core::constants::SERVER_MAPX) as usize].it as usize;

    gs.do_look_item(cn, in_idx);
}

/// Handle give item command
///
/// Reads a target character id from the client's packet and sets the
/// giving character's misc action (`DR_GIVE`) and `misc_target1` to
/// perform a give in the next tick.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the give
pub fn plr_cmd_give(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let co = u32::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]) as usize;

    if co >= core::constants::MAXCHARS {
        log::error!("plr_cmd_give: invalid target cn {}", co);
        return;
    }

    let cn = players[nr].usnr;
    let ticker = globals.ticker;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].misc_action = core::constants::DR_GIVE as u16;
    characters[cn].misc_target1 = co as u16;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle turn command
///
/// Reads target coordinates from the client and sets a turn action
/// (`DR_TURN`) so the character will turn toward the specified point on
/// its next action tick. Ignored if the character is in building mode.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the turn
pub fn plr_cmd_turn(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let x = i32::from(u16::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]));
    let cn = players[nr].usnr;

    log::info!("plr_cmd_turn: cn={} turning to {},{}", cn, x, y);

    let ticker = globals.ticker;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].goto_y = 0;
    characters[cn].misc_action = core::constants::DR_TURN as u16;
    characters[cn].misc_target1 = x as u16;
    characters[cn].misc_target2 = y as u16;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle drop item command
///
/// Reads desired drop coordinates from the client and sets the character's
/// `misc_action` to `DR_DROP`, with target coordinates recorded in
/// `misc_target1/2`. Supports special behavior when in building mode.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index performing the drop
pub fn plr_cmd_drop(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let x = i32::from(u16::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]));
    let cn = players[nr].usnr;

    let ticker = globals.ticker;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].misc_action = core::constants::DR_DROP as u16;
    characters[cn].misc_target1 = x as u16;
    characters[cn].misc_target2 = y as u16;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle pickup item command
///
/// Reads coordinates of the item to pick up and schedules a `DR_PICKUP`
/// misc action on the character, which will be executed by the per-tick
/// processing. Building-mode special cases are respected.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the pickup
pub fn plr_cmd_pickup(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let x = i32::from(u16::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]));
    let cn = players[nr].usnr;

    let ticker = globals.ticker;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].misc_action = core::constants::DR_PICKUP as u16;
    characters[cn].misc_target1 = x as u16;
    characters[cn].misc_target2 = y as u16;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle attack command
///
/// Parses the requested target character id and sets the attack variables on
/// the character (`attack_cn`, clears `goto_x`, and resets misc actions)
/// to attempt an attack on subsequent ticks. Also logs the attempt and
/// remembers PvP context.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the attack
pub fn plr_cmd_attack(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let co = u32::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]);

    if co as usize >= core::constants::MAXCHARS {
        return;
    }

    let cn = players[nr].usnr;
    let ticker = globals.ticker;

    characters[cn].attack_cn = co as u16;
    characters[cn].goto_x = 0;
    characters[cn].misc_action = 0;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;

    if (co as usize) < characters.len() {
        log::info!(
            "Trying to attack {} ({})",
            characters[co as usize].get_name(),
            co
        );
    }

    remember_pvp(map, characters, globals, cn, co as usize);
}

/// Handle speed mode command
///
/// Sets the character's movement mode (client-side speed preference). Valid
/// modes are 0..2; after update the character record is refreshed to other
/// clients via `do_update_char`.
///
/// # Arguments
/// * `characters` - Character table.
/// * `players` - Network player slots.
/// * `nr` - Player slot index setting the mode
pub fn plr_cmd_mode(
    characters: &mut [core::types::Character],
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let mode = u16::from_le_bytes([players[nr].inbuf[1], players[nr].inbuf[2]]);

    if mode > 2 {
        log::error!("plr_cmd_mode: invalid mode {}", mode);
        return;
    }

    let cn = players[nr].usnr;

    characters[cn].mode = mode as u8;

    crate::state::stats::do_update_char(characters, cn);

    log::info!("Player {} set speed mode to {}", cn, mode);
}

/// Handle movement command
///
/// Accepts a coordinate target from the client and writes it into
/// `goto_x/goto_y` for the given character so the movement driver will try
/// to move the character towards that target in subsequent ticks.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index sending the movement target
pub fn plr_cmd_move(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let x = u16::from_le_bytes([players[nr].inbuf[1], players[nr].inbuf[2]]);
    let y = u16::from_le_bytes([players[nr].inbuf[3], players[nr].inbuf[4]]);
    let cn = players[nr].usnr;

    let ticker = globals.ticker;

    // Set to debug because otherwise this is incredibly noisy
    log::debug!(
        "plr_cmd_move: current_position = ({},{})",
        characters[cn].x,
        characters[cn].y,
    );
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = x;
    characters[cn].goto_y = y;
    characters[cn].misc_action = 0;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle reset command
///
/// Resets various action-related fields on the character (use/skill/attack/
/// goto/misc) and stamps the timestamp so that the character stops any
/// ongoing activity.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index requesting the reset
pub fn plr_cmd_reset(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let cn = players[nr].usnr;
    let ticker = globals.ticker;
    characters[cn].use_nr = 0;
    characters[cn].skill_nr = 0;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].goto_y = 0;
    characters[cn].misc_action = 0;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle skill use command
///
/// Parses the requested skill index and target character and schedules the
/// skill for execution by setting `skill_nr` and `skill_target1` on the
/// initiating character. Validates indices and existence of the skill.
///
/// # Arguments
/// * `characters` - Character table.
/// * `players` - Network player slots.
/// * `nr` - Player slot index invoking the skill
pub fn plr_cmd_skill(
    characters: &mut [core::types::Character],
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let (n, co, cn) = {
        let n = u32::from_le_bytes([
            players[nr].inbuf[1],
            players[nr].inbuf[2],
            players[nr].inbuf[3],
            players[nr].inbuf[4],
        ]) as usize;
        let co = u32::from_le_bytes([
            players[nr].inbuf[5],
            players[nr].inbuf[6],
            players[nr].inbuf[7],
            players[nr].inbuf[8],
        ]) as usize;
        (n, co, players[nr].usnr)
    };

    // sanity checks: skill index must be within available skill table
    if n >= core::types::Character::default().skill.len() {
        player_logging::log_event(
            cn,
            player_logging::PlayerLogCategory::Spell,
            player_logging::PlayerLogOutcome::Rejected,
            &format!("invalid_skill={n}"),
        );
        return;
    }
    if co >= core::constants::MAXCHARS {
        player_logging::log_event(
            cn,
            player_logging::PlayerLogCategory::Spell,
            player_logging::PlayerLogOutcome::Rejected,
            &format!("invalid_target={co}"),
        );
        return;
    }

    // ensure skill exists for this character
    let has_skill = characters[cn].skill[n][0] != 0;
    if !has_skill {
        player_logging::log_event(
            cn,
            player_logging::PlayerLogCategory::Spell,
            player_logging::PlayerLogOutcome::Rejected,
            &format!("skill_not_known={n} target={co}"),
        );
        return;
    }

    characters[cn].skill_nr = n as u16;
    characters[cn].skill_target1 = co as u16;
}

/// Handle inventory look command
///
/// Allows the player to inspect their inventory slot or (if building mode)
/// set up area-building operations by selecting a slot as the carried item.
/// Otherwise delegates to `do_look_item` for the item at the selected slot.
///
/// # Arguments
/// * `nr` - Player slot index issuing the command
pub fn plr_cmd_inv_look(gs: &mut GameState, nr: usize) {
    let n = u16::from_le_bytes([gs.players[nr].inbuf[1], gs.players[nr].inbuf[2]]) as usize;
    let cn = gs.players[nr].usnr;

    if n > 39 {
        return;
    }

    let in_idx = gs.characters[cn].item[n] as usize;
    if in_idx != 0 {
        gs.do_look_item(cn, in_idx);
    }
}

/// Handle use command
///
/// Reads coordinates from the client and schedules a `DR_USE` misc action
/// so that the item on the specified tile will be used by the character on
/// the next tick.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the use
pub fn plr_cmd_use(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    players: &[crate::server::ServerPlayer],
    nr: usize,
) {
    let x = i32::from(u16::from_le_bytes([
        players[nr].inbuf[1],
        players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        players[nr].inbuf[3],
        players[nr].inbuf[4],
    ]));
    let cn = players[nr].usnr;

    let ticker = globals.ticker;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].misc_action = core::constants::DR_USE as u16;
    characters[cn].misc_target1 = x as u16;
    characters[cn].misc_target2 = y as u16;
    characters[cn].cerrno = 0;
    characters[cn].data[12] = ticker;
}

/// Handle an auto-loot graves command.
///
/// Silently transfers every corpse item accepted by the player's uploaded
/// [`core::autoloot::AutolootConfig`] — and the corpse's gold when the `GOLD`
/// category is enabled — from the corpse whose tombstone is located at
/// `(x, y)`.
///
/// Performs the same ownership checks as [`use_bag`]: if the grave belongs to
/// another player who has not issued `#ALLOW`, the transfer is silently
/// rejected.  No shop panel is opened on the client side; the player sees
/// individual "You took a …" log lines for each transferred item.
///
/// # Arguments
///
/// * `gs` - Mutable reference to the full game state.
/// * `nr` - Player slot index issuing the command.
pub fn plr_cmd_autoloot(gs: &mut GameState, nr: usize) {
    let x = i32::from(u16::from_le_bytes([
        gs.players[nr].inbuf[1],
        gs.players[nr].inbuf[2],
    ]));
    let y = i32::from(u16::from_le_bytes([
        gs.players[nr].inbuf[3],
        gs.players[nr].inbuf[4],
    ]));
    let cn = gs.players[nr].usnr;

    // Bounds-check the incoming world coordinates.
    if x < 0 || y < 0 || x >= core::constants::SERVER_MAPX || y >= core::constants::SERVER_MAPY {
        return;
    }

    let m = y as usize * core::constants::SERVER_MAPX as usize + x as usize;

    // Verify there is a tombstone item on the tile.
    let item_idx = gs.map[m].it as usize;
    if item_idx == 0 {
        return;
    }
    if gs.items[item_idx].temp != core::constants::IT_TOMBSTONE as u16 {
        return;
    }

    // Verify the player is adjacent (Chebyshev distance ≤ 1).
    let cn_x = i32::from(gs.characters[cn].x);
    let cn_y = i32::from(gs.characters[cn].y);
    if (cn_x - x).abs() > 1 || (cn_y - y).abs() > 1 {
        return;
    }

    // Validate the corpse reference stored in the tombstone item.
    let co = gs.items[item_idx].data[0] as usize;
    if !core::types::Character::is_sane_character(co) {
        return;
    }

    // Ownership check (mirrors use_bag).
    let owner = gs.characters[co].data[core::constants::CHD_CORPSEOWNER] as usize;
    if owner != 0 && owner != cn {
        let may_attack = may_attack_msg(&gs.map, &gs.characters, &mut gs.outbox, cn, owner, false);
        let allowed_cn = gs.characters[owner].data[core::constants::CHD_ALLOW] as usize;
        if !may_attack && allowed_cn != cn {
            return;
        }
    }

    let config = gs.players[nr].autoloot;

    // --- Inventory slots 0..40 ---
    for slot in 0..40usize {
        let it = gs.characters[co].item[slot] as usize;
        if it == 0 {
            continue;
        }
        if config.wants_item(&gs.items[it]) {
            gs.do_shop_char(cn, co, slot as i32, 1);
        }
    }

    // --- Worn slots 0..20 (sent as nr 40..60 in do_shop_char) ---
    for slot in 0..20usize {
        let it = gs.characters[co].worn[slot] as usize;
        if it == 0 {
            continue;
        }
        if config.wants_item(&gs.items[it]) {
            gs.do_shop_char(cn, co, (40 + slot) as i32, 1);
        }
    }

    // --- Gold (slot 61) ---
    if config.wants_gold() && gs.characters[co].gold > 0 {
        gs.do_shop_char(cn, co, 61, 1);
    }
}

/// Handle an auto-loot configuration upload.
///
/// Decodes the [`core::autoloot::AutolootConfig`] payload and stores it on the
/// player's session so subsequent [`plr_cmd_autoloot`] requests honour it.
/// Malformed payloads are ignored and leave the previous config in place.
///
/// # Arguments
///
/// * `players` - Network player slots.
/// * `nr` - Player slot index issuing the command.
pub fn plr_cmd_autoloot_config(players: &mut [crate::server::ServerPlayer], nr: usize) {
    let Some(config) = core::autoloot::AutolootConfig::from_wire_bytes(&players[nr].inbuf[1..])
    else {
        return;
    };
    players[nr].autoloot = config;
}

/// Handle inventory manipulation command
///
/// Multi-purpose handler for inventory operations (placing/withdrawing
/// items and gold, swapping, selecting use slots, and viewing worn/inv
/// items). The `what` parameter selects the sub-action type while `n` and
/// `co` provide action-specific parameters.
///
/// # Arguments
/// * `nr` - Player slot index issuing the inventory command
pub fn plr_cmd_inv(gs: &mut GameState, nr: usize) {
    let what = u32::from_le_bytes([
        gs.players[nr].inbuf[1],
        gs.players[nr].inbuf[2],
        gs.players[nr].inbuf[3],
        gs.players[nr].inbuf[4],
    ]) as usize;
    let n = u32::from_le_bytes([
        gs.players[nr].inbuf[5],
        gs.players[nr].inbuf[6],
        gs.players[nr].inbuf[7],
        gs.players[nr].inbuf[8],
    ]) as usize;
    let mut co = u32::from_le_bytes([
        gs.players[nr].inbuf[9],
        gs.players[nr].inbuf[10],
        gs.players[nr].inbuf[11],
        gs.players[nr].inbuf[12],
    ]) as usize;
    let cn = gs.players[nr].usnr;
    let split_amount = co as u32;

    if !(1..core::constants::MAXCHARS).contains(&co) {
        co = 0;
    }

    // what == 0 : normal inventory
    if what == 0 {
        if n > 39 {
            return;
        }

        let stunned = gs.characters[cn].stunned > 0;
        if stunned {
            return;
        }

        // check for lag scroll template on the item
        let tmp = gs.characters[cn].item[n] as usize;
        let is_lag = if tmp != 0
            && tmp < gs.items.len()
            && gs.items[tmp].used == core::constants::USE_ACTIVE
        {
            gs.items[tmp].temp as usize == core::constants::IT_LAGSCROLL
        } else {
            false
        };
        if is_lag {
            return;
        }

        crate::state::stats::do_update_char(&mut gs.characters, cn);

        // Now handle citem/gold swap or placing citem into slot
        if (gs.characters[cn].citem & 0x80000000) != 0 {
            let tmpval = gs.characters[cn].citem & 0x7fffffff;
            if tmpval > 0 {
                gs.characters[cn].gold += tmpval as i32;
            }
            gs.characters[cn].citem = 0;
        } else if merge_item_stack(
            &mut gs.items,
            &gs.item_templates,
            gs.characters[cn].citem as usize,
            tmp,
            0,
        ) > 0
        {
            // Dropping a stack onto a matching one tops it up; leftovers stay on the cursor.
            let citem = gs.characters[cn].citem as usize;
            if gs.items[citem].used == core::constants::USE_EMPTY {
                gs.characters[cn].citem = 0;
            }
        } else {
            gs.characters[cn].item[n] = gs.characters[cn].citem;
            gs.characters[cn].citem = tmp as u32;
        }

        return;
    }

    // what == 1 : big inventory swap
    if what == 1 {
        let stunned = gs.characters[cn].stunned > 0;
        if stunned {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "You have been stunned. You cannot swap items.\n",
            );
            return;
        }
        let _ = do_swap_item(&mut gs.items, &mut gs.characters, &mut gs.outbox, cn, n);
        return;
    }

    // what == 2 : withdraw gold into cursor
    if what == 2 {
        let stunned = gs.characters[cn].stunned > 0;
        if stunned {
            return;
        }
        let citem = gs.characters[cn].citem;
        if citem != 0 {
            return;
        }
        if n as i32 > gs.characters[cn].gold {
            return;
        }
        if n == 0 {
            return;
        }
        gs.characters[cn].citem = 0x80000000 | (n as u32);
        gs.characters[cn].gold -= n as i32;
        crate::state::stats::do_update_char(&mut gs.characters, cn);
        return;
    }

    // what == 5 : use_nr = n (worn slots)
    if what == 5 {
        if n > 19 {
            return;
        }
        gs.characters[cn].use_nr = n as u16;
        gs.characters[cn].skill_target1 = co as u16;
        return;
    }

    // what == 6 : use_nr = n + 20 (inventory)
    if what == 6 {
        if n > 39 {
            return;
        }

        gs.characters[cn].use_nr = (n as u16) + 20;
        gs.characters[cn].skill_target1 = co as u16;
        return;
    }

    // what == 7 : look at worn item
    if what == 7 {
        if n > 19 {
            return;
        }

        let in_idx = gs.characters[cn].worn[n] as usize;
        if in_idx != 0 {
            gs.do_look_item(cn, in_idx);
        }
        return;
    }

    // what == 8 : look at inventory item
    if what == 8 {
        if n > 39 {
            return;
        }

        let in_idx = gs.characters[cn].item[n] as usize;
        if in_idx != 0 {
            gs.do_look_item(cn, in_idx);
        }
        return;
    }

    if what == core::constants::INV_DESTROY_CITEM as usize {
        do_trash_citem(&mut gs.items, &mut gs.characters, &mut gs.outbox, cn);
        return;
    }

    if what == core::constants::INV_SORT as usize {
        do_sort(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            cn,
            "",
        );
        return;
    }

    if what == core::constants::INV_SPLIT as usize {
        if n > 39 || gs.characters[cn].citem != 0 || gs.characters[cn].stunned > 0 {
            return;
        }
        let in_idx = gs.characters[cn].item[n] as usize;
        if !core::types::Item::is_sane_item(in_idx) {
            return;
        }
        let have = gs.items[in_idx].stack_count();
        if have < 2 {
            return;
        }
        if let Some(split) = split_item_stack(
            &mut gs.items,
            &mut gs.characters,
            in_idx,
            split_amount.clamp(1, have - 1),
        ) {
            gs.items[split].carried = cn as u16;
            gs.characters[cn].citem = split as u32;
            crate::state::stats::do_update_char(&mut gs.characters, cn);
        }
        return;
    }

    log::warn!("Unknown CMD-INV-what {}", what);
}

/// Handle exit command (F12)
///
/// Performs an immediate logout for the requesting player slot by
/// calling `plr_logout` with `LogoutReason::Exit`.
///
/// # Arguments
/// * `nr` - Player slot index pressing F12
pub fn plr_cmd_exit(gs: &mut GameState, nr: usize) {
    log::info!("Player {} pressed F12", nr);
    let cn = gs.players[nr].usnr;
    plr_logout(gs, cn, nr, LogoutReason::Exit);
}

/// Handle shop command
///
/// Handles buying/selling interactions with shops or depot operations when
/// the high bit of `co` is set (depot index). Delegates to `do_depot_char`
/// or `do_shop_char` to perform the actual shop/depot logic.
///
/// # Arguments
/// * `nr` - Player slot index issuing the shop command
pub fn plr_cmd_shop(gs: &mut GameState, nr: usize) {
    let co = u16::from_le_bytes([gs.players[nr].inbuf[1], gs.players[nr].inbuf[2]]) as usize;
    let n = i32::from(u16::from_le_bytes([
        gs.players[nr].inbuf[3],
        gs.players[nr].inbuf[4],
    ]));
    let cn = gs.players[nr].usnr;

    if (co & 0x8000) != 0 {
        let idx = co & 0x7fff;
        gs.do_depot_char(cn, idx, n);
    } else {
        gs.do_shop_char(cn, co, n, 0);
    }
}

/// Move a character by the given delta and reinsert them into the map.
///
/// # Arguments
/// * `gs` - Active game state used for movement bookkeeping.
/// * `cn` - Character index performing the move.
/// * `dx` - Horizontal movement delta.
/// * `dy` - Vertical movement delta.
fn plr_move_by(gs: &mut GameState, cn: usize, dx: i16, dy: i16) {
    // Anguish (Earth): while a debuff with SK_ANGUISH_EARTH temp is active
    // on this character, all directional movement is suppressed. The
    // character can still turn, attack, and cast.
    {
        let mut blocked = false;
        for n in 0..20 {
            let in_ = gs.characters[cn].spell[n] as usize;
            if in_ != 0 && gs.items[in_].temp == core::skills::SK_ANGUISH_EARTH as u16 {
                blocked = true;
                break;
            }
        }
        if blocked {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Your feet are anchored by the earth!\n",
            );
            gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            return;
        }
    }

    plr_map_remove(
        &mut gs.map,
        &mut gs.items,
        &mut gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );

    let ch = &mut gs.characters[cn];
    ch.frx = ch.x;
    ch.fry = ch.y;
    ch.x += dx;
    ch.y += dy;
    ch.tox = ch.x;
    ch.toy = ch.y;

    plr_map_set(gs, cn);
    gs.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;
}

/// Rotate a character and notify nearby clients about the change.
///
/// # Arguments
/// * `gs` - Active game state used for notification dispatch.
/// * `cn` - Character index rotating.
/// * `dir` - New facing direction.
fn plr_turn(gs: &mut GameState, cn: usize, dir: u8) {
    notify_character_tile(gs, cn);
    gs.characters[cn].dir = dir;
    gs.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;
}

/// Compute the map tile directly in front of the character.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character index performing the action.
/// * `action` - Action name used for logging invalid directions.
///
/// # Returns
/// * `Some((map_index, x, y))` if the facing direction is valid.
/// * `None` if the direction is invalid and `cerrno` was set.
fn plr_front_tile(
    characters: &mut [core::types::Character],
    cn: usize,
    action: &str,
) -> Option<(usize, i32, i32)> {
    let (mut x, mut y, dir) = (
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        characters[cn].dir,
    );

    match dir {
        core::constants::DX_UP => y -= 1,
        core::constants::DX_DOWN => y += 1,
        core::constants::DX_LEFT => x -= 1,
        core::constants::DX_RIGHT => x += 1,
        _ => {
            log::error!("{}: unknown dir {} for char {}", action, dir, cn);
            characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            return None;
        }
    }

    let m = (x as usize) + (y as usize) * core::constants::SERVER_MAPX as usize;
    Some((m, x, y))
}

/// Compute the adjacent cardinal tile in front of the character, with bounds checks.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character index performing the action.
///
/// # Returns
/// * `Some((map_index, x, y))` when the facing tile is on the map.
/// * `None` if the facing direction is diagonal or would leave the map.
fn plr_cardinal_front_tile(
    characters: &[core::types::Character],
    cn: usize,
) -> Option<(usize, i16, i16)> {
    let ch = characters[cn];

    match ch.dir {
        core::constants::DX_UP if ch.y > 0 => {
            let y = ch.y - 1;
            let m = (ch.x as usize) + (y as usize) * core::constants::SERVER_MAPX as usize;
            Some((m, ch.x, y))
        }
        core::constants::DX_DOWN if ch.y < (core::constants::SERVER_MAPY as i16 - 1) => {
            let y = ch.y + 1;
            let m = (ch.x as usize) + (y as usize) * core::constants::SERVER_MAPX as usize;
            Some((m, ch.x, y))
        }
        core::constants::DX_LEFT if ch.x > 0 => {
            let x = ch.x - 1;
            let m = (x as usize) + (ch.y as usize) * core::constants::SERVER_MAPX as usize;
            Some((m, x, ch.y))
        }
        core::constants::DX_RIGHT if ch.x < (core::constants::SERVER_MAPX as i16 - 1) => {
            let x = ch.x + 1;
            let m = (x as usize) + (ch.y as usize) * core::constants::SERVER_MAPX as usize;
            Some((m, x, ch.y))
        }
        _ => None,
    }
}

/// Port of `plr_move_up` from `svr_act.cpp`
///
/// Performs a move action upwards for the given character. This removes the
/// character from its current tile, updates the previous position (frx,fry),
/// adjusts the y coordinate and target coordinates, then re-inserts the
/// character into the map via `plr_map_set` and marks the action as
/// successful.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_up(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, 0, -1);
}

/// Port of `plr_move_down` from `svr_act.cpp`
///
/// Performs a move action downwards for the given character and updates
/// internal position state similar to `plr_move_up`.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_down(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, 0, 1);
}

/// Port of `plr_move_left` from `svr_act.cpp`
///
/// Performs a move action left for the given character and updates
/// position and map state as in other move helpers.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_left(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, -1, 0);
}

/// Port of `plr_move_right` from `svr_act.cpp`
///
/// Performs a move action right for the given character and updates
/// position and map state as in other move helpers.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_right(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, 1, 0);
}

/// Port of `plr_move_leftup` from `svr_act.cpp`
///
/// Performs a diagonal up-left move for the character and updates map state.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_leftup(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, -1, -1);
}

/// Port of `plr_move_leftdown` from `svr_act.cpp`
///
/// Performs a diagonal down-left move for the character and updates map state.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_leftdown(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, -1, 1);
}

/// Port of `plr_move_rightup` from `svr_act.cpp`
///
/// Performs a diagonal up-right move for the character and updates map state.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_rightup(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, 1, -1);
}

/// Port of `plr_move_rightdown` from `svr_act.cpp`
///
/// Performs a diagonal down-right move for the character and updates map state.
///
/// # Arguments
/// * `cn` - Character index performing the move
pub fn plr_move_rightdown(gs: &mut GameState, cn: usize) {
    plr_move_by(gs, cn, 1, 1);
}

/// Port of `plr_turn_up` from `svr_act.cpp`
///
/// Sets the character's facing direction to up and notifies nearby
/// observers about the change via area notification.
///
/// # Arguments
/// * `cn` - Character index rotating to face up
pub fn plr_turn_up(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_UP);
}

/// Port of `plr_turn_leftup` from `svr_act.cpp`
///
/// Sets the character's facing direction to left-up and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face left-up
pub fn plr_turn_leftup(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_LEFTUP);
}

/// Port of `plr_turn_leftdown` from `svr_act.cpp`
///
/// Sets the character's facing direction to left-down and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face left-down
pub fn plr_turn_leftdown(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_LEFTDOWN);
}

/// Port of `plr_turn_down` from `svr_act.cpp`
///
/// Sets the character's facing direction to down and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face down
pub fn plr_turn_down(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_DOWN);
}

/// Port of `plr_turn_rightdown` from `svr_act.cpp`
///
/// Sets the character's facing direction to right-down and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face right-down
pub fn plr_turn_rightdown(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_RIGHTDOWN);
}

/// Port of `plr_turn_rightup` from `svr_act.cpp`
///
/// Sets the character's facing direction to right-up and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face right-up
pub fn plr_turn_rightup(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_RIGHTUP);
}

/// Port of `plr_turn_left` from `svr_act.cpp`
///
/// Sets the character's facing direction to left and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face left
pub fn plr_turn_left(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_LEFT);
}

/// Port of `plr_turn_right` from `svr_act.cpp`
///
/// Sets the character's facing direction to right and notifies nearby
/// observers about the change.
///
/// # Arguments
/// * `cn` - Character index rotating to face right
pub fn plr_turn_right(gs: &mut GameState, cn: usize) {
    plr_turn(gs, cn, core::constants::DX_RIGHT);
}

/// Port of `plr_attack` from `svr_act.cpp`
///
/// Attempts to attack the tile directly in front of the character (based on
/// facing direction). If a valid target character `co` is present and matches
/// the currently set `attack_cn`, the server triggers `do_attack` to perform
/// combat logic. If the target moved away, a message is sent to the attacker.
///
/// # Arguments
/// * `cn` - Attacking character index
/// * `is_surround` - Surround flag passed to `do_attack` (0 or 1)
pub fn plr_attack(gs: &mut GameState, cn: usize, is_surround: bool) {
    notify_character_tile(gs, cn);

    let Some((m, x, y)) = plr_front_tile(&mut gs.characters, cn, "plr_attack") else {
        return;
    };

    let mut co = gs.map[m].ch as usize;

    if co == 0 {
        co = gs.map[m].to_ch as usize;
    }

    if co == 0 {
        let attack_cn = gs.characters[cn].attack_cn as usize;
        if attack_cn > 0
            && gs.characters[attack_cn].frx == x as i16
            && gs.characters[attack_cn].fry == y as i16
        {
            co = attack_cn;
        }
    }

    if co == 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            "Your target moved away!\n",
        );
        return;
    }

    let attack_cn = gs.characters[cn].attack_cn as usize;

    if attack_cn == co {
        gs.do_attack(cn, co, is_surround);
    }
}

/// Port of `plr_give` from `svr_act.cpp`
///
/// Attempts to give the currently carried item to the character in the tile
/// in front of the actor. If the target moved away or the direction is
/// invalid, an error is set; otherwise `do_give` is invoked to handle transfer
/// rules and client updates.
///
/// # Arguments
/// * `cn` - Giver character index
pub fn plr_give(gs: &mut GameState, cn: usize) {
    notify_character_tile(gs, cn);

    let Some((m, _, _)) = plr_front_tile(&mut gs.characters, cn, "plr_give") else {
        return;
    };

    let mut co = gs.map[m].ch as usize;

    if co == 0 {
        co = gs.map[m].to_ch as usize;
    }

    if co == 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            "Your target moved away!\n",
        );
        return;
    }

    gs.do_give(cn, co);
}

/// Emit a simple social action log for the acting character and nearby area.
///
/// # Arguments
/// * `gs` - Active game state used for notifications and logs.
/// * `cn` - Character index performing the action.
/// * `self_text` - Message shown to the acting character.
/// * `area_text` - Message template shown to nearby players.
/// * `log_verb` - Verb used for server logging.
fn plr_social_action(
    gs: &mut GameState,
    cn: usize,
    self_text: &str,
    area_text: &str,
    log_verb: &str,
) {
    let ch = gs.characters[cn];
    let reference = ch.get_reference();
    let area_message = area_text.replace("{}", reference);
    notify_character_tile(gs, cn);
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        core::types::FontColor::Red,
        self_text,
    );
    do_area_log(
        &gs.map,
        &gs.characters,
        &mut gs.outbox,
        cn,
        0,
        i32::from(ch.x),
        i32::from(ch.y),
        core::types::FontColor::Blue,
        &area_message,
    );

    log::info!("Character {} {}", cn, log_verb);

    gs.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;
}

/// Port of `plr_pickup` from `svr_act.cpp`
///
/// Handles picking up an item from the adjacent tile in the character's
/// facing direction. This checks for available slots, money vs items,
/// step-action items blocking pickup, and updates character inventory,
/// money, and lighting appropriately.
///
/// # Arguments
/// * `cn` - Character index attempting to pick up an item
pub fn plr_pickup(gs: &mut GameState, cn: usize) {
    notify_character_tile(gs, cn);

    let has_citem = gs.characters[cn].citem != 0;

    if has_citem {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    let ch = gs.characters[cn];
    let (m, x, y) = match ch.dir {
        core::constants::DX_UP if ch.y > 0 => {
            let m = (ch.x as usize) + ((ch.y - 1) as usize) * core::constants::SERVER_MAPX as usize;
            (Some(m), ch.x, ch.y - 1)
        }
        core::constants::DX_DOWN if ch.y < (core::constants::SERVER_MAPY as i16 - 1) => {
            let m = (ch.x as usize) + ((ch.y + 1) as usize) * core::constants::SERVER_MAPX as usize;
            (Some(m), ch.x, ch.y + 1)
        }
        core::constants::DX_LEFT if ch.x > 0 => {
            let m = ((ch.x - 1) as usize) + (ch.y as usize) * core::constants::SERVER_MAPX as usize;
            (Some(m), ch.x - 1, ch.y)
        }
        core::constants::DX_RIGHT if ch.x < (core::constants::SERVER_MAPX as i16 - 1) => {
            let m = ((ch.x + 1) as usize) + (ch.y as usize) * core::constants::SERVER_MAPX as usize;
            (Some(m), ch.x + 1, ch.y)
        }
        _ => (None, 0, 0),
    };

    let Some(m) = m else {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    };

    let in_id = gs.map[m].it;

    if in_id == 0 {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    let can_take =
        (gs.items[in_id as usize].flags & core::constants::ItemFlags::IF_TAKE.bits()) != 0;

    if !can_take {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    gs.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;

    crate::state::stats::do_update_char(&mut gs.characters, cn);

    // Check if it's money
    let is_money =
        (gs.items[in_id as usize].flags & core::constants::ItemFlags::IF_MONEY.bits()) != 0;

    if is_money {
        let value = gs.items[in_id as usize].value;

        gs.characters[cn].gold += value as i32;

        let message = format!("You got {}G {}S\n", value / 100, value % 100);
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            &message,
        );

        log::info!("Character {} took {}G {}S", cn, value / 100, value % 100);

        gs.map[m].it = 0;

        let active = gs.items[in_id as usize].active;
        let light_active = gs.items[in_id as usize].light[1];
        let light_inactive = gs.items[in_id as usize].light[0];

        gs.items[in_id as usize].used = core::constants::USE_EMPTY;
        gs.items[in_id as usize].x = 0;
        gs.items[in_id as usize].y = 0;

        if active != 0 && light_active != 0 {
            do_add_light(
                &mut gs.map,
                &gs.items,
                &gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                i32::from(x),
                i32::from(y),
                -i32::from(light_active),
            );
        } else if light_inactive != 0 {
            do_add_light(
                &mut gs.map,
                &gs.items,
                &gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                i32::from(x),
                i32::from(y),
                -i32::from(light_inactive),
            );
        }

        return;
    }

    // Non-money item
    gs.map[m].it = 0;

    let is_player = (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0;

    if is_player {
        let mut slot_found = None;
        for n in 0..40 {
            if gs.characters[cn].item[n] == 0 {
                gs.characters[cn].item[n] = in_id;
                slot_found = Some(n);
                break;
            }
        }

        if slot_found.is_none() {
            gs.characters[cn].citem = in_id;
        }

        let item_name = gs.items[in_id as usize].get_name().to_owned();

        log::info!("Character {} took {}", cn, item_name);
    } else {
        gs.characters[cn].citem = in_id;
    }

    let active = gs.items[in_id as usize].active;
    let light_active = gs.items[in_id as usize].light[1];
    let light_inactive = gs.items[in_id as usize].light[0];

    gs.items[in_id as usize].x = 0;
    gs.items[in_id as usize].y = 0;
    gs.items[in_id as usize].carried = cn as u16;

    if active != 0 && light_active != 0 {
        do_add_light(
            &mut gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
            -i32::from(light_active),
        );
    } else if light_inactive != 0 {
        do_add_light(
            &mut gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
            -i32::from(light_inactive),
        );
    }
}

/// Port of `plr_bow` from `svr_act.cpp`
///
/// Handles a social "bow" action: notifies nearby players with an area
/// notification and logs a message for the actor and area. Sets the
/// command result status to success.
///
/// # Arguments
/// * `cn` - Character index performing the bow
pub fn plr_bow(gs: &mut GameState, cn: usize) {
    plr_social_action(gs, cn, "You bow deeply.\n", "{} bows deeply.\n", "bows");
}

/// Port of `plr_wave` from `svr_act.cpp`
///
/// Handles a social "wave" action: notifies nearby players with an area
/// notification and logs a message for the actor and area. Sets the
/// command result status to success.
///
/// # Arguments
/// * `cn` - Character index performing the wave
pub fn plr_wave(gs: &mut GameState, cn: usize) {
    plr_social_action(
        gs,
        cn,
        "You wave happily.\n",
        "{} waves happily.\n",
        "waves",
    );
}

/// Port of `plr_use` from `svr_act.cpp`
///
/// Attempts to use an item placed on the adjacent tile in front of the
/// actor. Validates usage flags and, when implemented, would call the
/// `use_driver` to perform item-specific logic. Currently it validates
/// and logs debug information.
///
/// # Arguments
/// * `cn` - Character index using the item
pub fn plr_use(gs: &mut GameState, cn: usize) {
    notify_character_tile(gs, cn);

    let Some((m, _, _)) = plr_cardinal_front_tile(&gs.characters, cn) else {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    };

    let in_id = gs.map[m].it;

    if in_id == 0 {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    let flags = gs.items[in_id as usize].flags;
    let can_use = (flags & core::constants::ItemFlags::IF_USE.bits()) != 0
        || (flags & core::constants::ItemFlags::IF_USESPECIAL.bits()) != 0;

    if !can_use {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    driver::use_driver(gs, cn, in_id as usize, false);
}

/// Port of `plr_skill` from `svr_act.cpp`
///
/// Triggers the skill driver for the character using the current
/// `skill_target2` value. Also sends an area notify for the action.
///
/// # Arguments
/// * `cn` - Character index using the skill
pub fn plr_skill(gs: &mut GameState, cn: usize) {
    notify_character_tile(gs, cn);

    let skill_target = gs.characters[cn].skill_target2;

    driver::skill_driver(gs, cn, i32::from(skill_target));
}

/// Port of `plr_drop` from `svr_act.cpp`
///
/// Drops the currently carried item (cursor/item in hand) onto the tile in
/// front of the character. Handles special cases for money (creates a
/// money-item template), building-mode drop semantics, step-action
/// blockages, and updates lighting and map item references accordingly.
///
/// # Arguments
/// * `cn` - Character index performing the drop
pub fn plr_drop(gs: &mut GameState, cn: usize) {
    notify_character_tile(gs, cn);

    let in_id = gs.characters[cn].citem;

    if in_id == 0 {
        return;
    }

    let Some((m, x, y)) = plr_cardinal_front_tile(&gs.characters, cn) else {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    };

    // Check for step action items
    let in2 = gs.map[m].it;
    if in2 != 0 {
        let has_step_action =
            (gs.items[in2 as usize].flags & core::constants::ItemFlags::IF_STEPACTION.bits()) != 0;

        if has_step_action {
            driver::step_driver(gs, cn, in2 as usize);
            gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            return;
        }
    }

    // Check if tile is blocked
    let is_blocked = gs.map[m].ch != 0
        || gs.map[m].to_ch != 0
        || gs.map[m].it != 0
        || (gs.map[m].flags & u64::from(core::constants::MF_MOVEBLOCK)) != 0;

    if is_blocked {
        gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        return;
    }

    gs.characters[cn].citem = 0;
    gs.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;

    crate::state::stats::do_update_char(&mut gs.characters, cn);

    // Handle money
    let final_in_id = if in_id & 0x80000000 != 0 {
        let tmp = in_id & 0x7FFFFFFF;
        let new_in = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1); // blank template

        if new_in.is_none() {
            gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            return;
        }

        let new_in = new_in.expect("checked for item creation failure above");

        gs.items[new_in].flags |= core::constants::ItemFlags::IF_TAKE.bits()
            | core::constants::ItemFlags::IF_LOOK.bits()
            | core::constants::ItemFlags::IF_MONEY.bits();
        gs.items[new_in].value = tmp;
        let mut reference = [0u8; 40];
        let bytes = "some money".as_bytes();
        let len = bytes.len().min(40);
        reference[..len].copy_from_slice(&bytes[..len]);
        gs.items[new_in].reference = reference;

        let (description, sprite) = if tmp > 999999 {
            ("A huge pile of gold coins", 121)
        } else if tmp > 99999 {
            ("A very large pile of gold coins", 120)
        } else if tmp > 9999 {
            ("A large pile of gold coins", 41)
        } else if tmp > 999 {
            ("A small pile of gold coins", 40)
        } else if tmp > 99 {
            ("Some gold coins", 39)
        } else if tmp > 9 {
            ("A pile of silver coins", 38)
        } else if tmp > 2 {
            ("A few silver coins", 37)
        } else if tmp == 2 {
            ("A couple of silver coins", 37)
        } else {
            ("A lonely silver coin", 37)
        };

        let mut description_bytes = [0u8; 200];
        let bytes = description.as_bytes();
        let len = bytes.len().min(200);
        description_bytes[..len].copy_from_slice(&bytes[..len]);
        gs.items[new_in].description = description_bytes;
        gs.items[new_in].sprite[0] = sprite;

        log::info!("Character {} dropped {}G {}S", cn, tmp / 100, tmp % 100);

        new_in as u32
    } else {
        // Check whether the item is allowed to be given/dropped
        let may_drop = do_maygive(&gs.items, cn, 0, in_id as usize);
        if !may_drop {
            // Restore cursor item and indicate failure
            gs.characters[cn].citem = in_id;
            gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "You are not allowed to do that!\n",
            );
            return;
        }

        let item_name = gs.items[in_id as usize].get_name().to_owned();
        log::info!("Character {} dropped {}", cn, item_name);
        in_id
    };

    gs.map[m].it = final_in_id;

    let active = gs.items[final_in_id as usize].active;
    let light_active = gs.items[final_in_id as usize].light[1];
    let light_inactive = gs.items[final_in_id as usize].light[0];

    gs.items[final_in_id as usize].x = x as u16;
    gs.items[final_in_id as usize].y = y as u16;
    gs.items[final_in_id as usize].carried = 0;

    if active != 0 && light_active != 0 {
        do_add_light(
            &mut gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
            i32::from(light_active),
        );
    } else if light_inactive != 0 {
        do_add_light(
            &mut gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
            i32::from(light_inactive),
        );
    }
}

/// Port of `plr_misc` from `svr_act.cpp`
///
/// Dispatches the character's misc action (`status2`) to the appropriate
/// action handler (attack, pickup, drop, give, use, bow, wave, skill, ...).
/// Sets character errno on unknown actions.
///
/// # Arguments
/// * `cn` - Character index whose misc action to process
pub fn plr_misc(gs: &mut GameState, cn: usize) {
    let status2 = gs.characters[cn].status2;
    let is_player = gs.characters[cn].is_player();

    match status2 {
        0 => {
            if is_player {
                log::debug!(
                    "plr_misc: attack action (is_surround=false), status2=0 for char {}",
                    cn
                );
            }
            plr_attack(gs, cn, false);
        }
        1 => {
            if is_player {
                log::debug!("plr_misc: pickup action for char {}", cn);
            }
            plr_pickup(gs, cn);
        }
        2 => {
            if is_player {
                log::debug!("plr_misc: drop action for char {}", cn);
            }
            plr_drop(gs, cn);
        }
        3 => {
            if is_player {
                log::debug!("plr_misc: give action for char {}", cn);
            }
            plr_give(gs, cn);
        }
        4 => {
            if is_player {
                log::debug!("plr_misc: use action for char {}", cn);
            }
            plr_use(gs, cn);
        }
        5 => {
            if is_player {
                log::debug!("plr_misc: attack action (is_surround=true) for char {}", cn);
            }
            plr_attack(gs, cn, true);
        }
        6 => {
            if is_player {
                log::debug!(
                    "plr_misc: attack action (is_surround=false) for char {}",
                    cn
                );
            }
            plr_attack(gs, cn, false);
        }
        7 => {
            if is_player {
                log::debug!("plr_misc: bow action for char {}", cn);
            }
            plr_bow(gs, cn);
        }
        8 => {
            if is_player {
                log::debug!("plr_misc: wave action for char {}", cn);
            }
            plr_wave(gs, cn);
        }
        9 => {
            if is_player {
                log::debug!("plr_misc: skill action for char {}", cn);
            }
            plr_skill(gs, cn);
        }
        _ => {
            log::error!("plr_misc: unknown status2 {} for char {}", status2, cn);
            gs.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
        }
    }
}

/// Reset a character's animation status using an explicit game state.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character index whose status should be reset.
pub fn plr_reset_status(characters: &mut [core::types::Character], cn: usize) {
    characters[cn].status = match characters[cn].dir {
        core::constants::DX_UP => 0,
        core::constants::DX_DOWN => 1,
        core::constants::DX_LEFT => 2,
        core::constants::DX_RIGHT => 3,
        core::constants::DX_LEFTUP => 4,
        core::constants::DX_LEFTDOWN => 5,
        core::constants::DX_RIGHTUP => 6,
        core::constants::DX_RIGHTDOWN => 7,
        _ => {
            log::error!(
                "plr_reset_status: illegal value for dir: {} for char {}",
                characters[cn].dir,
                cn
            );
            characters[cn].dir = core::constants::DX_UP;
            0
        }
    };
}

/// Port of `plr_check_target` from `svr_act.cpp`
///
/// Checks whether a map tile is a valid target for placing a character or
/// item: it must not contain characters, and it must not be flagged as
/// movement-blocked; items on the tile are allowed only when they aren't
/// movement-blocking either.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `m` - Map index to inspect
///
/// # Returns
/// `true` if tile is a valid empty target, `false` otherwise
pub fn plr_check_target(map: &[core::types::Map], items: &[core::types::Item], m: usize) -> bool {
    if map[m].ch != 0 || map[m].to_ch != 0 {
        return false;
    }

    if (map[m].flags & u64::from(core::constants::MF_MOVEBLOCK)) != 0 {
        return false;
    }

    let it_id = map[m].it;
    if it_id != 0 {
        (items[it_id as usize].flags & core::constants::ItemFlags::IF_MOVEBLOCK.bits()) == 0
    } else {
        true
    }
}

/// Port of `plr_set_target` from `svr_act.cpp`
///
/// Marks the provided map tile as targeted by character `cn` by setting
/// `to_ch`. Uses `plr_check_target` to validate the tile first.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `m` - Map index to set as target
/// * `cn` - Character index that will be the target occupant
///
/// # Returns
/// `true` on success, `false` if tile is not a valid target
pub fn plr_set_target(
    map: &mut [core::types::Map],
    items: &[core::types::Item],
    m: usize,
    cn: usize,
) -> bool {
    if !plr_check_target(map, items, m) {
        return false;
    }

    map[m].to_ch = cn as u32;

    true
}

/// Perform the character's current driving action.
///
/// Resets status bits and calls the driver for the character if their
/// action group is active. This is the main per-tick driver entry for
/// active characters.
///
/// # Arguments
/// * `cn` - Character index to perform driver actions for
pub fn plr_doact(gs: &mut GameState, cn: usize) {
    plr_reset_status(&mut gs.characters, cn);
    // The action that just finished may have killed the character (trap,
    // deathtrap); a corpse must not get a driver tick.
    if gs.characters[cn].group_active()
        && gs.characters[cn].flags & core::constants::CharacterFlags::Body.bits() == 0
    {
        driver::driver(gs, cn);
    }
}

/// Send the full 25-byte talent snapshot for `nr`'s character.
///
/// Wire format: 1-byte opcode (`SetCharTalents = 75`) followed by the
/// raw packed talent bytes from `future1`.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `nr` - Player slot index.
pub fn send_set_char_talents(gs: &mut GameState, nr: usize) {
    let cn = gs.players[nr].usnr;
    let mut buf: [u8; 26] = [0; 26];
    buf[0] = ServerCommandType::SetCharTalents as u8;
    buf[1..26].copy_from_slice(&gs.characters[cn].future1);
    network_manager::xsend(gs, nr, &buf, 26);
}

/// Send the active Seyan'Du rune and remaining swap cooldown for `nr`'s character.
///
/// Wire format: 1-byte opcode (`SetCharRuneState = 78`) + active rune index
/// (1 byte) + cooldown remaining in ticks (u16 LE) -- 4 bytes total.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `nr` - Player slot index.
pub fn send_set_char_rune_state(gs: &mut GameState, nr: usize) {
    let cn = gs.players[nr].usnr;
    let (active_rune, cooldown_remaining_ticks) =
        crate::player::seyan_runes::rune_state(&gs.characters, &gs.globals, cn);
    let mut buf: [u8; 4] = [0; 4];
    buf[0] = ServerCommandType::SetCharRuneState as u8;
    buf[1] = active_rune;
    buf[2..4].copy_from_slice(&cooldown_remaining_ticks.to_le_bytes());
    network_manager::xsend(gs, nr, &buf, 4);
}

/// Send the full Journal completion-data snapshot for `nr`'s character.
///
/// Wire format: 1-byte opcode (`SetCompletionData = 77`) followed by
/// `labyrinth_progress` (1 byte), `pentagram_solves` (u32 LE), 4x
/// `first_kill_bits` (u32 LE each), 4x `explorer_point_bits` (u32 LE each),
/// `quest_completion_bits`, `quest_started_bits` and
/// `quest_item_obtained_bits` (u32 LE each), `tutorial_step` (1 byte) and
/// `quest_subitem_bits` (u32 LE) -- 55 bytes total. Always sent as a full snapshot (no delta mode); see
/// `core::server_commands::ServerCommandType::SetCompletionData`.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `nr` - Player slot index.
pub fn send_set_completion_data(gs: &mut GameState, nr: usize) {
    let cn = gs.players[nr].usnr;
    let ch = &gs.characters[cn];

    let labyrinth_progress = ch.data[20].clamp(0, i32::from(u8::MAX)) as u8;
    let pentagram_solves = ch.future3[0].max(0) as u32;
    let first_kill_bits = [
        ch.data[60] as u32,
        ch.data[61] as u32,
        ch.data[62] as u32,
        ch.data[63] as u32,
    ];
    let explorer_point_bits = [
        ch.data[46] as u32,
        ch.data[47] as u32,
        ch.data[48] as u32,
        ch.data[49] as u32,
    ];
    let quest_completion_bits = ch.future3[1] as u32;
    let quest_started_bits = ch.future3[crate::quest_completion::QUEST_STARTED_IDX] as u32;
    let quest_item_obtained_bits =
        ch.future3[crate::quest_completion::QUEST_ITEM_OBTAINED_IDX] as u32;
    let tutorial_step = crate::driver::special::zoetje_tutorial_step_for_client(ch);
    let quest_subitem_bits = ch.future3[crate::quest_completion::QUEST_SUBITEM_OBTAINED_IDX] as u32;

    let mut buf: [u8; 55] = [0; 55];
    buf[0] = ServerCommandType::SetCompletionData as u8;
    buf[1] = labyrinth_progress;
    buf[2..6].copy_from_slice(&pentagram_solves.to_le_bytes());
    buf[6..10].copy_from_slice(&first_kill_bits[0].to_le_bytes());
    buf[10..14].copy_from_slice(&first_kill_bits[1].to_le_bytes());
    buf[14..18].copy_from_slice(&first_kill_bits[2].to_le_bytes());
    buf[18..22].copy_from_slice(&first_kill_bits[3].to_le_bytes());
    buf[22..26].copy_from_slice(&explorer_point_bits[0].to_le_bytes());
    buf[26..30].copy_from_slice(&explorer_point_bits[1].to_le_bytes());
    buf[30..34].copy_from_slice(&explorer_point_bits[2].to_le_bytes());
    buf[34..38].copy_from_slice(&explorer_point_bits[3].to_le_bytes());
    buf[38..42].copy_from_slice(&quest_completion_bits.to_le_bytes());
    buf[42..46].copy_from_slice(&quest_started_bits.to_le_bytes());
    buf[46..50].copy_from_slice(&quest_item_obtained_bits.to_le_bytes());
    buf[50] = tutorial_step;
    buf[51..55].copy_from_slice(&quest_subitem_bits.to_le_bytes());
    network_manager::xsend(gs, nr, &buf, 55);
}

/// Resends the Journal completion-data snapshot for character `cn`, if `cn`
/// is a currently-connected player. No-op for NPCs or disconnected
/// characters.
///
/// Call this after any change to the completion-tracked state: labyrinth
/// progress (`data[20]`), pentagram solve count (`future3[0]`), first-kill
/// bits (`data[60..=63]`), explorer-point bits (`data[46..=49]`), or quest
/// completion/started/item-obtained/sub-item bits (`future3[1]`, `[7]`, `[8]`,
/// `[9]`), or the
/// Zoetje tutorial step / starting-area home (`future3[5]`, temple coords).
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `cn` - Character index whose completion state just changed.
pub fn resend_completion_data_for_character(gs: &mut GameState, cn: usize) {
    let player_id = gs.characters[cn].player as usize;
    if player_id > 0 && player_id < gs.players.len() && gs.players[player_id].usnr == cn {
        send_set_completion_data(gs, player_id);
    }
}

/// Handle the `CmdLearnTalent` packet.
///
/// Parses the packed talent slot from `inbuf[1..3]`, calls
/// [`crate::player::talent_trees::learn_talent`], and broadcasts a
/// fresh snapshot.  All validation errors (missing prereq, no points,
/// already learned, unknown id, no class) are logged but not surfaced
/// to the client; the snapshot tells the client the authoritative
/// state.
///
/// # Arguments
///
/// * `nr` - Player slot index issuing the command.
pub fn plr_cmd_learn_talent(gs: &mut GameState, nr: usize) {
    let slot = match core::talent_trees::TalentRef::from_wire(
        gs.players[nr].inbuf[1],
        gs.players[nr].inbuf[2],
    ) {
        Ok(slot) => slot,
        Err(reason) => {
            let cn = gs.players[nr].usnr;
            log::warn!(
                "Player {} (cn={}) sent invalid talent slot layer={} mask=0x{:02x}: {}",
                c_string_to_str(&gs.characters[cn].name),
                cn,
                gs.players[nr].inbuf[1],
                gs.players[nr].inbuf[2],
                reason
            );
            send_set_char_talents(gs, nr);
            return;
        }
    };
    let cn = gs.players[nr].usnr;
    match crate::player::talent_trees::learn_talent(&mut gs.characters, cn, slot) {
        Ok(()) => {
            log::info!(
                "Player {} (cn={}) learned talent slot {:?}",
                c_string_to_str(&gs.characters[cn].name),
                cn,
                slot
            );
        }
        Err(reason) => {
            log::warn!(
                "Player {} (cn={}) failed to learn talent slot {:?}: {}",
                c_string_to_str(&gs.characters[cn].name),
                cn,
                slot,
                reason
            );
        }
    }
    send_set_char_talents(gs, nr);
}

/// Handle the `CmdResetTalents` packet.
///
/// Fully reverses every learned talent: talent-granted skills are removed and
/// the experience spent raising them is refunded, recomputed stat bonuses drop
/// off via `really_update_char`, spent talent points are returned to the
/// unspent pool, all active spells are stripped, and a fresh snapshot is
/// broadcast (see
/// [`crate::player::talent_trees::reset_talents`]).
///
/// # Arguments
///
/// * `nr` - Player slot index issuing the command.
pub fn plr_cmd_reset_talents(gs: &mut GameState, nr: usize) {
    let cn = gs.players[nr].usnr;
    crate::player::talent_trees::reset_talents(
        &mut gs.items,
        &mut gs.characters,
        &gs.character_templates,
        &mut gs.outbox,
        &mut gs.talent_primary_hit_counts,
        cn,
    );
    log::info!(
        "Player {} (cn={}) reset all talent points",
        c_string_to_str(&gs.characters[cn].name),
        cn
    );
    send_set_char_talents(gs, nr);
}

/// Handle the `CmdSetActiveRune` packet.
///
/// Parses the requested rune slot from `inbuf[1]`, calls
/// [`crate::player::seyan_runes::set_active_rune`], and resyncs the
/// authoritative rune state to the client either way.
///
/// # Arguments
///
/// * `nr` - Player slot index issuing the command.
pub fn plr_cmd_set_active_rune(gs: &mut GameState, nr: usize) {
    let rune_idx = gs.players[nr].inbuf[1];
    let cn = gs.players[nr].usnr;
    match crate::player::seyan_runes::set_active_rune(&mut gs.characters, &gs.globals, cn, rune_idx)
    {
        Ok(()) => {
            log::info!(
                "Player {} (cn={}) activated rune {}",
                c_string_to_str(&gs.characters[cn].name),
                cn,
                rune_idx
            );
        }
        Err(reason) => {
            log::warn!(
                "Player {} (cn={}) failed to activate rune {}: {}",
                c_string_to_str(&gs.characters[cn].name),
                cn,
                rune_idx,
                reason
            );
        }
    }
    send_set_char_rune_state(gs, nr);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::{
        constants::{
            CharacterFlags, ItemFlags, MF_BANK, MF_MOVEBLOCK, MF_SIGHTBLOCK, PL_SHIELD, PL_TWOHAND,
            PL_WEAPON, ST_EXIT, USE_ACTIVE, USE_EMPTY, USE_NONACTIVE, WN_LHAND, WN_RHAND,
        },
        server_commands::ServerCommandType,
        skills,
        string_operations::write_ascii_into_fixed,
        traits,
    };
    use std::net::{TcpListener, TcpStream};

    use crate::{
        test_helpers::{add_test_player, logged_text, with_test_gs, write_inbuf},
        tls::GameStream,
    };

    fn map_index(x: i16, y: i16) -> usize {
        x as usize + y as usize * core::constants::SERVER_MAPX as usize
    }

    fn attach_test_socket(gs: &mut GameState, nr: usize) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("get listener address");
        let client = TcpStream::connect(addr).expect("connect test client");
        let (server, _) = listener.accept().expect("accept test client");
        drop(client);
        gs.players[nr].sock = Some(GameStream::Plain(server));
    }

    fn reset_packets(gs: &mut GameState, nr: usize) {
        crate::test_helpers::clear_sent(gs, nr);
        gs.players[nr].tbuf.fill(0);
    }

    fn place_character(gs: &mut GameState, cn: usize, x: i16, y: i16, flags: u64, name: &str) {
        gs.characters[cn] = core::types::Character::default();
        gs.characters[cn].used = USE_ACTIVE;
        gs.characters[cn].flags = flags;
        gs.characters[cn].x = x;
        gs.characters[cn].y = y;
        gs.characters[cn].tox = x;
        gs.characters[cn].toy = y;
        gs.characters[cn].frx = x;
        gs.characters[cn].fry = y;
        gs.characters[cn].dir = core::constants::DX_RIGHT;
        write_ascii_into_fixed(&mut gs.characters[cn].name, name);
        write_ascii_into_fixed(&mut gs.characters[cn].reference, name);
        gs.map[map_index(x, y)].ch = cn as u32;
    }

    #[allow(clippy::too_many_arguments)]
    fn configure_item(
        gs: &mut GameState,
        item_idx: usize,
        name: &str,
        reference: &str,
        description: &str,
        flags: u64,
        temp: u16,
        position: Option<(i16, i16)>,
    ) {
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].flags = flags;
        gs.items[item_idx].temp = temp;
        write_ascii_into_fixed(&mut gs.items[item_idx].name, name);
        write_ascii_into_fixed(&mut gs.items[item_idx].reference, reference);
        write_ascii_into_fixed(&mut gs.items[item_idx].description, description);

        if let Some((x, y)) = position {
            gs.items[item_idx].x = x as u16;
            gs.items[item_idx].y = y as u16;
            gs.map[map_index(x, y)].it = item_idx as u32;
            gs.map[map_index(x, y)].light = 64;
        }
    }

    fn build_u16_packet(value: u16) -> [u8; 3] {
        let mut packet = [0u8; 3];
        packet[1..3].copy_from_slice(&value.to_le_bytes());
        packet
    }

    fn build_u32_packet(value: u32) -> [u8; 5] {
        let mut packet = [0u8; 5];
        packet[1..5].copy_from_slice(&value.to_le_bytes());
        packet
    }

    fn equip_from_cursor(gs: &mut GameState, nr: usize, worn_slot: usize) {
        let mut packet = [0u8; 13];
        packet[1..5].copy_from_slice(&1u32.to_le_bytes());
        packet[5..9].copy_from_slice(&(worn_slot as u32).to_le_bytes());
        write_inbuf(gs, nr, &packet);
        plr_cmd_inv(gs, nr);
    }

    #[test]
    fn plr_cmd_look_handles_character_and_depot_requests() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            write_inbuf(gs, nr, &build_u16_packet(cn as u16));
            plr_cmd_look(gs, nr, false);
            assert_eq!(gs.characters[cn].data[71], core::constants::CNTSAY);

            gs.characters[cn].data[71] = 0;
            write_inbuf(gs, nr, &build_u16_packet(cn as u16));
            plr_cmd_look(gs, nr, true);
            assert_eq!(gs.characters[cn].data[71], 0);

            reset_packets(gs, nr);
            gs.map[map_index(10, 10)].flags |= u64::from(MF_BANK);
            write_inbuf(gs, nr, &build_u16_packet((cn as u16) | 0x8000));
            plr_cmd_look(gs, nr, false);
            assert!(gs.players[nr].tptr >= 16);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::Look1 as u8);
        });
    }

    #[test]
    fn plr_cmd_stat_raises_each_supported_stat_family() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].points = 50_000;
            gs.characters[cn].attrib[0][0] = 1;
            gs.characters[cn].attrib[0][2] = 10;
            gs.characters[cn].attrib[0][3] = 1;
            gs.characters[cn].hp[0] = 10;
            gs.characters[cn].hp[2] = 20;
            gs.characters[cn].hp[3] = 1;
            gs.characters[cn].end[0] = 10;
            gs.characters[cn].end[2] = 20;
            gs.characters[cn].end[3] = 1;
            gs.characters[cn].mana[0] = 10;
            gs.characters[cn].mana[2] = 20;
            gs.characters[cn].mana[3] = 1;
            gs.characters[cn].skill[skills::SK_LIGHT][0] = 1;
            gs.characters[cn].skill[skills::SK_LIGHT][2] = 20;
            gs.characters[cn].skill[skills::SK_LIGHT][3] = 1;

            let cases = [
                (0u16, 1u16, "attrib"),
                (5u16, 1u16, "hp"),
                (6u16, 1u16, "end"),
                (7u16, 1u16, "mana"),
                ((8 + skills::SK_LIGHT) as u16, 1u16, "skill"),
            ];

            for (stat_idx, amount, kind) in cases {
                let mut packet = [0u8; 5];
                packet[1..3].copy_from_slice(&stat_idx.to_le_bytes());
                packet[3..5].copy_from_slice(&amount.to_le_bytes());
                write_inbuf(gs, nr, &packet);
                plr_cmd_stat(gs, nr);

                match kind {
                    "attrib" => assert_eq!(gs.characters[cn].attrib[0][0], 2),
                    "hp" => assert_eq!(gs.characters[cn].hp[0], 11),
                    "end" => assert_eq!(gs.characters[cn].end[0], 11),
                    "mana" => assert_eq!(gs.characters[cn].mana[0], 11),
                    "skill" => assert_eq!(gs.characters[cn].skill[skills::SK_LIGHT][0], 2),
                    _ => unreachable!(),
                }
            }

            let previous_points = gs.characters[cn].points;
            let mut invalid_packet = [0u8; 5];
            invalid_packet[1..3].copy_from_slice(&108u16.to_le_bytes());
            invalid_packet[3..5].copy_from_slice(&100u16.to_le_bytes());
            write_inbuf(gs, nr, &invalid_packet);
            plr_cmd_stat(gs, nr);
            assert_eq!(gs.characters[cn].points, previous_points);
        });
    }

    #[test]
    fn plr_cmd_input_buffers_chunks_and_runs_final_do_say() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            gs.god_password = "test-god-pw".to_owned();
            let input = b"test-god-pw";
            for part in 1..=8u8 {
                let start = ((part - 1) as usize) * 15;
                let end = (start + 15).min(input.len());
                let mut packet = [0u8; 16];
                if start < input.len() {
                    packet[1..1 + (end - start)].copy_from_slice(&input[start..end]);
                }
                write_inbuf(gs, nr, &packet);
                plr_cmd_input(gs, nr, part);
            }

            let flags = gs.characters[cn].flags;
            assert_ne!(flags & CharacterFlags::God.bits(), 0);
            assert_ne!(flags & CharacterFlags::Creator.bits(), 0);
        });
    }

    #[test]
    fn plr_cmd_ctick_updates_roundtrip_timing() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            gs.globals.ticker = 777;
            let mut packet = [0u8; 5];
            packet[1..5].copy_from_slice(&123_456u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_ctick(&gs.globals, &mut gs.players, nr);
            assert_eq!(gs.players[nr].rtick, 123_456);
            assert_eq!(gs.players[nr].lasttick, 777);
        });
    }

    #[test]
    fn plr_cmd_ping_queues_pong_packet() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let mut packet = [0u8; 9];
            packet[1..5].copy_from_slice(&77u32.to_le_bytes());
            packet[5..9].copy_from_slice(&1234u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);

            plr_cmd_ping(gs, nr);

            assert_eq!(gs.players[nr].tptr, 16);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::Pong as u8);
            assert_eq!(
                u32::from_le_bytes(gs.players[nr].tbuf[1..5].try_into().unwrap()),
                77
            );
            assert_eq!(
                u32::from_le_bytes(gs.players[nr].tbuf[5..9].try_into().unwrap()),
                1234
            );
        });
    }

    #[test]
    fn plr_cmd_look_item_validates_coordinates_and_visible_items() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            configure_item(
                gs,
                10,
                "Torch",
                "torch",
                "A testing torch.",
                ItemFlags::IF_LOOK.bits(),
                99,
                Some((10, 10)),
            );
            gs.characters[cn].item[0] = 10;

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(10u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(10u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_look_item(gs, nr);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            reset_packets(gs, nr);
            let old_tptr = crate::test_helpers::sent_len(gs, nr);
            packet[1..3].copy_from_slice(&(core::constants::SERVER_MAPX as u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_look_item(gs, nr);
            assert_eq!(crate::test_helpers::sent_len(gs, nr), old_tptr);
            assert_eq!(gs.characters[cn].x, 10);
        });
    }

    #[test]
    fn plr_cmd_give_sets_give_action_for_valid_targets() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.globals.ticker = 88;
            gs.characters[cn].attack_cn = 9;
            let packet = build_u32_packet(2);
            write_inbuf(gs, nr, &packet);
            plr_cmd_give(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(gs.characters[cn].attack_cn, 0);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_GIVE as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 2);
            assert_eq!(gs.characters[cn].data[12], 88);
        });
    }

    #[test]
    fn plr_cmd_turn_sets_turn_target_even_when_build_flag_is_set() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.globals.ticker = 42;
            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(13u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(17u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_turn(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_TURN as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 13);
            assert_eq!(gs.characters[cn].misc_target2, 17);
            assert_eq!(gs.characters[cn].data[12], 42);

            gs.characters[cn].flags |= CharacterFlags::BuildMode.bits();
            gs.characters[cn].misc_action = 0;
            plr_cmd_turn(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_TURN as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 13);
            assert_eq!(gs.characters[cn].misc_target2, 17);
        });
    }

    #[test]
    fn plr_cmd_drop_sets_drop_action_in_all_modes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.globals.ticker = 123;
            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(12u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(14u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);

            plr_cmd_drop(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_DROP as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 12);
            assert_eq!(gs.characters[cn].misc_target2, 14);
            assert_eq!(gs.characters[cn].data[12], 123);

            gs.characters[cn].flags |= CharacterFlags::BuildMode.bits();
            gs.characters[cn].misc_action = 0;
            plr_cmd_drop(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_DROP as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 12);
            assert_eq!(gs.characters[cn].misc_target2, 14);

            gs.characters[cn].misc_action = 0;
            plr_cmd_drop(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_DROP as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 12);
            assert_eq!(gs.characters[cn].misc_target2, 14);
        });
    }

    #[test]
    fn plr_cmd_pickup_schedules_pickup_in_all_modes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(
                gs,
                10,
                "Build Marker",
                "marker",
                "Temporary build marker.",
                0,
                10,
                Some((12, 10)),
            );
            gs.map[map_index(12, 10)].fsprite = 55;
            gs.map[map_index(12, 10)].flags |= u64::from(MF_MOVEBLOCK) | u64::from(MF_SIGHTBLOCK);

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(12u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(10u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);

            gs.characters[cn].flags |= CharacterFlags::BuildMode.bits();
            plr_cmd_pickup(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_PICKUP as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 12);
            assert_eq!(gs.characters[cn].misc_target2, 10);
            assert_eq!(gs.map[map_index(12, 10)].it, 10);
            assert_eq!(gs.items[10].used, USE_ACTIVE);

            gs.characters[cn].flags &= !CharacterFlags::BuildMode.bits();
            gs.globals.ticker = 90;
            plr_cmd_pickup(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_PICKUP as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 12);
            assert_eq!(gs.characters[cn].misc_target2, 10);
            assert_eq!(gs.characters[cn].data[12], 90);
        });
    }

    #[test]
    fn plr_cmd_attack_sets_attack_state_and_remembers_pvp() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let target = 2;
            place_character(
                gs,
                target,
                11,
                10,
                CharacterFlags::Player.bits(),
                "Purple Target",
            );
            gs.characters[cn].kindred = traits::KIN_PURPLE as i32;
            gs.characters[target].kindred = traits::KIN_PURPLE as i32;
            gs.globals.ticker = 314;

            write_inbuf(gs, nr, &build_u32_packet(target as u32));
            plr_cmd_attack(&gs.map, &mut gs.characters, &gs.globals, &gs.players, nr);

            assert_eq!(gs.characters[cn].attack_cn, target as u16);
            assert_eq!(gs.characters[cn].goto_x, 0);
            assert_eq!(gs.characters[cn].misc_action, 0);
            assert_eq!(
                gs.characters[cn].data[core::constants::CHD_ATTACKVICT],
                target as i32
            );
            assert_eq!(gs.characters[cn].data[core::constants::CHD_ATTACKTIME], 314);
        });
    }

    #[test]
    fn plr_cmd_mode_validates_speed_modes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            write_inbuf(gs, nr, &build_u16_packet(2));
            plr_cmd_mode(&mut gs.characters, &gs.players, nr);
            assert_eq!(gs.characters[cn].mode, 2);

            write_inbuf(gs, nr, &build_u16_packet(3));
            plr_cmd_mode(&mut gs.characters, &gs.players, nr);
            assert_eq!(gs.characters[cn].mode, 2);
        });
    }

    #[test]
    fn plr_cmd_move_and_reset_update_navigation_fields() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.globals.ticker = 5150;
            let mut move_packet = [0u8; 5];
            move_packet[1..3].copy_from_slice(&(15u16).to_le_bytes());
            move_packet[3..5].copy_from_slice(&(18u16).to_le_bytes());
            write_inbuf(gs, nr, &move_packet);
            plr_cmd_move(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(gs.characters[cn].goto_x, 15);
            assert_eq!(gs.characters[cn].goto_y, 18);
            assert_eq!(gs.characters[cn].data[12], 5150);

            gs.characters[cn].use_nr = 7;
            gs.characters[cn].skill_nr = 9;
            gs.characters[cn].attack_cn = 5;
            gs.characters[cn].misc_action = 8;
            plr_cmd_reset(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(gs.characters[cn].use_nr, 0);
            assert_eq!(gs.characters[cn].skill_nr, 0);
            assert_eq!(gs.characters[cn].attack_cn, 0);
            assert_eq!(gs.characters[cn].goto_x, 0);
            assert_eq!(gs.characters[cn].goto_y, 0);
            assert_eq!(gs.characters[cn].misc_action, 0);
        });
    }

    #[test]
    fn plr_cmd_skill_requires_a_known_skill_and_valid_target() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let target = 2;
            place_character(gs, target, 11, 10, 0, "Skill Target");

            let mut packet = [0u8; 9];
            packet[1..5].copy_from_slice(&(skills::SK_LIGHT as u32).to_le_bytes());
            packet[5..9].copy_from_slice(&(target as u32).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_skill(&mut gs.characters, &gs.players, nr);
            assert_eq!(gs.characters[cn].skill_nr, 0);

            gs.characters[cn].skill[skills::SK_LIGHT][0] = 1;
            plr_cmd_skill(&mut gs.characters, &gs.players, nr);
            assert_eq!(gs.characters[cn].skill_nr, skills::SK_LIGHT as u16);
            assert_eq!(gs.characters[cn].skill_target1, target as u16);
        });
    }

    #[test]
    fn plr_cmd_inv_look_handles_regular_item_lookups_in_all_modes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            configure_item(gs, 10, "Gem", "gem", "A bright test gem.", 0, 55, None);
            gs.characters[cn].item[3] = 10;

            write_inbuf(gs, nr, &build_u16_packet(3));
            plr_cmd_inv_look(gs, nr);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            gs.characters[cn].flags |= CharacterFlags::BuildMode.bits();
            gs.characters[cn].item[5] = 10;
            reset_packets(gs, nr);
            write_inbuf(gs, nr, &build_u16_packet(5));
            plr_cmd_inv_look(gs, nr);
            assert_eq!(gs.characters[cn].citem, 0);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);
        });
    }

    #[test]
    fn plr_cmd_use_sets_use_action_target() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.globals.ticker = 200;
            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(14u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(9u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_use(&mut gs.characters, &gs.globals, &gs.players, nr);
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_USE as u16
            );
            assert_eq!(gs.characters[cn].misc_target1, 14);
            assert_eq!(gs.characters[cn].misc_target2, 9);
            assert_eq!(gs.characters[cn].data[12], 200);
        });
    }

    #[test]
    fn plr_cmd_autoloot_transfers_matching_corpse_items_and_gold() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let corpse = 2;
            place_character(gs, corpse, 11, 10, CharacterFlags::Body.bits(), "Corpse");
            gs.characters[corpse].gold = 123;

            let inv_item = 20;
            configure_item(gs, inv_item, "Bone", "bone", "A bone.", 0, 1, None);
            gs.characters[corpse].item[0] = inv_item as u32;

            let potion = 22;
            configure_item(
                gs,
                potion,
                "Healing Potion",
                "healing potion",
                "A potion.",
                core::constants::ItemFlags::IF_TAKE.bits(),
                core::constants::IT_HEALING_POTION as u16,
                None,
            );
            gs.characters[corpse].item[1] = potion as u32;

            let worn_item = 21;
            configure_item(gs, worn_item, "Skull", "skull", "A skull.", 0, 2, None);
            gs.characters[corpse].worn[0] = worn_item as u32;

            configure_item(
                gs,
                30,
                "Tombstone",
                "tombstone",
                "A marked tombstone.",
                0,
                core::constants::IT_TOMBSTONE as u16,
                Some((11, 10)),
            );
            gs.items[30].data[0] = corpse as u32;

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(11u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(10u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_autoloot(gs, nr);

            assert_eq!(gs.characters[cn].gold, 123);
            assert_eq!(gs.characters[corpse].gold, 0);
            assert_eq!(gs.characters[corpse].item[0], inv_item as u32);
            assert_eq!(
                gs.characters[corpse].item[1], 0,
                "default config should take potions"
            );
            assert_eq!(gs.characters[corpse].worn[0], worn_item as u32);
        });
    }

    #[test]
    fn plr_cmd_autoloot_config_updates_session_and_gates_gold() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            let mut cfg = core::autoloot::AutolootConfig::default();
            cfg.set(core::autoloot::AutolootCategories::GOLD, false);
            cfg.ratling_min_rank = core::autoloot::EyeRank::Duke;
            let mut packet = [0u8; 5];
            packet[1..5].copy_from_slice(&cfg.to_wire_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_autoloot_config(&mut gs.players, nr);
            assert_eq!(gs.players[nr].autoloot, cfg);

            let corpse = 2;
            place_character(gs, corpse, 11, 10, CharacterFlags::Body.bits(), "Corpse");
            gs.characters[corpse].gold = 99;
            configure_item(
                gs,
                30,
                "Tombstone",
                "tombstone",
                "A marked tombstone.",
                0,
                core::constants::IT_TOMBSTONE as u16,
                Some((11, 10)),
            );
            gs.items[30].data[0] = corpse as u32;

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(11u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(10u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_autoloot(gs, nr);

            assert_eq!(gs.characters[cn].gold, 0);
            assert_eq!(gs.characters[corpse].gold, 99);
        });
    }

    #[test]
    fn plr_cmd_autoloot_transfers_diagonal_corpse_gold() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let corpse = 2;
            place_character(gs, corpse, 11, 11, CharacterFlags::Body.bits(), "Corpse");
            gs.characters[corpse].gold = 456;

            configure_item(
                gs,
                30,
                "Tombstone",
                "tombstone",
                "A marked tombstone.",
                0,
                core::constants::IT_TOMBSTONE as u16,
                Some((11, 11)),
            );
            gs.items[30].data[0] = corpse as u32;

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&(11u16).to_le_bytes());
            packet[3..5].copy_from_slice(&(11u16).to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_autoloot(gs, nr);

            assert_eq!(gs.characters[cn].gold, 456);
            assert_eq!(gs.characters[corpse].gold, 0);
        });
    }

    #[test]
    fn plr_cmd_inv_covers_swap_gold_use_and_look_branches() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            configure_item(
                gs,
                10,
                "Cursor Item",
                "cursor item",
                "Cursor item description.",
                0,
                10,
                None,
            );
            configure_item(
                gs,
                11,
                "Inventory Item",
                "inventory item",
                "Inventory item description.",
                0,
                11,
                None,
            );
            configure_item(
                gs,
                12,
                "Worn Item",
                "worn item",
                "Worn item description.",
                0,
                12,
                None,
            );

            gs.characters[cn].citem = 10;
            gs.characters[cn].item[3] = 11;

            let mut packet = [0u8; 13];
            packet[1..5].copy_from_slice(&0u32.to_le_bytes());
            packet[5..9].copy_from_slice(&3u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].item[3], 10);
            assert_eq!(gs.characters[cn].citem, 11);

            gs.characters[cn].citem = 0;
            gs.characters[cn].worn[0] = 12;
            packet[1..5].copy_from_slice(&1u32.to_le_bytes());
            packet[5..9].copy_from_slice(&0u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].citem, 12);
            assert_eq!(gs.characters[cn].worn[0], 0);

            gs.characters[cn].citem = 0;
            gs.characters[cn].gold = 500;
            packet[1..5].copy_from_slice(&2u32.to_le_bytes());
            packet[5..9].copy_from_slice(&123u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].citem, 0x8000_0000 | 123);
            assert_eq!(gs.characters[cn].gold, 377);

            packet[1..5].copy_from_slice(&5u32.to_le_bytes());
            packet[5..9].copy_from_slice(&2u32.to_le_bytes());
            packet[9..13].copy_from_slice(&7u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].use_nr, 2);
            assert_eq!(gs.characters[cn].skill_target1, 7);

            packet[1..5].copy_from_slice(&6u32.to_le_bytes());
            packet[5..9].copy_from_slice(&4u32.to_le_bytes());
            packet[9..13].copy_from_slice(&8u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].use_nr, 24);
            assert_eq!(gs.characters[cn].skill_target1, 8);

            gs.characters[cn].worn[1] = 12;
            reset_packets(gs, nr);
            packet[1..5].copy_from_slice(&7u32.to_le_bytes());
            packet[5..9].copy_from_slice(&1u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            reset_packets(gs, nr);
            gs.characters[cn].item[2] = 11;
            packet[1..5].copy_from_slice(&8u32.to_le_bytes());
            packet[5..9].copy_from_slice(&2u32.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);
        });
    }

    #[test]
    fn plr_cmd_inv_destroy_frees_carried_item() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            configure_item(gs, 10, "Junk", "junk", "Junk.", 0, 10, None);
            gs.characters[cn].citem = 10;

            let mut packet = [0u8; 13];
            packet[1..5].copy_from_slice(&core::constants::INV_DESTROY_CITEM.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);

            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.items[10].used, core::constants::USE_EMPTY);
            assert!(logged_text(gs, nr).contains("You destroyed the Junk."));
        });
    }

    #[test]
    fn plr_cmd_inv_sort_compacts_backpack() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(gs, 10, "A", "a", "A.", 0, 10, None);
            configure_item(gs, 11, "B", "b", "B.", 0, 11, None);
            gs.characters[cn].item[3] = 10;
            gs.characters[cn].item[7] = 11;

            let mut packet = [0u8; 13];
            packet[1..5].copy_from_slice(&core::constants::INV_SORT.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);

            assert_ne!(gs.characters[cn].item[0], 0);
            assert_ne!(gs.characters[cn].item[1], 0);
            assert!(gs.characters[cn].item[2..].iter().all(|&it| it == 0));
        });
    }

    #[test]
    fn plr_cmd_inv_destroy_ignores_carried_gold() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].citem = 0x8000_0000 | 250;

            let mut packet = [0u8; 13];
            packet[1..5].copy_from_slice(&core::constants::INV_DESTROY_CITEM.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_inv(gs, nr);

            assert_eq!(gs.characters[cn].citem, 0x8000_0000 | 250);
        });
    }

    #[test]
    fn plr_cmd_inv_equips_twohanded_item_and_stores_both_hand_items() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(
                gs,
                10,
                "Pickaxe",
                "pickaxe",
                "A two-handed pickaxe.",
                0,
                458,
                None,
            );
            configure_item(
                gs,
                11,
                "Dagger",
                "dagger",
                "A one-handed dagger.",
                0,
                11,
                None,
            );
            configure_item(gs, 12, "Torch", "torch", "A hand-held torch.", 0, 12, None);
            gs.items[10].placement = PL_WEAPON | PL_TWOHAND;
            gs.items[11].placement = PL_WEAPON;
            gs.items[12].placement = PL_SHIELD;

            gs.characters[cn].citem = 10;
            gs.characters[cn].worn[WN_RHAND] = 11;
            gs.characters[cn].worn[WN_LHAND] = 12;

            equip_from_cursor(gs, nr, WN_RHAND);

            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].worn[WN_RHAND], 10);
            assert_eq!(gs.characters[cn].worn[WN_LHAND], 0);
            assert!(gs.characters[cn].item.contains(&11));
            assert!(gs.characters[cn].item.contains(&12));
        });
    }

    #[test]
    fn plr_cmd_inv_equips_twohanded_item_with_empty_hands() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(
                gs,
                10,
                "Pickaxe",
                "pickaxe",
                "A two-handed pickaxe.",
                0,
                458,
                None,
            );
            gs.items[10].placement = PL_WEAPON | PL_TWOHAND;
            gs.characters[cn].citem = 10;

            equip_from_cursor(gs, nr, WN_RHAND);

            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].worn[WN_RHAND], 10);
            assert_eq!(gs.characters[cn].worn[WN_LHAND], 0);
            assert!(!gs.characters[cn].item.contains(&10));
        });
    }

    #[test]
    fn plr_cmd_inv_twohanded_equip_uses_exact_inventory_capacity() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(
                gs,
                10,
                "Pickaxe",
                "pickaxe",
                "A two-handed pickaxe.",
                0,
                458,
                None,
            );
            configure_item(gs, 11, "Torch", "torch", "A hand-held torch.", 0, 12, None);
            gs.items[10].placement = PL_WEAPON | PL_TWOHAND;
            gs.items[11].placement = PL_SHIELD;

            gs.characters[cn].item.fill(99);
            gs.characters[cn].item[39] = 0;
            gs.characters[cn].citem = 10;
            gs.characters[cn].worn[WN_LHAND] = 11;

            equip_from_cursor(gs, nr, WN_RHAND);

            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].worn[WN_RHAND], 10);
            assert_eq!(gs.characters[cn].worn[WN_LHAND], 0);
            assert_eq!(gs.characters[cn].item[39], 11);
        });
    }

    #[test]
    fn plr_cmd_inv_twohanded_equip_fails_atomically_without_inventory_space() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            configure_item(
                gs,
                10,
                "Pickaxe",
                "pickaxe",
                "A two-handed pickaxe.",
                0,
                458,
                None,
            );
            configure_item(
                gs,
                11,
                "Dagger",
                "dagger",
                "A one-handed dagger.",
                0,
                11,
                None,
            );
            configure_item(gs, 12, "Torch", "torch", "A hand-held torch.", 0, 12, None);
            gs.items[10].placement = PL_WEAPON | PL_TWOHAND;
            gs.items[11].placement = PL_WEAPON;
            gs.items[12].placement = PL_SHIELD;

            gs.characters[cn].item.fill(99);
            gs.characters[cn].item[39] = 0;
            gs.characters[cn].citem = 10;
            gs.characters[cn].worn[WN_RHAND] = 11;
            gs.characters[cn].worn[WN_LHAND] = 12;
            let inventory_before = gs.characters[cn].item;

            equip_from_cursor(gs, nr, WN_RHAND);

            assert_eq!(gs.characters[cn].citem, 10);
            assert_eq!(gs.characters[cn].worn[WN_RHAND], 11);
            assert_eq!(gs.characters[cn].worn[WN_LHAND], 12);
            assert_eq!(gs.characters[cn].item, inventory_before);
        });
    }

    #[test]
    fn plr_cmd_exit_punishes_and_disconnects_the_player() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].hp[5] = 10;
            gs.characters[cn].a_hp = 20_000;
            gs.characters[cn].gold = 1_000;
            gs.characters[cn].citem = 0x8000_0000 | 50;
            gs.map[map_index(10, 10)].ch = cn as u32;

            plr_cmd_exit(gs, nr);

            assert_eq!(gs.characters[cn].a_hp, 12_000);
            assert_eq!(gs.characters[cn].gold, 900);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].used, USE_NONACTIVE);
            assert_eq!(gs.characters[cn].player, 0);
            assert_eq!(gs.map[map_index(10, 10)].ch, 0);
            assert_eq!(gs.players[nr].state, ST_EXIT);
        });
    }

    #[test]
    fn plr_cmd_exit_does_not_punish_gods_or_creators() {
        for flag in [CharacterFlags::God, CharacterFlags::Creator] {
            with_test_gs(move |gs| {
                let (cn, nr) = add_test_player(gs);
                attach_test_socket(gs, nr);
                gs.characters[cn].flags |= flag.bits();
                gs.characters[cn].hp[5] = 10;
                gs.characters[cn].a_hp = 20_000;
                gs.characters[cn].gold = 1_000;

                plr_cmd_exit(gs, nr);

                assert_eq!(gs.characters[cn].a_hp, 20_000);
                assert_eq!(gs.characters[cn].gold, 1_000);
                assert_eq!(gs.players[nr].state, ST_EXIT);
            });
        }
    }

    #[test]
    fn plr_cmd_shop_handles_depot_withdrawals_and_corpse_gold() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.map[map_index(10, 10)].flags |= u64::from(MF_BANK);

            configure_item(
                gs,
                10,
                "Depot Item",
                "depot item",
                "Stored in the depot.",
                0,
                10,
                None,
            );
            gs.characters[cn].depot[0] = 10;

            let mut packet = [0u8; 5];
            packet[1..3].copy_from_slice(&((cn as u16) | 0x8000).to_le_bytes());
            packet[3..5].copy_from_slice(&0u16.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_shop(gs, nr);
            assert_eq!(gs.characters[cn].depot[0], 0);
            assert!(gs.characters[cn].item.contains(&10));

            let corpse = 2;
            place_character(gs, corpse, 11, 10, CharacterFlags::Body.bits(), "Corpse");
            gs.characters[corpse].gold = 345;
            packet[1..3].copy_from_slice(&(corpse as u16).to_le_bytes());
            packet[3..5].copy_from_slice(&61u16.to_le_bytes());
            write_inbuf(gs, nr, &packet);
            plr_cmd_shop(gs, nr);
            assert_eq!(gs.characters[cn].gold, 345);
            assert_eq!(gs.characters[corpse].gold, 0);
        });
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn movement_wrappers_move_characters_and_update_map_state() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let moves: [(&str, fn(&mut GameState, usize), i16, i16); 8] = [
                ("up", plr_move_up, 0, -1),
                ("down", plr_move_down, 0, 1),
                ("left", plr_move_left, -1, 0),
                ("right", plr_move_right, 1, 0),
                ("leftup", plr_move_leftup, -1, -1),
                ("leftdown", plr_move_leftdown, -1, 1),
                ("rightup", plr_move_rightup, 1, -1),
                ("rightdown", plr_move_rightdown, 1, 1),
            ];

            for (_, func, dx, dy) in moves {
                gs.map[map_index(gs.characters[cn].x, gs.characters[cn].y)].ch = 0;
                place_character(gs, cn, 10, 10, CharacterFlags::Player.bits(), "Mover");
                func(gs, cn);
                assert_eq!(gs.characters[cn].frx, 10);
                assert_eq!(gs.characters[cn].fry, 10);
                assert_eq!(gs.characters[cn].x, 10 + dx);
                assert_eq!(gs.characters[cn].y, 10 + dy);
                assert_eq!(gs.characters[cn].tox, 10 + dx);
                assert_eq!(gs.characters[cn].toy, 10 + dy);
                assert_eq!(gs.map[map_index(10, 10)].ch, 0);
                assert_eq!(gs.map[map_index(10 + dx, 10 + dy)].ch, cn as u32);
                assert_eq!(
                    gs.characters[cn].cerrno,
                    core::constants::ERR_SUCCESS as u16
                );
            }
        });
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn turn_wrappers_and_front_tile_helpers_resolve_expected_directions() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let turns: [(fn(&mut GameState, usize), u8); 8] = [
                (plr_turn_up, core::constants::DX_UP),
                (plr_turn_leftup, core::constants::DX_LEFTUP),
                (plr_turn_leftdown, core::constants::DX_LEFTDOWN),
                (plr_turn_down, core::constants::DX_DOWN),
                (plr_turn_rightdown, core::constants::DX_RIGHTDOWN),
                (plr_turn_rightup, core::constants::DX_RIGHTUP),
                (plr_turn_left, core::constants::DX_LEFT),
                (plr_turn_right, core::constants::DX_RIGHT),
            ];

            for (func, expected_dir) in turns {
                func(gs, cn);
                assert_eq!(gs.characters[cn].dir, expected_dir);
                assert_eq!(
                    gs.characters[cn].cerrno,
                    core::constants::ERR_SUCCESS as u16
                );
            }

            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;
            gs.characters[cn].dir = core::constants::DX_UP;
            assert_eq!(
                plr_front_tile(&mut gs.characters, cn, "test"),
                Some((map_index(10, 9), 10, 9))
            );
            assert_eq!(
                plr_cardinal_front_tile(&gs.characters, cn),
                Some((map_index(10, 9), 10, 9))
            );

            gs.characters[cn].dir = 99;
            assert_eq!(plr_front_tile(&mut gs.characters, cn, "bad"), None);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            gs.characters[cn].dir = core::constants::DX_LEFTUP;
            assert_eq!(plr_cardinal_front_tile(&gs.characters, cn), None);
        });
    }

    #[test]
    fn plr_attack_and_plr_give_handle_front_tile_interactions() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].dir = core::constants::DX_RIGHT;

            plr_attack(gs, cn, false);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            reset_packets(gs, nr);
            let target = 2;
            place_character(gs, target, 11, 10, 0, "NPC Target");
            gs.characters[cn].attack_cn = target as u16;
            plr_attack(gs, cn, false);
            assert_eq!(gs.characters[cn].current_enemy, target as u16);

            place_character(gs, target, 11, 10, 0, "NPC Target");
            gs.map[map_index(11, 10)].ch = 0;
            gs.map[map_index(11, 10)].to_ch = target as u32;
            gs.characters[cn].citem = 0x8000_0000 | 250;
            plr_give(gs, cn);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(
                gs.characters[cn].cerrno,
                core::constants::ERR_SUCCESS as u16
            );
        });
    }

    #[test]
    fn social_actions_and_wrappers_log_messages_and_set_success() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            plr_social_action(gs, cn, "You grin.\n", "{} grins.\n", "grins");
            assert_eq!(
                gs.characters[cn].cerrno,
                core::constants::ERR_SUCCESS as u16
            );
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            reset_packets(gs, nr);
            plr_bow(gs, cn);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);

            reset_packets(gs, nr);
            plr_wave(gs, cn);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);
        });
    }

    #[test]
    fn plr_pickup_handles_citem_money_and_regular_items() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].dir = core::constants::DX_RIGHT;

            gs.characters[cn].citem = 99;
            plr_pickup(gs, cn);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            gs.characters[cn].citem = 0;
            configure_item(
                gs,
                10,
                "Coin Pile",
                "coins",
                "A test pile of money.",
                (ItemFlags::IF_TAKE | ItemFlags::IF_MONEY).bits(),
                10,
                Some((11, 10)),
            );
            gs.items[10].value = 345;
            plr_pickup(gs, cn);
            assert_eq!(gs.characters[cn].gold, 345);
            assert_eq!(gs.map[map_index(11, 10)].it, 0);
            assert_eq!(gs.items[10].used, USE_EMPTY);

            configure_item(
                gs,
                11,
                "Rock",
                "rock",
                "A test rock.",
                ItemFlags::IF_TAKE.bits(),
                11,
                Some((11, 10)),
            );
            plr_pickup(gs, cn);
            assert_eq!(gs.characters[cn].item[0], 11);
            assert_eq!(gs.items[11].carried, cn as u16);
            assert_eq!(gs.map[map_index(11, 10)].it, 0);
        });
    }

    #[test]
    fn plr_use_and_plr_skill_cover_guard_paths() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].dir = core::constants::DX_RIGHT;

            plr_use(gs, cn);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            configure_item(
                gs,
                10,
                "Decoration",
                "decoration",
                "Not actually usable.",
                0,
                10,
                Some((11, 10)),
            );
            plr_use(gs, cn);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            reset_packets(gs, nr);
            gs.characters[cn].skill_target2 = skills::SK_LIGHT as u16;
            plr_skill(gs, cn);
            assert!(crate::test_helpers::sent_len(gs, nr) > 0);
        });
    }

    #[test]
    fn plr_drop_handles_blocked_tiles_and_money_drops() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].dir = core::constants::DX_RIGHT;

            configure_item(
                gs,
                10,
                "Carried Item",
                "carried item",
                "A test carried item.",
                0,
                10,
                None,
            );
            gs.characters[cn].citem = 10;
            gs.map[map_index(11, 10)].flags |= u64::from(MF_MOVEBLOCK);
            plr_drop(gs, cn);
            assert_eq!(gs.characters[cn].citem, 10);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            gs.map[map_index(11, 10)].flags = 0;
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].citem = 0x8000_0000 | 250;
            plr_drop(gs, cn);
            let dropped = gs.map[map_index(11, 10)].it as usize;
            assert_ne!(dropped, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_ne!(gs.items[dropped].flags & ItemFlags::IF_MONEY.bits(), 0);
            assert_eq!(gs.items[dropped].value, 250);
            assert_eq!(gs.items[dropped].carried, 0);
            assert_eq!(gs.items[dropped].x, 11);
            assert_eq!(gs.items[dropped].y, 10);
        });
    }

    #[test]
    fn plr_misc_dispatch_and_status_helpers_cover_known_and_unknown_paths() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            gs.characters[cn].status2 = 7;
            plr_misc(gs, cn);
            assert_eq!(
                gs.characters[cn].cerrno,
                core::constants::ERR_SUCCESS as u16
            );

            gs.characters[cn].status2 = 999;
            plr_misc(gs, cn);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);

            gs.characters[cn].dir = core::constants::DX_LEFTDOWN;
            plr_reset_status(&mut gs.characters, cn);
            assert_eq!(gs.characters[cn].status, 5);

            gs.characters[cn].dir = 255;
            plr_reset_status(&mut gs.characters, cn);
            assert_eq!(gs.characters[cn].dir, core::constants::DX_UP);
            assert_eq!(gs.characters[cn].status, 0);
        });
    }

    #[test]
    fn target_helpers_and_doact_handle_empty_and_blocked_tiles() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let target_tile = map_index(11, 10);

            assert!(plr_check_target(&gs.map, &gs.items, target_tile));
            assert!(plr_set_target(&mut gs.map, &gs.items, target_tile, cn));
            assert_eq!(gs.map[target_tile].to_ch, cn as u32);

            gs.map[target_tile].to_ch = 0;
            gs.map[target_tile].ch = 3;
            assert!(!plr_check_target(&gs.map, &gs.items, target_tile));
            gs.map[target_tile].ch = 0;

            configure_item(
                gs,
                10,
                "Blocker",
                "blocker",
                "A blocking item.",
                ItemFlags::IF_MOVEBLOCK.bits(),
                10,
                Some((11, 10)),
            );
            assert!(!plr_check_target(&gs.map, &gs.items, target_tile));

            gs.characters[cn].dir = core::constants::DX_RIGHTDOWN;
            gs.characters[cn].status = 99;
            gs.characters[cn].flags = 0;
            gs.characters[cn].used = USE_EMPTY;
            plr_doact(gs, cn);
            assert_eq!(gs.characters[cn].status, 7);
        });
    }

    /// Regression test: a character that died inside its own action (trap,
    /// deathtrap) still got the trailing `plr_doact` driver tick, letting the
    /// corpse start a step and reserve a tile.
    #[test]
    fn doact_gives_corpses_no_driver_tick() {
        with_test_gs(|gs| {
            let cn = 2;
            place_character(gs, cn, 10, 10, CharacterFlags::Body.bits(), "Corpse");
            gs.characters[cn].data[92] = 100;
            gs.characters[cn].goto_x = 12;
            gs.characters[cn].goto_y = 10;

            plr_doact(gs, cn);

            assert_eq!(gs.map[map_index(11, 10)].to_ch, 0);
        });
    }
}
