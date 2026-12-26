use core::{
    constants::{CharacterFlags, SPEEDTAB, TICKS},
    logout_reasons::LogoutReason,
    server_commands::{ITEM_COUNT_PACKET_LEN, ItemCountArea, ServerCommandType, encode_item_count},
};

use crate::{
    driver,
    game_state::GameState,
    player::{
        commands::{
            plr_doact, plr_misc, plr_move_down, plr_move_left, plr_move_leftdown, plr_move_leftup,
            plr_move_right, plr_move_rightdown, plr_move_rightup, plr_move_up, plr_turn_down,
            plr_turn_left, plr_turn_leftdown, plr_turn_leftup, plr_turn_right, plr_turn_rightdown,
            plr_turn_rightup, plr_turn_up,
        },
        connection::{plr_login, plr_logout},
        map::{
            plr_change_light_ctx, plr_change_light_sources_ctx, plr_change_map_ctx,
            plr_change_position_ctx,
        },
        update::PlayerUpdateCtx,
    },
};

#[cfg(test)]
use crate::player::update;

/// Periodic medium-rate driver using an explicit game state.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
/// * `cn` - Character index to process.
pub fn player_driver_med(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
) {
    let ticker = globals.ticker;
    if characters[cn].data[12] + core::constants::TICKS * 15 > ticker {
        return;
    }

    let co = characters[cn].data[10];
    if co != 0 {
        driver::follow_driver(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            co as usize,
        );
    }
}

/// Port of `plr_act` from `svr_tick.cpp`
///
/// Per-character action state machine executed each tick. Handles stunned/
/// stoned conditions, executes idle/driver actions, advances walking/turning
/// frames based on `speedo`, and triggers move/turn/misc handlers when a
/// frame sequence completes.
///
/// # Arguments
/// * `cn` - Character index to process
pub fn plr_act(gs: &mut GameState, cn: usize) {
    let (stunned, flags, status) = (
        gs.characters[cn].stunned,
        gs.characters[cn].flags,
        gs.characters[cn].status,
    );

    if stunned != 0 {
        driver::act_idle(gs, cn);
        return;
    }

    if flags & CharacterFlags::Stoned.bits() != 0 {
        driver::act_idle(gs, cn);
        return;
    }

    match status {
        // idle states: call idle and driver
        0..=7 => {
            driver::act_idle(gs, cn);
            plr_doact(gs, cn);
        }

        // walk up: 16..22 increment, 23 execute
        16..=22 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        23 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 16;
                plr_move_up(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // walk down: 24..30 then 31
        24..=30 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        31 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 24;
                plr_move_down(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // walk left: 32..38 then 39
        32..=38 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        39 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 32;
                plr_move_left(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // walk right: 40..46 then 47
        40..=46 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        47 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 40;
                plr_move_right(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // left+up: 48..58 then 59
        48..=58 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        59 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 48;
                plr_move_leftup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // left+down: 60..70 then 71
        60..=70 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        71 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 60;
                plr_move_leftdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // right+up: 72..82 then 83
        72..=82 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        83 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 72;
                plr_move_rightup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // right+down: 84..94 then 95
        84..=94 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        95 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 84;
                plr_move_rightdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // turns: grouped ranges mapping to final turn actions
        96..=98 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        99 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 96;
                plr_turn_leftup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        100..=102 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        103 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 96;
                plr_turn_left(gs, cn);
                plr_doact(gs, cn);
            }
        }

        104..=106 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        107 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 104;
                plr_turn_rightup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        108..=110 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        111 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 108;
                plr_turn_right(gs, cn);
                plr_doact(gs, cn);
            }
        }

        112..=114 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        115 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 112;
                plr_turn_leftdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        116..=118 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        119 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 116;
                plr_turn_left(gs, cn);
                plr_doact(gs, cn);
            }
        }

        120..=122 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        123 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 120;
                plr_turn_rightdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        124..=126 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        127 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 124;
                plr_turn_right(gs, cn);
                plr_doact(gs, cn);
            }
        }

        128..=130 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        131 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 128;
                plr_turn_leftup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        132..=134 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        135 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 132;
                plr_turn_up(gs, cn);
                plr_doact(gs, cn);
            }
        }

        136..=138 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        139 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 136;
                plr_turn_leftdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        140..=142 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        143 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 140;
                plr_turn_down(gs, cn);
                plr_doact(gs, cn);
            }
        }

        144..=146 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        147 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 144;
                plr_turn_rightup(gs, cn);
                plr_doact(gs, cn);
            }
        }

        148..=150 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        151 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 148;
                plr_turn_up(gs, cn);
                plr_doact(gs, cn);
            }
        }

        152..=154 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        155 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 152;
                plr_turn_rightdown(gs, cn);
                plr_doact(gs, cn);
            }
        }

        156..=158 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        159 => {
            if speedo(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 156;
                plr_turn_down(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // misc actions: 160..166 increment, 167 execute misc then doact
        160..=166 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        167 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 160;
                plr_misc(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // misc down 168..174 then 175
        168..=174 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        175 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 168;
                plr_misc(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // misc left 176..182 then 183
        176..=182 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        183 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 176;
                plr_misc(gs, cn);
                plr_doact(gs, cn);
            }
        }

        // misc right 184..190 then 191
        184..=190 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status += 1;
            }
        }
        191 => {
            if speedo_action(&gs.characters, &gs.globals, cn) != 0 {
                gs.characters[cn].status = 184;
                plr_misc(gs, cn);
                plr_doact(gs, cn);
            }
        }

        _ => {
            let status = gs.characters[cn].status;
            log::error!(
                "plr_act: unknown character status {} for char {}",
                status,
                cn
            );
            gs.characters[cn].status = 0;
        }
    }
}

/// Fast helper to compute the per-tick movement index for a character.
///
/// Uses a precomputed `SPEEDTAB` and the global ticker modulo to determine
/// whether the character moves on the current sub-tick.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `n` - Character index
///
/// # Returns
///
/// * Value returned by `speedo`.
pub fn speedo(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    n: usize,
) -> i32 {
    let speed = (characters[n].speed as usize).min(core::constants::MAX_SPEEDTAB_SPEED_INDEX);
    let ctick = globals.ticker as usize % core::constants::CTICK_CYCLE_LEN;
    i32::from(SPEEDTAB[speed][ctick])
}

/// Fast helper to compute the per-tick attack/action index for a character.
///
/// Mirrors [`speedo`] but reads the independently-derived attack/action
/// speed row cached in `future3[2]` (see `really_update_char`) instead of
/// `speed`, so talent bonuses to one never advance the other.
///
/// # Arguments
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `n` - Character index
///
/// # Returns
///
/// * Value returned by the attack/action speed table lookup.
pub fn speedo_action(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    n: usize,
) -> i32 {
    let speed = (characters[n].future3[2] as usize).min(core::constants::MAX_SPEEDTAB_SPEED_INDEX);
    let ctick = globals.ticker as usize % core::constants::CTICK_CYCLE_LEN;
    i32::from(SPEEDTAB[speed][ctick])
}

/// Port of `plr_state` from `svr_tick.cpp`
/// Handles player state transitions (login, exit, timeouts)
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `nr` - Numeric identifier used by this function.
pub fn plr_state(gs: &mut GameState, nr: usize) {
    let ticker = gs.globals.ticker;
    let (lasttick, state) = (gs.players[nr].lasttick as i32, gs.players[nr].state);

    // Handle ST_EXIT timeout - close connection after 15 seconds
    if ticker.wrapping_sub(lasttick) > core::constants::TICKS * 15
        && state == core::constants::ST_EXIT
    {
        log::info!("Connection closed (ST_EXIT) for player {}", nr);
        gs.players[nr].sock = None;
        return;
    }

    // Handle idle timeout - logout after 60 seconds
    if ticker.wrapping_sub(lasttick) > core::constants::TICKS * 60 {
        log::info!("Idle timeout for player {}", nr);
        plr_logout(gs, 0, nr, LogoutReason::IdleTooLong);
        return;
    }

    match state {
        state if state == core::constants::ST_LOGIN => {
            plr_login(gs, nr);
        }
        state if state == core::constants::ST_CONNECT => {
            // The real client sends CL_API_LOGIN right after the TLS handshake.
            if ticker.wrapping_sub(lasttick) > core::constants::TICKS * 5 {
                log::info!("Connection closed (no login) for player {}", nr);
                gs.players[nr].sock = None;
            }
        }
        state if state == core::constants::ST_EXIT => {
            // Do nothing - handled above
        }
        _ => {
            log::warn!("UNKNOWN ST: {} for player {}", state, nr);
        }
    }
}

/// Port of `plr_change` from `svr_tick.cpp`
/// Sends changed player data to the client
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `nr` - Numeric identifier used by this function.
#[cfg(test)]
pub fn plr_change(gs: &mut GameState, nr: usize) {
    update::with_player_ctx(gs, nr, plr_change_ctx);
}

/// Context form of [`plr_change`]; runs on a tick worker.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
pub fn plr_change_ctx(ctx: &mut PlayerUpdateCtx) {
    let cn = ctx.cn;

    if cn == 0 || cn >= core::constants::MAXCHARS {
        log::error!("plr_change: invalid character number {}", cn);
        return;
    }

    let ticker = ctx.world.globals.ticker;
    let should_update = {
        let has_update_flag = (ctx.world.characters[cn].flags & CharacterFlags::Update.bits()) != 0;
        let ticker_match = (cn & 15) == (ticker as usize & 15);
        has_update_flag || ticker_match
    };

    if should_update {
        // Send full player stats update
        plr_change_stats(ctx);
    }

    // Always send combat-related updates
    plr_change_hp(ctx);
    plr_change_end(ctx);
    plr_change_mana(ctx);
    plr_change_dir(ctx);
    plr_change_points(ctx);
    plr_change_gold(ctx);

    // Send god load info every 32 ticks
    plr_change_load(ctx, ticker);

    // Send map position and scrolling
    plr_change_position_ctx(ctx);

    // Send light updates
    plr_change_light_ctx(ctx);

    // Send tile content updates
    plr_change_map_ctx(ctx);

    // Send the light-source list (after tiles, so blockers are current)
    plr_change_light_sources_ctx(ctx);

    // Send target updates
    plr_change_target(ctx);
}

/// Send full stats update to player
fn plr_change_stats(ctx: &mut PlayerUpdateCtx) {
    let cn = ctx.cn;
    let ch = &ctx.world.characters[cn];
    let items = ctx.world.items;

    // Send name in three parts if changed
    let name_changed = ctx.player.cpl.name[..] != ch.name[..];

    if name_changed {
        // part1: 15 bytes
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetCharName1 as u8;
        buf[1..16].copy_from_slice(&ch.name[0..15]);
        ctx.xsend(&buf, 16);

        // part2: next 15 bytes
        let mut buf2: [u8; 16] = [0; 16];
        buf2[0] = ServerCommandType::SetCharName2 as u8;
        buf2[1..16].copy_from_slice(&ch.name[15..30]);
        ctx.xsend(&buf2, 16);

        // part3: last 10 bytes + temp (u16 -> u32 slot)
        let mut buf3: [u8; 16] = [0; 16];
        buf3[0] = ServerCommandType::SetCharName3 as u8;
        buf3[1..11].copy_from_slice(&ch.name[30..40]);
        let temp_bytes = u32::from(ch.temp).to_le_bytes();
        buf3[11..15].copy_from_slice(&temp_bytes[0..4]);
        ctx.xsend(&buf3, 16);

        ctx.player.cpl.name.copy_from_slice(&ch.name);
    }

    // send mode if different
    let mode = i32::from(ch.mode);
    if ctx.player.cpl.mode != mode {
        let mut buf: [u8; 2] = [0; 2];
        buf[0] = ServerCommandType::SetCharMode as u8;
        buf[1] = ch.mode;
        ctx.xsend(&buf, 2);
        ctx.player.cpl.mode = mode;
    }

    // attribs (5 x 6 u16 values)
    for a in 0..5usize {
        let arr = ch.attrib[a];
        if ctx.player.cpl.attrib[a] != arr {
            let mut buf: [u8; 14] = [0; 14];
            buf[0] = ServerCommandType::SetCharAttrib as u8;
            buf[1] = a as u8;
            for (i, &v) in arr.iter().enumerate() {
                let off = 2 + i * 2;
                buf[off] = (v & 0xff) as u8;
                buf[off + 1] = (v >> 8) as u8;
            }
            ctx.xsend(&buf, 14);
            ctx.player.cpl.attrib[a] = arr;
        }
    }

    // hp, end, mana arrays (6 u16 each)
    let powers = [
        ServerCommandType::SetCharHp,
        ServerCommandType::SetCharEndur,
        ServerCommandType::SetCharMana,
    ];
    for (idx, code) in powers.iter().enumerate() {
        let different = match idx {
            0 => ctx.player.cpl.hp != ch.hp,
            1 => ctx.player.cpl.end != ch.end,
            2 => ctx.player.cpl.mana != ch.mana,
            _ => false,
        };
        if different {
            let mut buf: [u8; 13] = [0; 13];
            buf[0] = *code as u8;
            let arr: [u16; 6] = match idx {
                0 => ch.hp,
                1 => ch.end,
                2 => ch.mana,
                _ => ch.hp,
            };
            for (i, &v) in arr.iter().enumerate() {
                let off = 1 + i * 2;
                buf[off] = (v & 0xff) as u8;
                buf[off + 1] = (v >> 8) as u8;
            }
            ctx.xsend(&buf, 13);
            match idx {
                0 => ctx.player.cpl.hp = ch.hp,
                1 => ctx.player.cpl.end = ch.end,
                2 => ctx.player.cpl.mana = ch.mana,
                _ => {}
            }
        }
    }

    // skills (0..MAX_SKILLS)
    for s in 0..core::skills::MAX_SKILLS {
        let arr = ch.skill[s];
        if ctx.player.cpl.skill[s] != arr {
            let mut buf: [u8; 14] = [0; 14];
            buf[0] = ServerCommandType::SetCharSkill as u8;
            buf[1] = s as u8;
            for (i, &v) in arr.iter().enumerate() {
                let off = 2 + i * 2;
                buf[off] = (v & 0xff) as u8;
                buf[off + 1] = (v >> 8) as u8;
            }
            ctx.xsend(&buf, 14);
            ctx.player.cpl.skill[s] = arr;
        }
    }

    // items (40)
    for i in 0..40usize {
        let in_idx = ch.item[i] as usize;
        let cpl_item = ctx.player.cpl.item[i];

        // Check if changed OR if IF_UPDATE is set (but not for building mode)
        let needs_update = if in_idx != 0 {
            (cpl_item != in_idx as i32)
                || ((items[in_idx].flags & core::constants::ItemFlags::IF_UPDATE.bits()) != 0)
        } else {
            cpl_item != in_idx as i32
        };

        if in_idx != 0 && cpl_item != in_idx as i32 {
            ctx.deferred.acquired_item_temps.push(items[in_idx].temp);
        }

        if needs_update {
            let mut buf: [u8; 9] = [0; 9];
            buf[0] = ServerCommandType::SetCharItem as u8;
            let idx_bytes = (i as u32).to_le_bytes();
            buf[1..5].copy_from_slice(&idx_bytes);

            if in_idx != 0 {
                let it = &items[in_idx];
                let sprite = if it.active != 0 {
                    it.sprite[1]
                } else {
                    it.sprite[0]
                };
                let placement = it.placement as i16;
                buf[5] = (sprite & 0xff) as u8;
                buf[6] = ((sprite >> 8) & 0xff) as u8;
                buf[7] = (placement & 0xff) as u8;
                buf[8] = ((placement >> 8) & 0xff) as u8;
            } else {
                buf[5] = 0;
                buf[6] = 0;
                buf[7] = 0;
                buf[8] = 0;
            }

            ctx.xsend(&buf, 9);
            ctx.player.cpl.item[i] = in_idx as i32;
        }

        // Singles report 0 so the client only ever hears about real stacks.
        let count = match in_idx {
            0 => 0,
            _ => match items[in_idx].stack_count() {
                1 => 0,
                n => n.min(u32::from(u16::MAX)) as u16,
            },
        };
        if count != ctx.player.cpl.item_count[i] {
            ctx.xsend(
                &encode_item_count(ItemCountArea::Inventory, i as u8, u32::from(count)),
                ITEM_COUNT_PACKET_LEN,
            );
            ctx.player.cpl.item_count[i] = count;
        }
    }

    // worn (20)
    for i in 0..20usize {
        let in_idx = ch.worn[i] as usize;
        let cpl_worn = ctx.player.cpl.worn[i];

        // Check if changed OR if IF_UPDATE is set
        let needs_update = if in_idx != 0 {
            (cpl_worn != in_idx as i32)
                || ((items[in_idx].flags & core::constants::ItemFlags::IF_UPDATE.bits()) != 0)
        } else {
            cpl_worn != in_idx as i32
        };

        if needs_update {
            let mut buf: [u8; 9] = [0; 9];
            buf[0] = ServerCommandType::SetCharWorn as u8;
            let idx_bytes = (i as u32).to_le_bytes();
            buf[1..5].copy_from_slice(&idx_bytes);

            if in_idx != 0 {
                {
                    let it = &items[in_idx];
                    let sprite = if it.active != 0 {
                        it.sprite[1]
                    } else {
                        it.sprite[0]
                    };
                    let placement = it.placement as i16;
                    buf[5] = (sprite & 0xff) as u8;
                    buf[6] = ((sprite >> 8) & 0xff) as u8;
                    buf[7] = (placement & 0xff) as u8;
                    buf[8] = ((placement >> 8) & 0xff) as u8;
                }
                // Clear IF_UPDATE flag (applied on the tick thread)
                ctx.defer_clear_item_update(in_idx);
            } else {
                buf[5] = 0;
                buf[6] = 0;
                buf[7] = 0;
                buf[8] = 0;
            }

            ctx.xsend(&buf, 9);
            ctx.player.cpl.worn[i] = in_idx as i32;
        }
    }

    // spells (20)
    for i in 0..20usize {
        let in_idx = ch.spell[i] as usize;
        let cpl_spell = ctx.player.cpl.spell[i];
        let cpl_active = ctx.player.cpl.active[i];

        // Calculate current active fraction
        let (current_active_frac, has_update_flag) = if in_idx != 0 {
            let it = &items[in_idx];
            let frac = spell_active_frac(it.active, it.duration);
            let has_flag = (it.flags & core::constants::ItemFlags::IF_UPDATE.bits()) != 0;
            (frac, has_flag)
        } else {
            (0, false)
        };

        // Compute current spell_type (item template number used as skill identifier)
        let current_spell_type = if in_idx != 0 {
            items[in_idx].temp as i16
        } else {
            0
        };

        // Check if spell changed OR active fraction changed OR IF_UPDATE is set OR spell_type changed
        let needs_update = (cpl_spell != in_idx as i32)
            || (i16::from(cpl_active) != current_active_frac)
            || has_update_flag
            || (ctx.player.cpl.spell_type[i] != current_spell_type);

        if needs_update {
            let mut buf: [u8; 13] = [0; 13];
            buf[0] = ServerCommandType::SetCharSpell as u8;
            let idx_bytes = (i as u32).to_le_bytes();
            buf[1..5].copy_from_slice(&idx_bytes);

            if in_idx != 0 {
                {
                    let it = &items[in_idx];
                    let sprite = it.sprite[1];
                    let active_frac = current_active_frac;
                    let skill_nr = it.temp as i16;

                    buf[5] = (sprite & 0xff) as u8;
                    buf[6] = ((sprite >> 8) & 0xff) as u8;
                    buf[7] = (active_frac & 0xff) as u8;
                    buf[8] = ((active_frac >> 8) & 0xff) as u8;
                    buf[9] = (skill_nr & 0xff) as u8;
                    buf[10] = ((skill_nr >> 8) & 0xff) as u8;
                    let power = it.power.min(i16::MAX as u32) as i16;
                    buf[11] = (power & 0xff) as u8;
                    buf[12] = ((power >> 8) & 0xff) as u8;
                }
                // Clear IF_UPDATE flag (applied on the tick thread)
                ctx.defer_clear_item_update(in_idx);
                ctx.player.cpl.spell[i] = in_idx as i32;
                ctx.player.cpl.active[i] = current_active_frac as i8;
                ctx.player.cpl.spell_type[i] = current_spell_type;
            } else {
                ctx.player.cpl.spell[i] = 0;
                ctx.player.cpl.active[i] = 0;
                ctx.player.cpl.spell_type[i] = 0;
            }

            ctx.xsend(&buf, 13);
        }
    }

    // citem (cursor item)
    let in_idx = ch.citem as usize;
    let cpl_citem = ctx.player.cpl.citem;

    // Check if changed OR if IF_UPDATE is set (but not for building mode or gold amounts)
    let needs_update = if in_idx != 0 && (in_idx & 0x80000000) == 0 {
        (cpl_citem != in_idx as i32)
            || ((items[in_idx].flags & core::constants::ItemFlags::IF_UPDATE.bits()) != 0)
    } else {
        cpl_citem != in_idx as i32
    };

    if in_idx != 0 && (in_idx & 0x80000000) == 0 && cpl_citem != in_idx as i32 {
        ctx.deferred.acquired_item_temps.push(items[in_idx].temp);
    }

    if needs_update {
        let mut buf: [u8; 5] = [0; 5];
        buf[0] = ServerCommandType::SetCharObj as u8;

        if (in_idx & 0x80000000) != 0 {
            // Gold amount - use special sprites based on amount
            let amount = in_idx & 0x7fffffff;
            let tier = if amount > 999999 {
                6
            } else if amount > 99999 {
                5
            } else if amount > 9999 {
                4
            } else if amount > 999 {
                3
            } else if amount > 99 {
                2
            } else if amount > 9 {
                1
            } else {
                0
            };
            let sprite = core::constants::MONEY_CURSOR_SPRITES[tier];
            buf[1] = (sprite & 0xff) as u8;
            buf[2] = ((sprite >> 8) & 0xff) as u8;
            buf[3] = 0;
            buf[4] = 0;
        } else if in_idx != 0 {
            // Normal item
            {
                let it = &items[in_idx];
                let sprite = if it.active != 0 {
                    it.sprite[1]
                } else {
                    it.sprite[0]
                };
                let mut placement = it.placement;
                // Advertise talent-granted off-hand weapons as shield-capable
                // so the client doesn't grey out the off-hand slot.
                if crate::state::player_actions::off_hand_accepts(ch, it) {
                    placement |= core::constants::PL_SHIELD;
                }
                let placement = placement as i16;
                buf[1] = (sprite & 0xff) as u8;
                buf[2] = ((sprite >> 8) & 0xff) as u8;
                buf[3] = (placement & 0xff) as u8;
                buf[4] = ((placement >> 8) & 0xff) as u8;
            }
            // Clear IF_UPDATE flag (applied on the tick thread)
            ctx.defer_clear_item_update(in_idx);
        } else {
            // Empty cursor
            buf[1] = 0;
            buf[2] = 0;
            buf[3] = 0;
            buf[4] = 0;
        }

        ctx.xsend(&buf, 5);
        ctx.player.cpl.citem = in_idx as i32;
    }

    let count = if in_idx != 0 && (in_idx & 0x80000000) == 0 {
        match items[in_idx].stack_count() {
            1 => 0,
            n => n.min(u32::from(u16::MAX)) as u16,
        }
    } else {
        0
    };
    if count != ctx.player.cpl.citem_count {
        ctx.xsend(
            &encode_item_count(ItemCountArea::Cursor, 0, u32::from(count)),
            ITEM_COUNT_PACKET_LEN,
        );
        ctx.player.cpl.citem_count = count;
    }
}

/// Quantizes a spell item's remaining time into the `0..=16` fill sent in
/// `SetCharSpell`.
///
/// Rounds up so the fill only reaches 0 once the item has expired. The client
/// hides slots with a 0 fill, so flooring made every effect and cooldown
/// indicator vanish up to 1/16 of its duration before it actually ended.
///
/// # Arguments
///
/// * `active` - Remaining ticks on the spell item.
/// * `duration` - Total ticks the spell item was created with.
///
/// # Returns
///
/// * The remaining fraction in sixteenths, rounded up.
fn spell_active_frac(active: u32, duration: u32) -> i16 {
    (active * 16).div_ceil(duration.max(1)) as i16
}

/// Send HP change to player
fn plr_change_hp(ctx: &mut PlayerUpdateCtx) {
    let current_hp = (ctx.world.characters[ctx.cn].a_hp + 500) / 1000;
    let player_hp = ctx.player.cpl.a_hp;

    if current_hp != player_hp {
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetCharAHP as u8;
        buf[1] = current_hp as u8;
        buf[2] = (current_hp >> 8) as u8;

        ctx.xsend(&buf, 3);
        ctx.player.cpl.a_hp = current_hp;
    }
}

/// Send endurance change to player
fn plr_change_end(ctx: &mut PlayerUpdateCtx) {
    let current_end = (ctx.world.characters[ctx.cn].a_end + 500) / 1000;
    let player_end = ctx.player.cpl.a_end;

    if current_end != player_end {
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetCharAEnd as u8;
        buf[1] = current_end as u8;
        buf[2] = (current_end >> 8) as u8;

        ctx.xsend(&buf, 3);
        ctx.player.cpl.a_end = current_end;
    }
}

/// Send mana change to player
fn plr_change_mana(ctx: &mut PlayerUpdateCtx) {
    let current_mana = (ctx.world.characters[ctx.cn].a_mana + 500) / 1000;
    let player_mana = ctx.player.cpl.a_mana;

    if current_mana != player_mana {
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetCharAMana as u8;
        buf[1] = current_mana as u8;
        buf[2] = (current_mana >> 8) as u8;

        ctx.xsend(&buf, 3);
        ctx.player.cpl.a_mana = current_mana;
    }
}

/// Send direction change to player
fn plr_change_dir(ctx: &mut PlayerUpdateCtx) {
    let current_dir = ctx.world.characters[ctx.cn].dir;
    let player_dir = ctx.player.cpl.dir;

    if i32::from(current_dir) != player_dir {
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetCharDir as u8;
        buf[1] = current_dir;

        ctx.xsend(&buf, 2);
        ctx.player.cpl.dir = i32::from(current_dir);
    }
}

/// Send points/kindred change to player
fn plr_change_points(ctx: &mut PlayerUpdateCtx) {
    let ch = &ctx.world.characters[ctx.cn];
    let points = ch.points;
    let points_tot = ch.points_tot;
    let kindred = ch.kindred;
    let cpl_points = ctx.player.cpl.points;
    let cpl_points_tot = ctx.player.cpl.points_tot;
    let cpl_kindred = ctx.player.cpl.kindred;

    if points != cpl_points || points_tot != cpl_points_tot || kindred != cpl_kindred {
        let mut buf: [u8; 13] = [0; 13];
        buf[0] = ServerCommandType::SetCharPts as u8;
        buf[1..5].copy_from_slice(&points.to_le_bytes());
        buf[5..9].copy_from_slice(&points_tot.to_le_bytes());
        buf[9..13].copy_from_slice(&kindred.to_le_bytes());

        ctx.xsend(&buf, 13);

        ctx.player.cpl.points = points;
        ctx.player.cpl.points_tot = points_tot;
        ctx.player.cpl.kindred = kindred;
    }
}

/// Send gold/armor/weapon change to player
fn plr_change_gold(ctx: &mut PlayerUpdateCtx) {
    let ch = &ctx.world.characters[ctx.cn];
    let gold = ch.gold;
    let armor = ch.armor;
    let weapon = ch.weapon;
    let cpl_gold = ctx.player.cpl.gold;
    let cpl_armor = ctx.player.cpl.armor;
    let cpl_weapon = ctx.player.cpl.weapon;

    if gold != cpl_gold || i32::from(armor) != cpl_armor || i32::from(weapon) != cpl_weapon {
        let armor32: i32 = i32::from(armor);
        let weapon32: i32 = i32::from(weapon);

        let mut buf: [u8; 13] = [0; 13];
        buf[0] = ServerCommandType::SetCharGold as u8;
        buf[1..5].copy_from_slice(&gold.to_le_bytes());
        buf[5..9].copy_from_slice(&armor32.to_le_bytes());
        buf[9..13].copy_from_slice(&weapon32.to_le_bytes());

        ctx.xsend(&buf, 13);

        ctx.player.cpl.gold = gold;
        ctx.player.cpl.armor = i32::from(armor);
        ctx.player.cpl.weapon = i32::from(weapon);
    }
}

/// Send server load info to gods every 32 ticks
fn plr_change_load(ctx: &mut PlayerUpdateCtx, ticker: i32) {
    let is_god = (ctx.world.characters[ctx.cn].flags & CharacterFlags::God.bits()) != 0;

    if is_god && (ticker & 31) == 0 {
        let load = ctx.world.globals.load as u32;
        let mut buf: [u8; 5] = [0; 5];
        buf[0] = ServerCommandType::Load as u8;
        buf[1..5].copy_from_slice(&load.to_le_bytes());
        ctx.xsend(&buf, 5);
    }
}

/// Send target change to player
fn plr_change_target(ctx: &mut PlayerUpdateCtx) {
    let ch = &ctx.world.characters[ctx.cn];
    let (attack_cn, goto_x, goto_y, misc_action, misc_target1, misc_target2) = (
        ch.attack_cn,
        ch.goto_x,
        ch.goto_y,
        ch.misc_action,
        ch.misc_target1,
        ch.misc_target2,
    );

    let (
        cpl_attack_cn,
        cpl_goto_x,
        cpl_goto_y,
        cpl_misc_action,
        cpl_misc_target1,
        cpl_misc_target2,
    ) = (
        ctx.player.cpl.attack_cn,
        ctx.player.cpl.goto_x,
        ctx.player.cpl.goto_y,
        ctx.player.cpl.misc_action,
        ctx.player.cpl.misc_target1,
        ctx.player.cpl.misc_target2,
    );

    if i32::from(attack_cn) != cpl_attack_cn
        || i32::from(goto_x) != cpl_goto_x
        || i32::from(goto_y) != cpl_goto_y
        || i32::from(misc_action) != cpl_misc_action
        || i32::from(misc_target1) != cpl_misc_target1
        || i32::from(misc_target2) != cpl_misc_target2
    {
        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::SetTarget as u8;

        // attack_cn (2 bytes)
        buf[1] = attack_cn as u8;
        buf[2] = (attack_cn >> 8) as u8;

        // goto_x (2 bytes)
        buf[3] = goto_x as u8;
        buf[4] = (goto_x >> 8) as u8;

        // goto_y (2 bytes)
        buf[5] = goto_y as u8;
        buf[6] = (goto_y >> 8) as u8;

        // misc_action (2 bytes)
        buf[7] = misc_action as u8;
        buf[8] = (misc_action >> 8) as u8;

        // misc_target1 (2 bytes)
        buf[9] = misc_target1 as u8;
        buf[10] = (misc_target1 >> 8) as u8;

        // misc_target2 (2 bytes)
        buf[11] = misc_target2 as u8;
        buf[12] = (misc_target2 >> 8) as u8;

        ctx.xsend(&buf, 13);

        ctx.player.cpl.attack_cn = i32::from(attack_cn);
        ctx.player.cpl.goto_x = i32::from(goto_x);
        ctx.player.cpl.goto_y = i32::from(goto_y);
        ctx.player.cpl.misc_action = i32::from(misc_action);
        ctx.player.cpl.misc_target1 = i32::from(misc_target1);
        ctx.player.cpl.misc_target2 = i32::from(misc_target2);

        log::debug!("plr_change_target: misc_action={}", misc_action);
    }
}

/// Port of `plr_tick` from `svr_tick.cpp`
/// Handles player tick processing (lag detection and stoning)
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `players` - Network player slots.
/// * `nr` - Numeric identifier used by this function.
pub fn plr_tick(
    characters: &mut [core::types::Character],
    players: &mut [crate::server::ServerPlayer],
    nr: usize,
) {
    // Increment local tick counter
    players[nr].ltick = players[nr].ltick.wrapping_add(1);

    let (state, cn) = (players[nr].state, players[nr].usnr);

    if state != core::constants::ST_NORMAL {
        return;
    }

    if cn == 0 {
        return;
    }

    // Check lag-based stoning conditions
    let (data_19, flags) = (characters[cn].data[19], characters[cn].flags);

    let is_player = (flags & CharacterFlags::Player.bits()) != 0;
    let is_stoned = (flags & CharacterFlags::Stoned.bits()) != 0;

    if data_19 == 0 || !is_player {
        return;
    }

    let (ltick, rtick) = (players[nr].ltick, players[nr].rtick);

    // Check if player should be stoned due to lag
    if ltick > rtick.wrapping_add(data_19 as u32) && !is_stoned {
        let name = characters[cn].get_name().to_owned();
        log::info!(
            "Character '{}' turned to stone due to lag ({:.2}s)",
            name,
            f64::from(ltick.wrapping_sub(rtick)) / f64::from(TICKS)
        );
        characters[cn].flags |= CharacterFlags::Stoned.bits();
        stone_gc(characters, cn, true);
    }
    // Check if player should be unstoned (lag gone)
    else if ltick
        < rtick
            .wrapping_add(data_19 as u32)
            .wrapping_sub(TICKS as u32)
        && is_stoned
    {
        let name = characters[cn].get_name().to_owned();
        log::info!("Character '{}' unstoned, lag is gone", name);
        characters[cn].flags &= !CharacterFlags::Stoned.bits();
        stone_gc(characters, cn, false);
    }
}

/// Port of `stone_gc` from `svr_tick.cpp`
/// Handles stoning/unstoning of linked characters (e.g., usurped characters)
///
/// # Arguments
///
/// * `characters` - Character table.
fn stone_gc(characters: &mut [core::types::Character], cn: usize, mode: bool) {
    let is_player = (characters[cn].flags & CharacterFlags::Player.bits()) != 0;
    let co = characters[cn].data[64] as usize;

    if !is_player {
        return;
    }

    if co == 0 {
        return;
    }

    // Check if co is a valid active character
    let is_valid = co < core::constants::MAXCHARS
        && characters[co].used == core::constants::USE_ACTIVE
        && characters[co].data[63] == cn as i32;

    if !is_valid {
        return;
    }

    if mode {
        characters[co].flags |= CharacterFlags::Stoned.bits();
    } else {
        characters[co].flags &= !CharacterFlags::Stoned.bits();
    }
}

/// Port of `plr_idle` from `svr_tick.cpp`
/// Handles idle timeout checking for players
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `nr` - Numeric identifier used by this function.
pub fn plr_idle(gs: &mut GameState, nr: usize) {
    let ticker = gs.globals.ticker as u32;
    let (lasttick, lasttick2, state, usnr) = (
        gs.players[nr].lasttick,
        gs.players[nr].lasttick2,
        gs.players[nr].state,
        gs.players[nr].usnr,
    );

    // Check protocol level idle (60 seconds)
    if ticker.wrapping_sub(lasttick) > (core::constants::TICKS * 60) as u32 {
        log::info!("Player {} idle too long (protocol level)", nr);
        plr_logout(gs, usnr, nr, LogoutReason::IdleTooLong);
    }

    if state == core::constants::ST_EXIT {
        return;
    }

    // Check player level idle (15 minutes)
    if ticker.wrapping_sub(lasttick2) > (core::constants::TICKS * 60 * 15) as u32 {
        log::info!("Player {} idle too long (player level)", nr);
        plr_logout(gs, usnr, nr, LogoutReason::IdleTooLong);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    use crate::{
        test_helpers::{add_test_player, with_test_gs},
        tls::GameStream,
    };
    use core::{
        client_commands::ClientCommandType,
        constants::{
            CharacterFlags, ItemFlags, MAX_SPEEDTAB_SPEED_INDEX, ST_CONNECT, ST_EXIT, ST_NORMAL,
            USE_ACTIVE,
        },
        string_operations::write_ascii_into_fixed,
        types::Map,
    };

    #[test]
    fn spell_active_frac_reaches_zero_only_when_expired() {
        let duration = core::constants::TICKS as u32 * 60;
        assert_eq!(spell_active_frac(duration, duration), 16);
        // Previously floored to 0 here, hiding the last ~3.75 s of a 60 s cooldown.
        assert_eq!(spell_active_frac(duration / 16 - 1, duration), 1);
        assert_eq!(spell_active_frac(1, duration), 1);
        assert_eq!(spell_active_frac(0, duration), 0);
        assert_eq!(spell_active_frac(0, 0), 0);
    }

    fn attach_test_socket(gs: &mut GameState, nr: usize) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("listener addr");
        let client = TcpStream::connect(addr).expect("connect client");
        let (server, _) = listener.accept().expect("accept client");
        drop(client);
        gs.players[nr].sock = Some(GameStream::Plain(server));
    }

    fn reset_tbuf(gs: &mut GameState, nr: usize) {
        crate::test_helpers::clear_sent(gs, nr);
        gs.players[nr].tbuf.fill(0);
    }

    fn change_stats(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_change_stats);
    }

    fn map_index(x: i16, y: i16) -> usize {
        x as usize + y as usize * core::constants::SERVER_MAPX as usize
    }

    fn setup_existing_character(gs: &mut GameState, cn: usize, player: i32, used: u8, name: &str) {
        gs.characters[cn] = core::types::Character::default();
        gs.characters[cn].used = used;
        gs.characters[cn].player = player;
        gs.characters[cn].x = 10;
        gs.characters[cn].y = 10;
        gs.characters[cn].tox = 10;
        gs.characters[cn].toy = 10;
        gs.characters[cn].frx = 10;
        gs.characters[cn].fry = 10;
        gs.characters[cn].tavern_x = 10;
        gs.characters[cn].tavern_y = 10;
        write_ascii_into_fixed(&mut gs.characters[cn].name, name);
        write_ascii_into_fixed(&mut gs.characters[cn].reference, name);
        gs.map[map_index(10, 10)].ch = cn as u32;
    }

    fn active_tick_for_speed(speed: usize) -> usize {
        SPEEDTAB[speed]
            .iter()
            .position(|value| *value != 0)
            .expect("speed has active tick")
    }

    #[test]
    fn speedo_clamps_speed_and_uses_cycle_index() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let ctick = 3usize;
            gs.characters[cn].speed = (MAX_SPEEDTAB_SPEED_INDEX + 20) as i16;
            gs.globals.ticker = (core::constants::CTICK_CYCLE_LEN + ctick) as i32;

            assert_eq!(
                speedo(&gs.characters, &gs.globals, cn),
                i32::from(SPEEDTAB[MAX_SPEEDTAB_SPEED_INDEX][ctick])
            );
        });
    }

    #[test]
    fn player_driver_med_respects_cooldown_and_runs_follow_driver_when_due() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let leader = 2usize;
            setup_existing_character(gs, leader, 0, USE_ACTIVE, "Leader");
            gs.characters[leader].tox = 10;
            gs.characters[leader].toy = 10;
            gs.characters[leader].dir = core::constants::DX_UP;

            gs.characters[cn].temp = core::constants::CT_COMPANION as u16;
            gs.characters[cn].data[63] = leader as i32;
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 12;
            gs.characters[cn].tox = 10;
            gs.characters[cn].toy = 12;
            gs.characters[cn].dir = core::constants::DX_UP;
            gs.map[map_index(10, 12)].ch = cn as u32;
            gs.characters[cn].data[10] = leader as i32;
            gs.characters[cn].data[12] = 1;
            gs.characters[cn].misc_action = 777;
            gs.globals.ticker = TICKS * 15;

            player_driver_med(
                &gs.map,
                &gs.items,
                &mut gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                cn,
            );
            assert_eq!(gs.characters[cn].misc_action, 777);

            gs.characters[cn].data[12] = 0;
            player_driver_med(
                &gs.map,
                &gs.items,
                &mut gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                cn,
            );
            assert_eq!(
                gs.characters[cn].misc_action,
                core::constants::DR_IDLE as u16
            );
        });
    }

    #[test]
    fn plr_act_short_circuits_and_resets_unknown_status() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let active_tick = active_tick_for_speed(10);
            gs.characters[cn].speed = 10;
            gs.characters[cn].status = 23;
            gs.characters[cn].stunned = 1;
            gs.map[map_index(10, 10)].ch = cn as u32;
            gs.globals.ticker = active_tick as i32;
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].status, 23);
            assert_eq!(gs.characters[cn].y, 10);

            gs.characters[cn].stunned = 0;
            gs.characters[cn].flags |= CharacterFlags::Stoned.bits();
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].status, 23);
            assert_eq!(gs.characters[cn].y, 10);

            gs.characters[cn].flags &= !CharacterFlags::Stoned.bits();
            gs.characters[cn].status = 255;
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].status, 0);
        });
    }

    #[test]
    fn plr_act_advances_and_executes_move_turn_and_misc_branches() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let active_tick = active_tick_for_speed(10);
            gs.characters[cn].speed = 10;
            gs.globals.ticker = active_tick as i32;

            gs.characters[cn].status = 16;
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].status, 17);

            gs.characters[cn].status = 23;
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;
            gs.characters[cn].tox = 10;
            gs.characters[cn].toy = 10;
            gs.map[map_index(10, 10)].ch = cn as u32;
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].y, 9);
            assert_ne!(gs.characters[cn].status, 23);

            gs.characters[cn].status = 135;
            gs.characters[cn].dir = core::constants::DX_DOWN;
            plr_act(gs, cn);
            assert_eq!(gs.characters[cn].dir, core::constants::DX_UP);
            assert_ne!(gs.characters[cn].status, 135);

            gs.characters[cn].status = 167;
            gs.characters[cn].status2 = 255;
            gs.characters[cn].cerrno = 0;
            plr_act(gs, cn);
            assert_ne!(gs.characters[cn].status, 167);
            assert_eq!(gs.characters[cn].cerrno, core::constants::ERR_FAILED as u16);
        });
    }

    #[test]
    fn plr_state_handles_timeouts_and_cap_transitions() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].state = ST_EXIT;
            gs.players[nr].lasttick = 0;
            gs.globals.ticker = TICKS * 16;

            plr_state(gs, nr);
            assert!(gs.players[nr].sock.is_none());
        });

        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].state = ST_CONNECT;
            gs.players[nr].lasttick = 0;
            gs.globals.ticker = TICKS * 61;

            plr_state(gs, nr);
            assert_eq!(gs.players[nr].state, ST_EXIT);
        });

        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].state = ST_CONNECT;
            gs.players[nr].lasttick = 0;
            gs.globals.ticker = TICKS * 5;
            plr_state(gs, nr);
            assert!(gs.players[nr].sock.is_some());

            gs.globals.ticker = TICKS * 6;
            plr_state(gs, nr);
            assert!(gs.players[nr].sock.is_none());
        });

        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].state = ST_CONNECT;
            gs.players[nr].inbuf[0] = ClientCommandType::CmdLook as u8;
            crate::player::plr_cmd(gs, nr);
            assert!(gs.players[nr].sock.is_none());
        });
    }

    #[test]
    fn plr_change_stats_updates_client_mirrors_and_clears_update_flags() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            write_ascii_into_fixed(&mut gs.characters[cn].name, "TickTester");
            gs.characters[cn].temp = 42;
            gs.characters[cn].mode = 2;
            gs.characters[cn].attrib[0] = [1, 2, 3, 4, 5, 6];
            gs.characters[cn].hp = [10, 11, 12, 13, 14, 15];
            gs.characters[cn].end = [20, 21, 22, 23, 24, 25];
            gs.characters[cn].mana = [30, 31, 32, 33, 34, 35];
            gs.characters[cn].skill[3] = [7, 8, 9, 10, 11, 12];

            gs.characters[cn].item[0] = 10;
            gs.items[10].used = USE_ACTIVE;
            gs.items[10].active = 0;
            gs.items[10].sprite[0] = 77;
            gs.items[10].placement = 5;
            gs.items[10].flags = ItemFlags::IF_UPDATE.bits();

            gs.characters[cn].worn[0] = 11;
            gs.items[11].used = USE_ACTIVE;
            gs.items[11].active = 1;
            gs.items[11].sprite[1] = 88;
            gs.items[11].placement = 6;
            gs.items[11].flags = ItemFlags::IF_UPDATE.bits();

            gs.characters[cn].spell[0] = 12;
            gs.items[12].used = USE_ACTIVE;
            gs.items[12].sprite[1] = 99;
            gs.items[12].active = 8;
            gs.items[12].duration = 16;
            gs.items[12].flags = ItemFlags::IF_UPDATE.bits();

            gs.characters[cn].citem = 13;
            gs.items[13].used = USE_ACTIVE;
            gs.items[13].active = 0;
            gs.items[13].sprite[0] = 111;
            gs.items[13].placement = 7;
            gs.items[13].flags = ItemFlags::IF_UPDATE.bits();

            change_stats(gs, nr);

            assert_eq!(
                gs.players[nr].tbuf[0],
                ServerCommandType::SetCharName1 as u8
            );
            assert!(gs.players[nr].tptr > 0);
            assert_eq!(gs.players[nr].cpl.name, gs.characters[cn].name);
            assert_eq!(gs.players[nr].cpl.mode, 2);
            assert_eq!(gs.players[nr].cpl.attrib[0], [1, 2, 3, 4, 5, 6]);
            assert_eq!(gs.players[nr].cpl.hp, gs.characters[cn].hp);
            assert_eq!(gs.players[nr].cpl.end, gs.characters[cn].end);
            assert_eq!(gs.players[nr].cpl.mana, gs.characters[cn].mana);
            assert_eq!(gs.players[nr].cpl.skill[3], gs.characters[cn].skill[3]);
            assert_eq!(gs.players[nr].cpl.item[0], 10);
            assert_eq!(gs.players[nr].cpl.worn[0], 11);
            assert_eq!(gs.players[nr].cpl.spell[0], 12);
            assert_eq!(gs.players[nr].cpl.active[0], 8);
            assert_eq!(gs.players[nr].cpl.citem, 13);
            assert_ne!(gs.items[10].flags & ItemFlags::IF_UPDATE.bits(), 0);
            assert_eq!(gs.items[11].flags & ItemFlags::IF_UPDATE.bits(), 0);
            assert_eq!(gs.items[12].flags & ItemFlags::IF_UPDATE.bits(), 0);
            assert_eq!(gs.items[13].flags & ItemFlags::IF_UPDATE.bits(), 0);
        });
    }

    #[test]
    fn plr_change_stats_handles_inventory_and_gold_cursor_encodings() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].cpl.name = gs.characters[cn].name;

            gs.characters[cn].item[0] = 10;
            gs.items[10].used = USE_ACTIVE;
            gs.items[10].sprite[0] = 77;
            gs.items[10].placement = 5;
            gs.items[10].flags = ItemFlags::IF_UPDATE.bits();
            change_stats(gs, nr);
            assert_eq!(gs.players[nr].cpl.item[0], gs.characters[cn].item[0] as i32);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetCharItem as u8);
            assert_eq!(
                i16::from_le_bytes([gs.players[nr].tbuf[5], gs.players[nr].tbuf[6]]),
                77
            );
            assert_eq!(
                i16::from_le_bytes([gs.players[nr].tbuf[7], gs.players[nr].tbuf[8]]),
                5
            );

            reset_tbuf(gs, nr);
            gs.characters[cn].item[0] = 0;
            gs.players[nr].cpl.item[0] = 0;
            gs.players[nr].cpl.citem = 0;
            gs.characters[cn].citem = 0x80000064u32;
            change_stats(gs, nr);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetCharObj as u8);
            assert_eq!(gs.players[nr].tbuf[1], 39);
        });
    }

    #[test]
    fn plr_change_stats_sends_stack_counts_only_on_change() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].cpl.name = gs.characters[cn].name;

            gs.items[10].used = USE_ACTIVE;
            gs.items[10].set_stack_count(5);
            gs.characters[cn].item[3] = 10;
            change_stats(gs, nr);
            let tbuf = &gs.players[nr].tbuf;
            assert_eq!(tbuf[0], ServerCommandType::SetCharItem as u8);
            assert_eq!(
                tbuf[9..14],
                encode_item_count(ItemCountArea::Inventory, 3, 5)
            );

            reset_tbuf(gs, nr);
            change_stats(gs, nr);
            assert_eq!(gs.players[nr].tptr, 0);

            gs.items[10].set_stack_count(1);
            change_stats(gs, nr);
            assert_eq!(
                gs.players[nr].tbuf[..5],
                encode_item_count(ItemCountArea::Inventory, 3, 0)
            );

            reset_tbuf(gs, nr);
            gs.characters[cn].item[3] = 0;
            gs.players[nr].cpl.item[3] = 0;
            gs.items[10].set_stack_count(7);
            gs.characters[cn].citem = 10;
            change_stats(gs, nr);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetCharObj as u8);
            assert_eq!(
                gs.players[nr].tbuf[5..10],
                encode_item_count(ItemCountArea::Cursor, 0, 7)
            );
        });
    }

    #[test]
    fn newly_held_quest_item_sets_item_obtained_bit() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].cpl.name = gs.characters[cn].name;
            let obtained = crate::quest_completion::QUEST_ITEM_OBTAINED_IDX;

            // Gold in hand is not an item.
            gs.characters[cn].citem = 0x8000_0064;
            change_stats(gs, nr);
            assert_eq!(gs.characters[cn].future3[obtained], 0);

            gs.items[20].used = USE_ACTIVE;
            gs.items[20].temp = 105;
            gs.characters[cn].citem = 20;
            change_stats(gs, nr);
            assert_eq!(gs.characters[cn].future3[obtained], 1 << 1);
        });
    }

    #[test]
    fn scalar_change_helpers_emit_expected_packets() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            gs.characters[cn].a_hp = 2500;
            update::with_player_ctx(gs, nr, plr_change_hp);
            assert_eq!(
                gs.players[nr].tbuf[..3],
                [ServerCommandType::SetCharAHP as u8, 3, 0]
            );
            assert_eq!(gs.players[nr].cpl.a_hp, 3);

            reset_tbuf(gs, nr);
            gs.characters[cn].a_end = 3500;
            update::with_player_ctx(gs, nr, plr_change_end);
            assert_eq!(
                gs.players[nr].tbuf[..3],
                [ServerCommandType::SetCharAEnd as u8, 4, 0]
            );
            assert_eq!(gs.players[nr].cpl.a_end, 4);

            reset_tbuf(gs, nr);
            gs.characters[cn].a_mana = 4500;
            update::with_player_ctx(gs, nr, plr_change_mana);
            assert_eq!(
                gs.players[nr].tbuf[..3],
                [ServerCommandType::SetCharAMana as u8, 5, 0]
            );
            assert_eq!(gs.players[nr].cpl.a_mana, 5);

            reset_tbuf(gs, nr);
            gs.characters[cn].dir = core::constants::DX_LEFT;
            update::with_player_ctx(gs, nr, plr_change_dir);
            assert_eq!(
                gs.players[nr].tbuf[..2],
                [
                    ServerCommandType::SetCharDir as u8,
                    core::constants::DX_LEFT
                ]
            );
            assert_eq!(gs.players[nr].cpl.dir, i32::from(core::constants::DX_LEFT));

            reset_tbuf(gs, nr);
            gs.characters[cn].points = 5;
            gs.characters[cn].points_tot = 10;
            gs.characters[cn].kindred = 15;
            update::with_player_ctx(gs, nr, plr_change_points);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetCharPts as u8);
            assert_eq!(gs.players[nr].cpl.points, 5);
            assert_eq!(gs.players[nr].cpl.points_tot, 10);
            assert_eq!(gs.players[nr].cpl.kindred, 15);

            reset_tbuf(gs, nr);
            gs.characters[cn].gold = 1234;
            gs.characters[cn].armor = 9;
            gs.characters[cn].weapon = 11;
            update::with_player_ctx(gs, nr, plr_change_gold);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetCharGold as u8);
            assert_eq!(gs.players[nr].cpl.gold, 1234);
            assert_eq!(gs.players[nr].cpl.armor, 9);
            assert_eq!(gs.players[nr].cpl.weapon, 11);
        });
    }

    #[test]
    fn plr_change_load_and_target_emit_expected_packets() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].flags |= CharacterFlags::God.bits();
            gs.globals.load = 77;

            update::with_player_ctx(gs, nr, |ctx| plr_change_load(ctx, 32));
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::Load as u8);
            assert_eq!(
                u32::from_le_bytes(gs.players[nr].tbuf[1..5].try_into().unwrap()),
                77
            );

            reset_tbuf(gs, nr);
            gs.characters[cn].attack_cn = 2;
            gs.characters[cn].goto_x = 11;
            gs.characters[cn].goto_y = 12;
            gs.characters[cn].misc_action = 13;
            gs.characters[cn].misc_target1 = 14;
            gs.characters[cn].misc_target2 = 15;
            update::with_player_ctx(gs, nr, plr_change_target);
            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetTarget as u8);
            assert_eq!(gs.players[nr].cpl.attack_cn, 2);
            assert_eq!(gs.players[nr].cpl.goto_x, 11);
            assert_eq!(gs.players[nr].cpl.goto_y, 12);
            assert_eq!(gs.players[nr].cpl.misc_action, 13);
            assert_eq!(gs.players[nr].cpl.misc_target1, 14);
            assert_eq!(gs.players[nr].cpl.misc_target2, 15);
        });
    }

    #[test]
    fn plr_change_validates_character_and_runs_update_cycle() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].usnr = core::constants::MAXCHARS;

            plr_change(gs, nr);
            assert_eq!(gs.players[nr].tptr, 0);
        });

        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            write_ascii_into_fixed(&mut gs.characters[cn].name, "CycleName");
            gs.characters[cn].flags |= CharacterFlags::Update.bits();
            gs.characters[cn].mode = 1;
            gs.characters[cn].a_hp = 2500;
            gs.characters[cn].dir = core::constants::DX_RIGHT;
            gs.characters[cn].attack_cn = 3;
            gs.characters[cn].goto_x = 14;
            gs.characters[cn].goto_y = 15;
            gs.players[nr].cpl.x = i32::from(gs.characters[cn].x);
            gs.players[nr].cpl.y = i32::from(gs.characters[cn].y);
            gs.players[nr].smap = gs.players[nr].cmap;
            gs.players[nr].xmap.fill(Map::default());
            let tile = map_index(gs.characters[cn].x, gs.characters[cn].y);
            gs.map[tile] = gs.players[nr].xmap[0];

            plr_change(gs, nr);

            assert!(gs.players[nr].tptr > 0);
            assert_eq!(gs.players[nr].cpl.name, gs.characters[cn].name);
            assert_eq!(gs.players[nr].cpl.a_hp, 3);
            assert_eq!(gs.players[nr].cpl.dir, i32::from(core::constants::DX_RIGHT));
            assert_eq!(gs.players[nr].cpl.attack_cn, 3);
            assert_eq!(gs.players[nr].cpl.goto_x, 14);
            assert_eq!(gs.players[nr].cpl.goto_y, 15);
        });
    }

    #[test]
    fn plr_tick_and_stone_gc_stone_and_unstone_linked_characters() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let co = 2usize;
            setup_existing_character(gs, co, 0, USE_ACTIVE, "Follower");
            gs.characters[co].data[63] = cn as i32;
            gs.characters[cn].data[64] = co as i32;
            gs.players[nr].state = ST_NORMAL;
            gs.players[nr].usnr = cn;
            gs.players[nr].ltick = 20;
            gs.players[nr].rtick = 0;
            gs.characters[cn].data[19] = 5;

            plr_tick(&mut gs.characters, &mut gs.players, nr);

            assert_ne!(gs.characters[cn].flags & CharacterFlags::Stoned.bits(), 0);
            assert_ne!(gs.characters[co].flags & CharacterFlags::Stoned.bits(), 0);

            gs.characters[cn].flags |= CharacterFlags::Stoned.bits();
            gs.characters[co].flags |= CharacterFlags::Stoned.bits();
            gs.players[nr].ltick = 0;
            gs.players[nr].rtick = 100;
            gs.characters[cn].data[19] = 100;

            plr_tick(&mut gs.characters, &mut gs.players, nr);

            assert_eq!(gs.characters[cn].flags & CharacterFlags::Stoned.bits(), 0);
            assert_eq!(gs.characters[co].flags & CharacterFlags::Stoned.bits(), 0);
        });

        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let co = 2usize;
            setup_existing_character(gs, co, 0, USE_ACTIVE, "Follower");
            gs.characters[co].data[63] = 999;
            gs.characters[cn].data[64] = co as i32;

            stone_gc(&mut gs.characters, cn, true);
            assert_eq!(gs.characters[co].flags & CharacterFlags::Stoned.bits(), 0);
        });
    }

    #[test]
    fn plr_idle_logs_out_for_protocol_and_player_level_timeouts() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.globals.ticker = TICKS * 61;
            gs.players[nr].lasttick = 0;
            gs.players[nr].lasttick2 = 0;

            plr_idle(gs, nr);
            assert_eq!(gs.players[nr].state, ST_EXIT);
            assert_eq!(gs.characters[cn].player, 0);
        });

        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].state = ST_NORMAL;
            gs.players[nr].lasttick = gs.globals.ticker as u32;
            gs.players[nr].lasttick2 = 0;
            gs.globals.ticker = TICKS * 60 * 16;

            plr_idle(gs, nr);
            assert_eq!(gs.players[nr].state, ST_EXIT);
        });
    }
}
