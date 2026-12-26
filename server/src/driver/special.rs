use crate::dialogue::{Gate, Line, gate_satisfied, tell, tell_line};
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::state::logging::{do_character_log, do_sayx};
use crate::state::visibility::do_char_can_see;
use crate::{driver, player};
use core::types::Character;
use core::{constants::*, skills, traits::Class};
use std::sync::LazyLock;

struct Seen {
    co: usize,
    dist: i32,
    is_friend: bool,
    stun: i32,
    help: i32,
}

///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `globals` - Global server state.
/// * `cn` - Character index used by this function.
///
/// # Returns
///
/// * `true` when `npc_stunrun_high` succeeds or the condition is met, otherwise `false`.
pub fn npc_stunrun_high(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    globals: &core::types::Global,
    cn: usize,
) -> bool {
    let mut seen: [Seen; 30] = [const {
        Seen {
            co: 0,
            dist: 0,
            is_friend: false,
            stun: 0,
            help: 0,
        }
    }; 30];
    let mut maxseen = 0;
    let mut flee = 0;
    let mut help = 0;
    let mut stun = 0;
    let mut up = 0;
    let mut down = 0;
    let mut left = 0;
    let mut right = 0;
    let mut done = false;

    characters[cn].data[92] = TICKS * 60;

    for n in 0..20 {
        let co = characters[cn].data[n] as usize;
        if co != 0 && Character::is_sane_character(co) {
            let co_team = characters[co].data[42];
            let cn_team = characters[cn].data[42];

            if co_team == cn_team {
                seen[maxseen].co = co;
                seen[maxseen].dist = driver::npc_dist(&characters[cn], &characters[co]);
                seen[maxseen].is_friend = true;
                seen[maxseen].stun = 0;
                let low_hp = characters[co].a_hp < (i32::from(characters[co].hp[5]) * 400);
                seen[maxseen].help = if low_hp { 1 } else { 0 };
                help = help.max(seen[maxseen].help);
                maxseen += 1;
            } else {
                seen[maxseen].co = co;
                seen[maxseen].dist = driver::npc_dist(&characters[cn], &characters[co]);
                seen[maxseen].is_friend = false;
                if !driver::npc_is_stunned(&characters[co], items) {
                    let can_stun = i32::from(characters[cn].skill[skills::SK_STUN][5]) * 12
                        > i32::from(characters[co].skill[skills::SK_RESIST][5]) * 10;
                    seen[maxseen].stun = if can_stun { 1 } else { 0 };
                } else {
                    seen[maxseen].stun = 0;
                }
                stun = stun.max(seen[maxseen].stun);
                seen[maxseen].help = 0;
                if seen[maxseen].dist < 6 {
                    flee += 1;
                }
                if seen[maxseen].dist < 4 {
                    flee += 1;
                }
                if seen[maxseen].dist < 2 {
                    flee += 2;
                    if seen[maxseen].stun != 0 {
                        seen[maxseen].stun += 5;
                        stun = stun.max(seen[maxseen].stun);
                    }
                }
                maxseen += 1;
            }
        }
    }

    for n in 30..35 {
        let co = characters[cn].data[n] as usize;
        if co != 0 && Character::is_sane_character(co) {
            for item in seen[..maxseen].iter_mut() {
                if item.co == co {
                    let co_team = characters[co].data[42];
                    let cn_team = characters[cn].data[42];

                    if co_team == cn_team {
                        item.help += 1;
                        help = help.max(item.help);
                    } else {
                        if item.stun != 0 {
                            item.stun += 2;
                        }
                        stun = stun.max(item.stun);
                    }
                    break;
                }
            }
        }
    }

    let co = characters[cn].data[20] as usize;
    if co != 0 && Character::is_sane_character(co) {
        flee += 5;
        let mut m = 0;
        for (i, item) in seen[..maxseen].iter_mut().enumerate() {
            if item.co == co {
                if item.stun != 0 {
                    item.stun += 5;
                } else {
                    flee += 2;
                }
                stun = stun.max(item.stun);
                m = i + 1;
                break;
            }
        }
        if m == 0 {
            seen[maxseen].co = co;
            seen[maxseen].dist = driver::npc_dist(&characters[cn], &characters[co]);
            seen[maxseen].is_friend = false;
            let can_stun = i32::from(characters[cn].skill[skills::SK_STUN][5]) * 12
                > i32::from(characters[co].skill[skills::SK_RESIST][5]) * 10;
            seen[maxseen].stun = if can_stun { 1 } else { 0 };
            if seen[maxseen].stun != 0 {
                seen[maxseen].stun += 5;
            } else {
                flee += 2;
            }
            stun = stun.max(seen[maxseen].stun);
            seen[maxseen].help = 0;
            maxseen += 1;
        }
    }

    let low_mana = characters[cn].a_mana < (i32::from(characters[cn].mana[5]) * 125);
    if low_mana {
        stun -= 3;
        help -= 3;
        flee += 1;
    }

    characters[cn].use_nr = 0;
    characters[cn].skill_nr = 0;
    characters[cn].attack_cn = 0;
    characters[cn].goto_x = 0;
    characters[cn].goto_y = 0;
    characters[cn].misc_action = 0;
    characters[cn].cerrno = 0;

    let low_hp = characters[cn].a_hp < (i32::from(characters[cn].hp[5]) * 666);
    if low_hp {
        flee += 5;
    }

    if !done && low_hp {
        done = driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_HEAL);
    }

    let high_endurance = characters[cn].a_end > 15000;
    characters[cn].mode = if high_endurance { 1 } else { 0 };

    if !done && flee > 1 && flee >= help && flee >= stun {
        characters[cn].mode = if characters[cn].a_end > 15000 { 2 } else { 1 };

        for item in &seen[..maxseen] {
            let tmp = if !item.is_friend {
                if item.dist < 6 { -2000 } else { -1000 }
            } else {
                150
            };

            let co = item.co;
            let (cn_x, cn_y, co_x, co_y) = (
                characters[cn].x,
                characters[cn].y,
                characters[co].x,
                characters[co].y,
            );

            if co_x > cn_x {
                right += tmp / i32::from(co_x - cn_x);
            }
            if co_x < cn_x {
                left += tmp / i32::from(cn_x - co_x);
            }
            if co_y > cn_y {
                down += tmp / i32::from(co_y - cn_y);
            }
            if co_y < cn_y {
                up += tmp / i32::from(cn_y - co_y);
            }
        }

        let (cn_x, cn_y) = (characters[cn].x, characters[cn].y);

        for n in 1..5 {
            if !driver::npc_check_target(map, items, cn_x as usize, (cn_y - n) as usize) {
                up -= 20;
                if !driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y - n) as usize) {
                    up -= 20;
                    if !driver::npc_check_target(
                        map,
                        items,
                        (cn_x - 1) as usize,
                        (cn_y - n) as usize,
                    ) {
                        up -= 10000;
                        break;
                    }
                }
            }
        }

        for n in 1..5 {
            if !driver::npc_check_target(map, items, cn_x as usize, (cn_y + n) as usize) {
                down -= 20;
                if !driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y + n) as usize) {
                    down -= 20;
                    if !driver::npc_check_target(
                        map,
                        items,
                        (cn_x - 1) as usize,
                        (cn_y + n) as usize,
                    ) {
                        down -= 10000;
                        break;
                    }
                }
            }
        }

        for n in 1..5 {
            if !driver::npc_check_target(map, items, (cn_x - n) as usize, cn_y as usize) {
                left -= 20;
                if !driver::npc_check_target(map, items, (cn_x - n) as usize, (cn_y + 1) as usize) {
                    left -= 20;
                    if !driver::npc_check_target(
                        map,
                        items,
                        (cn_x - n) as usize,
                        (cn_y - n) as usize,
                    ) {
                        left -= 10000;
                        break;
                    }
                }
            }
        }

        for n in 1..5 {
            if !driver::npc_check_target(map, items, (cn_x + n) as usize, cn_y as usize) {
                right -= 20;
                if !driver::npc_check_target(map, items, (cn_x + n) as usize, (cn_y + 1) as usize) {
                    right -= 20;
                    if !driver::npc_check_target(
                        map,
                        items,
                        (cn_x + n) as usize,
                        (cn_y - n) as usize,
                    ) {
                        right -= 10000;
                        break;
                    }
                }
            }
        }

        let dir = characters[cn].dir;
        if dir == DX_UP {
            up += 20;
        }
        if dir == DX_DOWN {
            down += 20;
        }
        if dir == DX_LEFT {
            left += 20;
        }
        if dir == DX_RIGHT {
            right += 20;
        }

        if !done && up >= down && up >= left && up >= right {
            if driver::npc_check_target(map, items, cn_x as usize, (cn_y - 1) as usize) {
                characters[cn].goto_x = cn_x as u16;
                characters[cn].goto_y = (cn_y - 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y - 1) as usize)
            {
                characters[cn].goto_x = (cn_x + 1) as u16;
                characters[cn].goto_y = (cn_y - 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x - 1) as usize, (cn_y - 1) as usize)
            {
                characters[cn].goto_x = (cn_x - 1) as u16;
                characters[cn].goto_y = (cn_y - 1) as u16;
                done = true;
            }
        }

        if !done && down >= up && down >= left && down >= right {
            if driver::npc_check_target(map, items, cn_x as usize, (cn_y + 1) as usize) {
                characters[cn].goto_x = cn_x as u16;
                characters[cn].goto_y = (cn_y + 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y + 1) as usize)
            {
                characters[cn].goto_x = (cn_x + 1) as u16;
                characters[cn].goto_y = (cn_y + 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x - 1) as usize, (cn_y + 1) as usize)
            {
                characters[cn].goto_x = (cn_x - 1) as u16;
                characters[cn].goto_y = (cn_y + 1) as u16;
                done = true;
            }
        }

        if !done && left >= up && left >= down && left >= right {
            if driver::npc_check_target(map, items, (cn_x - 1) as usize, cn_y as usize) {
                characters[cn].goto_x = (cn_x - 1) as u16;
                characters[cn].goto_y = cn_y as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x - 1) as usize, (cn_y + 1) as usize)
            {
                characters[cn].goto_x = (cn_x - 1) as u16;
                characters[cn].goto_y = (cn_y + 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x - 1) as usize, (cn_y - 1) as usize)
            {
                characters[cn].goto_x = (cn_x - 1) as u16;
                characters[cn].goto_y = (cn_y - 1) as u16;
                done = true;
            }
        }

        if !done && right >= up && right >= down && right >= left {
            if driver::npc_check_target(map, items, (cn_x + 1) as usize, cn_y as usize) {
                characters[cn].goto_x = (cn_x + 1) as u16;
                characters[cn].goto_y = cn_y as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y + 1) as usize)
            {
                characters[cn].goto_x = (cn_x + 1) as u16;
                characters[cn].goto_y = (cn_y + 1) as u16;
                done = true;
            } else if driver::npc_check_target(map, items, (cn_x + 1) as usize, (cn_y - 1) as usize)
            {
                characters[cn].goto_x = (cn_x + 1) as u16;
                characters[cn].goto_y = (cn_y - 1) as u16;
                done = true;
            }
        }

        if !done {
            let co = characters[cn].data[20] as usize;
            if co != 0 {
                characters[cn].attack_cn = co as u16;
                driver::npc_try_spell(items, characters, effects, cn, co, skills::SK_STUN);
                done = true;
            }
        }
    }

    if !done {
        done = driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_BLESS);
    }
    if !done {
        done = driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_MSHIELD);
    }
    if !done {
        done = driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_PROTECT);
    }
    if !done {
        done = driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_ENHANCE);
    }

    if !done && stun > 1 && stun >= help {
        let mut m = 0;
        let mut tmp = 0;
        for n in 0..maxseen {
            if seen[n].stun > tmp
                || (seen[n].stun != 0 && seen[n].stun == tmp && seen[n].dist < seen[m].dist)
            {
                tmp = seen[n].stun;
                m = n;
            }
        }
        if tmp > 0 {
            done =
                driver::npc_try_spell(items, characters, effects, cn, seen[m].co, skills::SK_STUN);
            if !done {
                done = driver::npc_try_spell(
                    items,
                    characters,
                    effects,
                    cn,
                    seen[m].co,
                    skills::SK_CURSE,
                );
            }
            characters[cn].data[24] = globals.ticker;
        }
    }

    if !done && help > 0 {
        let mut m = 0;
        let mut tmp = 0;
        for n in 0..maxseen {
            if seen[n].help > tmp
                || (seen[n].help != 0 && seen[n].help == tmp && seen[n].dist < seen[m].dist)
            {
                let needs_help = !driver::npc_is_blessed(&characters[seen[n].co], items)
                    || characters[seen[n].co].a_hp < i32::from(characters[seen[n].co].hp[5]) * 400;
                if needs_help {
                    tmp = seen[n].help;
                    m = n;
                }
            }
        }
        if tmp > 0 {
            let low_hp =
                characters[seen[m].co].a_hp < i32::from(characters[seen[m].co].hp[5]) * 400;
            if low_hp {
                done = driver::npc_try_spell(
                    items,
                    characters,
                    effects,
                    cn,
                    seen[m].co,
                    skills::SK_HEAL,
                );
            }
            if !done {
                done = driver::npc_try_spell(
                    items,
                    characters,
                    effects,
                    cn,
                    seen[m].co,
                    skills::SK_BLESS,
                );
            }
            if !done {
                done = driver::npc_try_spell(
                    items,
                    characters,
                    effects,
                    cn,
                    seen[m].co,
                    skills::SK_PROTECT,
                );
            }
            if !done {
                done = driver::npc_try_spell(
                    items,
                    characters,
                    effects,
                    cn,
                    seen[m].co,
                    skills::SK_ENHANCE,
                );
            }
            characters[cn].data[24] = globals.ticker;
        }
    }

    if !done {
        let state = characters[cn].data[22];

        if state == 0 {
            let in_item = characters[cn].citem;
            if in_item != 0 {
                characters[cn].citem = 0;
                items[in_item as usize].used = USE_EMPTY;
            }
            if characters[cn].data[23] == 0 {
                characters[cn].data[23] = globals.ticker;
            }
            let ticker = globals.ticker;
            let data_23 = characters[cn].data[23];
            if data_23 + TICKS * 60 * 60 < ticker {
                let mut tmp = 0;
                for y in 322..=332 {
                    if tmp != 0 {
                        break;
                    }
                    for x in 212..=232 {
                        let co = map[(x + y * SERVER_MAPX) as usize].ch;
                        if co != 0 {
                            let co_team = characters[co as usize].data[42];
                            let cn_team = characters[cn].data[42];
                            if co_team != cn_team {
                                tmp = 1;
                                break;
                            }
                        }
                    }
                }
                if tmp == 0 {
                    characters[cn].data[22] = 1;
                }
                characters[cn].data[23] = ticker;
            }
        }

        let ticker = globals.ticker;
        let data_24 = characters[cn].data[24];
        if state == 1 && ticker > data_24 + TICKS * 10 {
            if characters[cn].citem == 0
                && let Some(in_item) = God::create_item(items, item_templates, characters, 718)
            {
                characters[cn].citem = in_item as u32;
                items[in_item].carried = cn as u16;
            }
            let (cn_x, cn_y) = (characters[cn].x, characters[cn].y);
            if (i32::from(cn_x) - 264).abs() + (i32::from(cn_y) - 317).abs() < 20 {
                characters[cn].data[22] = 2;
                characters[cn].data[23] = ticker;
            } else {
                if driver::npc_check_target(map, items, 264, 317) {
                    characters[cn].goto_x = 264;
                    characters[cn].goto_y = 317;
                } else if driver::npc_check_target(map, items, 265, 318) {
                    characters[cn].goto_x = 265;
                    characters[cn].goto_y = 318;
                }
                if cn_x > 232 {
                    characters[cn].data[24] = ticker;
                } else {
                    characters[cn].data[24] = 0;
                }
            }
        }

        if state == 2 {
            let (cn_x, cn_y) = (characters[cn].x, characters[cn].y);
            if (i32::from(cn_x) - 217).abs() + (i32::from(cn_y) - 349).abs() < 3 {
                let ticker = globals.ticker;
                characters[cn].data[22] = 0;
                characters[cn].data[23] = ticker;
                characters[cn].data[40] += 1;
            } else {
                characters[cn].goto_x = 217;
                characters[cn].goto_y = 349;
            }
        }
    }

    let ticker = globals.ticker;
    for n in 0..20 {
        if characters[cn].data[n + 50] + TICKS * 2 < ticker {
            characters[cn].data[n] = 0;
        }
    }
    for n in 30..35 {
        if characters[cn].data[n + 5] + TICKS * 2 < ticker {
            characters[cn].data[n] = 0;
        }
    }
    if characters[cn].data[21] + TICKS * 2 < ticker {
        characters[cn].data[20] = 0;
    }

    false
}

/// Runs the low-priority tick for the stunrun NPC driver.
///
/// # Arguments
///
/// * `_cn` - NPC character index, unused by this no-op legacy hook.
///
/// # Returns
///
/// * Always `false`, matching the original no-op implementation.
pub fn npc_stunrun_low(_cn: usize) -> bool {
    // Empty function - does nothing in the original C++ implementation
    false
}

/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
fn npc_stunrun_add_seen(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
) -> bool {
    let ticker = globals.ticker;

    // Check if co is already in the seen list (data[0-19])
    for n in 0..20 {
        let data_n = characters[cn].data[n];
        if data_n == co as i32 {
            characters[cn].data[n + 50] = ticker;
            return true;
        }
    }

    // Find an empty slot and add co
    for n in 0..20 {
        let data_n = characters[cn].data[n];
        if data_n == 0 {
            characters[cn].data[n] = co as i32;
            characters[cn].data[n + 50] = ticker;
            break;
        }
    }

    true
}

/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
fn npc_stunrun_gotattack(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
) -> bool {
    npc_stunrun_add_seen(characters, globals, cn, co);
    characters[cn].data[20] = co as i32;
    true
}

/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
fn npc_stunrun_add_fight(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
) {
    let ticker = globals.ticker;

    // Check if co is already in the fight list (data[30-34])
    for n in 30..35 {
        let data_n = characters[cn].data[n];
        if data_n == co as i32 {
            characters[cn].data[n + 5] = ticker;
            return;
        }
    }

    // Find an empty slot and add co
    for n in 30..35 {
        let data_n = characters[cn].data[n];
        if data_n == 0 {
            characters[cn].data[n] = co as i32;
            characters[cn].data[n + 5] = ticker;
            break;
        }
    }
}

/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
fn npc_stunrun_seeattack(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    cc: usize,
    co: usize,
) -> bool {
    // TODO: Double check this implementation now...
    if do_char_can_see(map, items, characters, globals, see_map, vis, cn, co) != 0 {
        npc_stunrun_add_seen(characters, globals, cn, co);
        npc_stunrun_add_fight(characters, globals, cn, co);
    }
    if do_char_can_see(map, items, characters, globals, see_map, vis, cn, cc) != 0 {
        npc_stunrun_add_seen(characters, globals, cn, cc);
        npc_stunrun_add_fight(characters, globals, cn, cc);
    }
    true
}

/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
fn npc_stunrun_see(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    co: usize,
) -> bool {
    if do_char_can_see(map, items, characters, globals, see_map, vis, cn, co) == 0 {
        return true; // processed it: we cannot see him, so ignore him
    }

    npc_stunrun_add_seen(characters, globals, cn, co);
    true
}

/// Handles incoming messages for the stunrun NPC driver.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
/// * `cn` - NPC character index receiving the message.
/// * `msg_type` - Message type constant.
/// * `dat1` - First message payload value.
/// * `dat2` - Second message payload value.
/// * `_dat3` - Third message payload value, currently unused.
/// * `_dat4` - Fourth message payload value, currently unused.
///
/// # Returns
///
/// * `true` when the message was handled as actionable state, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or a message payload interpreted as a character index is invalid.
pub fn npc_stunrun_msg(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    msg_type: u8,
    dat1: i32,
    dat2: i32,
    _dat3: i32,
    _dat4: i32,
) -> bool {
    match msg_type {
        NT_GOTHIT => npc_stunrun_gotattack(characters, globals, cn, dat1 as usize),
        NT_GOTMISS => npc_stunrun_gotattack(characters, globals, cn, dat1 as usize),
        NT_DIDHIT => false,
        NT_DIDMISS => false,
        NT_DIDKILL => false,
        NT_GOTEXP => false,
        NT_SEEKILL => false,
        NT_SEEHIT => npc_stunrun_seeattack(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
            dat2 as usize,
        ),
        NT_SEEMISS => npc_stunrun_seeattack(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
            dat2 as usize,
        ),
        NT_GIVE => false,
        NT_SEE => npc_stunrun_see(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
        ),
        NT_DIED => false,
        NT_SHOUT => false,
        NT_HITME => false,
        _ => {
            let name = characters[cn].get_name().to_owned();
            log::warn!("Unknown NPC message for {} ({}): {}", cn, name, msg_type);
            false
        }
    }
}

/// Runs the high-priority tick for a city-attack NPC.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `globals` - Global server state.
/// * `cn` - NPC character index.
///
/// # Returns
///
/// * `true` when the NPC spent the tick casting or acting, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or its current attack target index is invalid.
pub fn npc_cityattack_high(
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    globals: &core::types::Global,
    cn: usize,
) -> bool {
    let low_hp = characters[cn].a_hp < i32::from(characters[cn].hp[5]) * 600;
    if low_hp && driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_HEAL) {
        return true;
    }

    let high_mana = characters[cn].a_mana > (i32::from(characters[cn].mana[5]) * 850);
    let has_medit = characters[cn].skill[skills::SK_MEDIT][0] != 0;
    if high_mana && has_medit {
        let very_high_mana = characters[cn].a_mana > 75000;
        if very_high_mana
            && driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_BLESS)
        {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_PROTECT) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_MSHIELD) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_ENHANCE) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_BLESS) {
            return true;
        }
    }

    let attack_cn = characters[cn].attack_cn;
    let a_end = characters[cn].a_end;
    let current_mode = characters[cn].mode;

    if attack_cn != 0 && a_end > 10000 {
        if current_mode != 2 {
            characters[cn].mode = 2;
            characters[cn].set_do_update_flags();
        }
    } else if a_end > 10000 {
        if current_mode != 1 {
            characters[cn].mode = 1;
            characters[cn].set_do_update_flags();
        }
    } else if current_mode != 0 {
        characters[cn].mode = 0;
        characters[cn].set_do_update_flags();
    }

    let co = characters[cn].attack_cn;
    if co != 0 {
        let losing = characters[cn].a_hp < i32::from(characters[cn].hp[5]) * 600;
        if losing
            && driver::npc_try_spell(
                items,
                characters,
                effects,
                cn,
                co as usize,
                skills::SK_BLAST,
            )
        {
            return true;
        }

        let ticker = globals.ticker;
        let data_75 = characters[cn].data[75];
        if ticker > data_75
            && driver::npc_try_spell(items, characters, effects, cn, co as usize, skills::SK_STUN)
        {
            characters[cn].data[75] =
                ticker + i32::from(characters[cn].skill[skills::SK_STUN][5]) + TICKS * 8;
            return true;
        }

        let very_high_mana = characters[cn].a_mana > 75000;
        if very_high_mana
            && driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_BLESS)
        {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_PROTECT) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_MSHIELD) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_ENHANCE) {
            return true;
        }
        if driver::npc_try_spell(items, characters, effects, cn, cn, skills::SK_BLESS) {
            return true;
        }
        if driver::npc_try_spell(
            items,
            characters,
            effects,
            cn,
            co as usize,
            skills::SK_CURSE,
        ) {
            return true;
        }

        let data_74 = characters[cn].data[74];
        if ticker > data_74 + TICKS * 10
            && driver::npc_try_spell(
                items,
                characters,
                effects,
                cn,
                co as usize,
                skills::SK_GHOST,
            )
        {
            characters[cn].data[74] = ticker;
            return true;
        }

        let cannot_hurt = characters[co as usize].armor + 5 > characters[cn].weapon;
        if cannot_hurt
            && driver::npc_try_spell(
                items,
                characters,
                effects,
                cn,
                co as usize,
                skills::SK_BLAST,
            )
        {
            return true;
        }
    }

    false
}

/// Attempts to move an NPC toward a target coordinate.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - NPC character index.
/// * `x` - Target x coordinate.
/// * `y` - Target y coordinate.
///
/// # Returns
///
/// * `true` when the NPC is close enough to the target, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn npc_moveto(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    x: u16,
    y: u16,
) -> bool {
    let (cn_x, cn_y) = (characters[cn].x, characters[cn].y);

    if (i32::from(cn_x) - i32::from(x)).abs() < 3 && (i32::from(cn_y) - i32::from(y)).abs() < 3 {
        characters[cn].data[1] = 0;
        return true;
    }

    let data_1 = characters[cn].data[1];
    if data_1 == 0 && driver::npc_check_target(map, items, x as usize, y as usize) {
        characters[cn].data[1] += 1;
        characters[cn].goto_x = x;
        characters[cn].goto_y = y;
        return false;
    }

    let mut try_count = 1;
    for dx in 0..3 {
        for dy in 0..3 {
            try_count += 1;
            let data_1 = characters[cn].data[1];
            if data_1 < try_count
                && driver::npc_check_target(map, items, (x + dx) as usize, (y + dy) as usize)
            {
                characters[cn].data[1] += 1;
                characters[cn].goto_x = x + dx;
                characters[cn].goto_y = y + dy;
                return false;
            }
            if data_1 < try_count
                && x >= dx
                && driver::npc_check_target(map, items, (x - dx) as usize, (y + dy) as usize)
            {
                characters[cn].data[1] += 1;
                characters[cn].goto_x = x - dx;
                characters[cn].goto_y = y + dy;
                return false;
            }
            if data_1 < try_count
                && y >= dy
                && driver::npc_check_target(map, items, (x + dx) as usize, (y - dy) as usize)
            {
                characters[cn].data[1] += 1;
                characters[cn].goto_x = x + dx;
                characters[cn].goto_y = y - dy;
                return false;
            }
            if data_1 < try_count
                && x >= dx
                && y >= dy
                && driver::npc_check_target(map, items, (x - dx) as usize, (y - dy) as usize)
            {
                characters[cn].data[1] += 1;
                characters[cn].goto_x = x - dx;
                characters[cn].goto_y = y - dy;
                return false;
            }
        }
    }

    characters[cn].data[1] = 0;
    false
}

/// # Arguments
///
/// * `globals` - Global server state.
fn npc_cityattack_wait(globals: &core::types::Global) -> bool {
    let mdtime = globals.mdtime;
    (mdtime % 28800) < 20
}

/// Runs the low-priority waypoint state machine for a city-attack NPC.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `cn` - NPC character index.
///
/// # Returns
///
/// * Always `false` after advancing state as needed.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn npc_cityattack_low(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
) -> bool {
    let state = characters[cn].data[0];

    let ret = match state {
        0 => npc_moveto(map, items, characters, cn, 456, 356),
        1 => npc_moveto(map, items, characters, cn, 447, 356),
        2 => npc_moveto(map, items, characters, cn, 447, 362),
        3 => npc_moveto(map, items, characters, cn, 474, 362),
        4 => npc_cityattack_wait(globals),
        5 => npc_moveto(map, items, characters, cn, 486, 362),
        6 => npc_moveto(map, items, characters, cn, 509, 362),
        7 => npc_moveto(map, items, characters, cn, 526, 362),
        8 => npc_moveto(map, items, characters, cn, 531, 386),
        9 => npc_moveto(map, items, characters, cn, 534, 403),
        _ => false,
    };

    if ret {
        characters[cn].data[0] += 1;
    }

    false
}

fn npc_cityattack_gotattack(_cn: usize, _co: usize) -> bool {
    true
}

/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
fn npc_cityattack_seeattack(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &[core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    cc: usize,
    co: usize,
) -> bool {
    do_char_can_see(map, items, characters, globals, see_map, vis, cn, co);
    do_char_can_see(map, items, characters, globals, see_map, vis, cn, cc);
    true
}

/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
fn npc_cityattack_see(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    co: usize,
) -> bool {
    if do_char_can_see(map, items, characters, globals, see_map, vis, cn, co) == 0 {
        return true;
    }

    let cn_team = characters[cn].data[42];
    let co_team = characters[co].data[42];
    if cn_team != co_team {
        let cc = characters[cn].attack_cn as usize;
        if cc == 0
            || crate::driver::npc_dist(&characters[cn], &characters[co])
                < crate::driver::npc_dist(&characters[cn], &characters[cc])
        {
            characters[cn].attack_cn = co as u16;
            characters[cn].goto_x = 0;
        }
    }

    true
}

/// Handles incoming messages for the city-attack NPC driver.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
/// * `cn` - NPC character index receiving the message.
/// * `msg_type` - Message type constant.
/// * `dat1` - First message payload value.
/// * `dat2` - Second message payload value.
/// * `_dat3` - Third message payload value, currently unused.
/// * `_dat4` - Fourth message payload value, currently unused.
///
/// # Returns
///
/// * `true` when the message was handled as actionable state, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or a message payload interpreted as a character index is invalid.
pub fn npc_cityattack_msg(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    msg_type: i32,
    dat1: i32,
    dat2: i32,
    _dat3: i32,
    _dat4: i32,
) -> bool {
    match msg_type {
        x if x == i32::from(NT_GOTHIT) => npc_cityattack_gotattack(cn, dat1 as usize),
        x if x == i32::from(NT_GOTMISS) => npc_cityattack_gotattack(cn, dat1 as usize),
        x if x == i32::from(NT_DIDHIT) => false,
        x if x == i32::from(NT_DIDMISS) => false,
        x if x == i32::from(NT_DIDKILL) => false,
        x if x == i32::from(NT_GOTEXP) => false,
        x if x == i32::from(NT_SEEKILL) => false,
        x if x == i32::from(NT_SEEHIT) => npc_cityattack_seeattack(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
            dat2 as usize,
        ),
        x if x == i32::from(NT_SEEMISS) => npc_cityattack_seeattack(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
            dat2 as usize,
        ),
        x if x == i32::from(NT_GIVE) => false,
        x if x == i32::from(NT_SEE) => npc_cityattack_see(
            map,
            items,
            characters,
            globals,
            see_map,
            vis,
            cn,
            dat1 as usize,
        ),
        x if x == i32::from(NT_DIED) => false,
        x if x == i32::from(NT_SHOUT) => false,
        x if x == i32::from(NT_HITME) => false,
        _ => {
            let name = characters[cn].get_name().to_owned();
            log::warn!("Unknown NPC message for {} ({}): {}", cn, name, msg_type);
            false
        }
    }
}

/// Runs the high-priority tick for Zoetje's NPC driver (special driver 4).
///
/// # Arguments
///
/// * `_cn` - Zoetje character index.
///
/// # Returns
///
/// * Always `false`; Zoetje has no high-priority actions.
pub fn npc_zoetje_high(_cn: usize) -> bool {
    false
}

/// Runs the low-priority tick for Zoetje's NPC driver (special driver 4).
///
/// Tutorial progress is driven entirely by player notifications, so the only
/// idle behaviour is keeping her facing her configured resting direction.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Zoetje character index.
///
/// # Returns
///
/// * `true` when a turn toward the resting direction was queued.
pub fn npc_zoetje_low(characters: &mut [core::types::Character], cn: usize) -> bool {
    npc_zoetje_face_resting_direction(characters, cn)
}

/// Queues a turn so Zoetje faces the resting direction from `data[30]`.
///
/// `pop_create_char` forces every spawned NPC to `DX_DOWN`, and the generic
/// low-priority driver (which normally applies `data[30]`) is bypassed by
/// special drivers, so Zoetje has to apply it herself.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Zoetje character index.
///
/// # Returns
///
/// * `true` when a `DR_TURN` action was queued, otherwise `false`.
fn npc_zoetje_face_resting_direction(characters: &mut [core::types::Character], cn: usize) -> bool {
    let wanted = characters[cn].data[30];
    if wanted == 0 || i32::from(characters[cn].dir) == wanted {
        return false;
    }

    let (dx, dy) = match u8::try_from(wanted) {
        Ok(DX_UP) => (0, -1),
        Ok(DX_DOWN) => (0, 1),
        Ok(DX_LEFT) => (-1, 0),
        Ok(DX_RIGHT) => (1, 0),
        Ok(DX_LEFTUP) => (-1, -1),
        Ok(DX_LEFTDOWN) => (-1, 1),
        Ok(DX_RIGHTUP) => (1, -1),
        Ok(DX_RIGHTDOWN) => (1, 1),
        _ => return false,
    };

    let target_x = i32::from(characters[cn].x) + dx;
    let target_y = i32::from(characters[cn].y) + dy;
    if !(0..SERVER_MAPX).contains(&target_x) || !(0..SERVER_MAPY).contains(&target_y) {
        return false;
    }

    characters[cn].misc_action = DR_TURN as u16;
    characters[cn].misc_target1 = target_x as u16;
    characters[cn].misc_target2 = target_y as u16;
    true
}

/// Character field used to persist per-player Zoetje tutorial progress.
const ZOETJE_TUTORIAL_STEP_IDX: usize = 5;
/// Character field used to rate-limit each player's tutorial messages.
const ZOETJE_TUTORIAL_NEXT_TICK_IDX: usize = 6;
/// First tutorial step with no dialogue left; the tutorial is finished here.
const ZOETJE_TUTORIAL_DONE_STEP: i32 = 8;
/// Tutorial step whose line also hands the player a flask.
const ZOETJE_FLASK_STEP: i32 = 4;
/// Item template Zoetje hands out for potion brewing.
pub(crate) const ZOETJE_FLASK_TEMPLATE: usize = 100;
/// Tutorial step whose line sends the player to fight the practice enemy.
const ZOETJE_POTION_STEP: i32 = 6;
/// Tutorial step delivered once the practice enemy is slain.
const ZOETJE_SLAIN_STEP: i32 = 7;
/// Garden room the player is sent to once they are equipped.
const ZOETJE_GARDEN_POS: (usize, usize) = (491, 125);
/// Practice room the player is sent to once they have brewed a potion.
const ZOETJE_PRACTICE_ROOM_POS: (usize, usize) = (498, 125);
/// Chebyshev radius around [`ZOETJE_PRACTICE_ROOM_POS`] that counts as inside the room.
const ZOETJE_PRACTICE_ROOM_RADIUS: i32 = 3;
/// Zoetje's room, where the player returns to find the exit portal.
const ZOETJE_START_ROOM_POS: (usize, usize) = (HOME_START_X as usize, HOME_START_Y as usize);
/// Character template spawned beside the player as a practice enemy.
pub(crate) const ZOETJE_PRACTICE_ENEMY_TEMPLATE: usize = 12;
/// Relative `data[64]` self-destruct delay so an ignored practice enemy despawns.
const ZOETJE_PRACTICE_ENEMY_LIFETIME: i32 = TICKS * 60 * 10;
/// Fallback destination (Aston's Temple of Skua) when the tutorial cannot continue.
const ZOETJE_FALLBACK_POS: (usize, usize) = (HOME_MERCENARY_X as usize, HOME_MERCENARY_Y as usize);

/// Returns the tutorial progress byte sent to the client in `SetCompletionData`.
///
/// A character counts as having left the starting area once its temple is no
/// longer [`HOME_START_X`]/[`HOME_START_Y`]: the exit portal and
/// [`zoetje_send_to_aston`] both rebind it, and characters created before the
/// tutorial existed never had it.
///
/// # Arguments
///
/// * `ch` - Player character.
///
/// # Returns
///
/// * [`core::server_commands::TUTORIAL_STEP_LEFT`] once the character left the
///   starting area, otherwise its current tutorial step.
pub fn zoetje_tutorial_step_for_client(ch: &Character) -> u8 {
    let in_start_area =
        i32::from(ch.temple_x) == HOME_START_X && i32::from(ch.temple_y) == HOME_START_Y;
    if !in_start_area {
        return core::server_commands::TUTORIAL_STEP_LEFT;
    }
    ch.future3[ZOETJE_TUTORIAL_STEP_IDX]
        .clamp(0, i32::from(core::server_commands::TUTORIAL_STEP_LEFT) - 1) as u8
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ZoetjeDialogue {
    weapons: ZoetjeWeapons,
    inventory_full: String,
    fallback: String,
    tutorial: [Line; ZOETJE_TUTORIAL_DONE_STEP as usize],
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ZoetjeWeapons {
    harakim: String,
    templar: String,
    default: String,
}

static ZOETJE: LazyLock<ZoetjeDialogue> = LazyLock::new(|| {
    ZoetjeDialogue::parse(core::quests::ZOETJE_DIALOGUE_YAML)
        .expect("invalid core/src/quests/zoetje.yaml")
});

/// Check Zoetje's embedded tutorial before gameplay starts.
///
/// # Returns
///
/// * A file-qualified error when the embedded dialogue is invalid.
pub fn validate_zoetje_dialogue() -> Result<(), String> {
    ZoetjeDialogue::parse(core::quests::ZOETJE_DIALOGUE_YAML)
        .map(|_| ())
        .map_err(|e| format!("core/src/quests/zoetje.yaml: {e}"))
}

impl ZoetjeDialogue {
    /// Check the script against persisted step indices and the practice kill hook.
    ///
    /// # Arguments
    ///
    /// * `yaml` - Zoetje dialogue source.
    ///
    /// # Returns
    ///
    /// * The script or a configuration error.
    fn parse(yaml: &str) -> Result<Self, String> {
        let script: Self = serde_yaml::from_str(yaml).map_err(|e| e.to_string())?;
        for (key, value) in [
            ("weapons.harakim", &script.weapons.harakim),
            ("weapons.templar", &script.weapons.templar),
            ("weapons.default", &script.weapons.default),
            ("inventory_full", &script.inventory_full),
            ("fallback", &script.fallback),
        ] {
            if value.trim().is_empty() || value.contains(['{', '}']) {
                return Err(format!("{key} requires non-empty literal text"));
            }
        }
        for (step, line) in script.tutorial.iter().enumerate() {
            line.validate(&["name", "weapon"])
                .map_err(|e| format!("tutorial[{step}]: {e}"))?;
            let gate = line.wait_for.unwrap_or(Gate::Pause);
            if (gate == Gate::Slain) != (step == ZOETJE_SLAIN_STEP as usize) {
                return Err(format!("only step {ZOETJE_SLAIN_STEP} must wait for slain"));
            }
            if line.delay_seconds.is_none() {
                return Err(format!("tutorial[{step}] requires delay_seconds"));
            }
            if step == ZOETJE_FLASK_STEP as usize && gate == Gate::Pause {
                return Err(format!("tutorial[{step}] needs a gate for flask delivery"));
            }
            if gate == Gate::Pause && line.reminder.is_some() {
                return Err(format!("tutorial[{step}] cannot remind during a pause"));
            }
            if gate != Gate::Pause && line.reminder_seconds.is_none() {
                return Err(format!("tutorial[{step}] requires a timed reminder"));
            }
        }
        Ok(script)
    }

    /// Personalize a tutorial line or reminder.
    ///
    /// # Arguments
    ///
    /// * `text` - Validated template.
    /// * `name` - Player's name.
    /// * `class` - Player's class, used to choose the suggested weapon.
    ///
    /// # Returns
    ///
    /// * Text ready to send to the player.
    fn render(&self, text: &str, name: &str, class: Class) -> String {
        let weapon = match class {
            Class::Harakim => &self.weapons.harakim,
            Class::Templar => &self.weapons.templar,
            _ => &self.weapons.default,
        };
        text.replace("{weapon}", weapon).replace("{name}", name)
    }
}

/// Reports whether the player just cleared an action gate, so Zoetje can
/// answer straight away instead of waiting out the pause or reminder timer.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `player` - Character index being tutored.
/// * `step` - Tutorial step the player is on.
/// * `gate` - Gate guarding that step's line.
///
/// # Returns
///
/// * `true` when the line can be delivered immediately, otherwise `false`.
fn zoetje_action_gate_just_cleared(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    player: usize,
    step: i32,
    gate: Gate,
) -> bool {
    gate != Gate::Pause
        && gate_satisfied(items, characters, player, gate)
        // A full inventory would otherwise repeat the "make room" nudge every notify.
        && (step != ZOETJE_FLASK_STEP
            || characters[player].get_next_inventory_slot().is_some())
}

/// Moves the player to a tutorial room, logging when no free tile is found.
///
/// # Arguments
///
/// * `gs` - Active game state containing the player.
/// * `player` - Character index being moved.
/// * `(x, y)` - Destination tile.
///
/// # Returns
///
/// * `true` when the player was moved, otherwise `false`.
fn zoetje_transfer_player(gs: &mut GameState, player: usize, (x, y): (usize, usize)) -> bool {
    let moved = God::transfer_char(gs, player, x, y);
    if !moved {
        log::warn!("Zoetje could not transfer character {player} to ({x}, {y})");
    }
    moved
}

/// Spawns a practice enemy beside the player that only fights back once attacked.
///
/// `God::create_char` zeroes the template's `data[]`, which clears its kill
/// groups, door and rest-position duties, so the enemy stays passive until hit.
///
/// # Arguments
///
/// * `gs` - Active game state containing the player.
/// * `player` - Character index the enemy is placed next to.
///
/// # Returns
///
/// * The spawned character index, or `None` when it could not be created or placed.
fn zoetje_spawn_practice_enemy(gs: &mut GameState, player: usize) -> Option<usize> {
    let Some(cc) = God::create_char(
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        &gs.character_templates,
        ZOETJE_PRACTICE_ENEMY_TEMPLATE,
        false,
    ) else {
        log::error!(
            "Zoetje could not create practice enemy template {ZOETJE_PRACTICE_ENEMY_TEMPLATE}"
        );
        return None;
    };
    let cc = cc as usize;

    // create_char assigns a random name; restore the template's.
    let name = gs.character_templates[ZOETJE_PRACTICE_ENEMY_TEMPLATE].name;
    gs.characters[cc].name = name;
    gs.characters[cc].reference = name;
    // Otherwise its death would respawn another copy at the template's home tile.
    gs.characters[cc].flags &= !CharacterFlags::Respawn.bits();
    gs.characters[cc].data[64] = ZOETJE_PRACTICE_ENEMY_LIFETIME;

    let (x, y) = (
        gs.characters[player].x as usize,
        gs.characters[player].y as usize,
    );
    if !God::drop_char_fuzzy(gs, cc, x, y) {
        log::warn!("Zoetje could not place a practice enemy near character {player}");
        God::destroy_items(&mut gs.items, &mut gs.characters, cc);
        gs.characters[cc].used = USE_EMPTY;
        return None;
    }

    Some(cc)
}

/// Ends the tutorial early when it cannot continue, sending the player to Aston
/// and binding their temple and tavern there.
///
/// # Arguments
///
/// * `gs` - Active game state containing Zoetje and the player.
/// * `cn` - Zoetje's character index, used as the tell sender, or `0` if she is missing.
/// * `player` - Character index being sent on.
fn zoetje_send_to_aston(gs: &mut GameState, cn: usize, player: usize) {
    if cn != 0 {
        tell(&gs.characters, &mut gs.outbox, cn, player, &ZOETJE.fallback);
    } else {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            player,
            core::types::FontColor::Yellow,
            &ZOETJE.fallback,
        );
    }

    let (x, y) = ZOETJE_FALLBACK_POS;
    let character = &mut gs.characters[player];
    character.temple_x = x as u16;
    character.temple_y = y as u16;
    character.tavern_x = x as u16;
    character.tavern_y = y as u16;
    character.future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_TUTORIAL_DONE_STEP;
    player::commands::resend_completion_data_for_character(gs, player);

    if !God::transfer_char(gs, player, x, y) {
        log::error!("Zoetje could not send character {player} to Aston ({x}, {y})");
    }
}

/// Reports whether the player is standing in the practice room.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `player` - Character index to check.
///
/// # Returns
///
/// * `true` when the player is inside the practice room, otherwise `false`.
fn zoetje_player_in_practice_room(characters: &[core::types::Character], player: usize) -> bool {
    let (x, y) = ZOETJE_PRACTICE_ROOM_POS;
    (i32::from(characters[player].x) - x as i32).abs() <= ZOETJE_PRACTICE_ROOM_RADIUS
        && (i32::from(characters[player].y) - y as i32).abs() <= ZOETJE_PRACTICE_ROOM_RADIUS
}

/// Moves the player into the practice room and spawns their practice enemy.
///
/// # Arguments
///
/// * `gs` - Active game state containing the player.
/// * `player` - Character index being sent to fight.
///
/// # Returns
///
/// * `true` when both the transfer and the spawn succeeded, otherwise `false`.
fn zoetje_start_practice_fight(gs: &mut GameState, player: usize) -> bool {
    zoetje_transfer_player(gs, player, ZOETJE_PRACTICE_ROOM_POS)
        && zoetje_spawn_practice_enemy(gs, player).is_some()
}

/// Advances the tutorial when a tutored player slays a practice enemy.
///
/// Called from `do_character_killed`; the practice room is outside Zoetje's
/// notify range, so she cannot observe the kill herself.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `victim_temp` - Template id of the character that died.
/// * `killer` - Character index of the killer.
pub fn zoetje_practice_enemy_killed(gs: &mut GameState, victim_temp: u16, killer: usize) {
    if usize::from(victim_temp) != ZOETJE_PRACTICE_ENEMY_TEMPLATE
        || gs.characters[killer].flags & CharacterFlags::Player.bits() == 0
        || gs.characters[killer].future3[ZOETJE_TUTORIAL_STEP_IDX] != ZOETJE_SLAIN_STEP
    {
        return;
    }

    // Players also use data[25] (as a kill counter), so exclude them.
    let zoetje = (1..MAXCHARS).find(|&co| {
        gs.characters[co].used == USE_ACTIVE
            && gs.characters[co].data[25] == 4
            && gs.characters[co].flags & CharacterFlags::Player.bits() == 0
    });
    match zoetje {
        Some(cn) => {
            npc_zoetje_advance_tutorial(gs, cn, killer, Some(Gate::Slain), false);
        }
        None => {
            log::error!("Zoetje is missing; sending character {killer} to Aston");
            zoetje_send_to_aston(gs, 0, killer);
        }
    }
}

/// Creates a flask and places it in the player's inventory.
///
/// # Arguments
///
/// * `gs` - Active game state used to create and hand over the item.
/// * `player` - Character index receiving the flask.
///
/// # Returns
///
/// * `true` when the flask reached the player's inventory, otherwise `false`.
fn zoetje_give_flask(gs: &mut GameState, player: usize) -> bool {
    let Some(flask) = God::create_item(
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        ZOETJE_FLASK_TEMPLATE,
    ) else {
        log::error!("Zoetje could not create flask template {ZOETJE_FLASK_TEMPLATE}");
        return false;
    };

    if God::give_character_item(gs, player, flask) {
        return true;
    }

    gs.items[flask].used = USE_EMPTY;
    false
}

/// Sends the next tutorial line privately and advances that player's state.
///
/// A line is only delivered once its gate is cleared; otherwise the player
/// gets a periodic nudge and the tutorial stays on the same step. A pause
/// line is skipped when the player already cleared the next line's gate.
///
/// # Arguments
///
/// * `gs` - Active game state containing Zoetje and the player.
/// * `cn` - Zoetje's character index.
/// * `player` - Character index receiving the tutorial.
/// * `gate_override` - Gate already cleared by an external event, if any.
/// * `throttled` - The pause/reminder timer has not elapsed yet; only a freshly
///   cleared action gate may advance.
///
/// # Returns
///
/// * `true` when a dialogue line or reminder was sent; otherwise `false`.
///
/// # Panics
///
/// * If the validated script lacks a required delay or gate reminder.
fn npc_zoetje_advance_tutorial(
    gs: &mut GameState,
    cn: usize,
    player: usize,
    gate_override: Option<Gate>,
    throttled: bool,
) -> bool {
    let mut step = gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX];
    // A pause that explains the next gate is moot once the player already cleared it;
    // skip it in its own time slot so the gated line doesn't land right behind it.
    let gate_at = |step: i32| {
        ZOETJE
            .tutorial
            .get(step as usize)
            .map(|line| line.wait_for.unwrap_or(Gate::Pause))
    };
    while gate_override.is_none()
        && !throttled
        && !matches!(
            step,
            ZOETJE_FLASK_STEP | ZOETJE_POTION_STEP | ZOETJE_SLAIN_STEP
        )
        && gate_at(step) == Some(Gate::Pause)
        && gate_at(step + 1).is_some_and(|gate| {
            gate != Gate::Pause && gate_satisfied(&gs.items, &gs.characters, player, gate)
        })
    {
        step += 1;
    }
    let Some(line) = ZOETJE.tutorial.get(step as usize) else {
        return false;
    };
    let gate = line.wait_for.unwrap_or(Gate::Pause);

    // An external event only ever clears the gate it corresponds to; it must
    // never skip ahead past an unrelated step's pause.
    let cleared_by_event = match gate_override {
        Some(cleared) if cleared != gate => return false,
        Some(_) => true,
        None => false,
    };

    if throttled && !zoetje_action_gate_just_cleared(&gs.items, &gs.characters, player, step, gate)
    {
        return false;
    }

    let character = &gs.characters[player];
    let render =
        |text: &str| ZOETJE.render(text, character.get_name(), Class::from(character.kindred));
    let blocked = !cleared_by_event && !gate_satisfied(&gs.items, &gs.characters, player, gate);
    if blocked || (step == ZOETJE_FLASK_STEP && character.get_next_inventory_slot().is_none()) {
        // Only retry the fight if the player left the room without a kill (death or relog).
        if gate == Gate::Slain && zoetje_player_in_practice_room(&gs.characters, player) {
            return false;
        }
        let reminder = if blocked {
            render(line.reminder.as_deref().expect("validated gate reminder"))
        } else {
            ZOETJE.inventory_full.clone()
        };
        gs.characters[player].future3[ZOETJE_TUTORIAL_NEXT_TICK_IDX] =
            gs.globals.ticker.saturating_add(
                TICKS * line.reminder_seconds.expect("validated reminder interval") as i32,
            );
        tell(&gs.characters, &mut gs.outbox, cn, player, &reminder);
        if gate == Gate::Slain && !zoetje_start_practice_fight(gs, player) {
            zoetje_send_to_aston(gs, cn, player);
        }
        return true;
    }

    let message = render(&line.text);
    if step == ZOETJE_FLASK_STEP && !zoetje_give_flask(gs, player) {
        zoetje_send_to_aston(gs, cn, player);
        return true;
    }

    // Commit progress first: the room transfer re-enters this driver via NT_SEE.
    gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = step + 1;
    player::commands::resend_completion_data_for_character(gs, player);
    gs.characters[player].future3[ZOETJE_TUTORIAL_NEXT_TICK_IDX] = gs
        .globals
        .ticker
        .saturating_add(TICKS * line.delay_seconds.expect("validated delay") as i32);

    tell_line(&gs.characters, &mut gs.outbox, cn, player, line, &message);

    let room_ready = match step {
        ZOETJE_FLASK_STEP => zoetje_transfer_player(gs, player, ZOETJE_GARDEN_POS),
        ZOETJE_POTION_STEP => zoetje_start_practice_fight(gs, player),
        ZOETJE_SLAIN_STEP => zoetje_transfer_player(gs, player, ZOETJE_START_ROOM_POS),
        _ => true,
    };
    if !room_ready {
        zoetje_send_to_aston(gs, cn, player);
    }
    true
}

/// Handles nearby-player and manual-look notifications for Zoetje's tutorial.
///
/// # Arguments
///
/// * `gs` - Active game state containing Zoetje and nearby players.
/// * `cn` - Zoetje character index receiving the message.
/// * `msg_type` - Message type constant.
/// * `dat1` - First message payload value, normally the nearby/looked-at character.
/// * `_dat2` - Second message payload value.
/// * `_dat3` - Third message payload value.
/// * `_dat4` - Fourth message payload value.
///
/// # Returns
///
/// * `true` when a tutorial notification was handled, otherwise `false`.
pub fn npc_zoetje_msg(
    gs: &mut GameState,
    cn: usize,
    msg_type: i32,
    dat1: i32,
    _dat2: i32,
    _dat3: i32,
    _dat4: i32,
) -> bool {
    let player = dat1 as usize;
    if player == 0
        || player >= MAXCHARS
        || gs.characters[player].used != USE_ACTIVE
        || gs.characters[player].flags & CharacterFlags::Player.bits() == 0
    {
        return false;
    }

    if msg_type == i32::from(NT_LOOK) {
        return npc_zoetje_advance_tutorial(gs, cn, player, Some(Gate::Look), false);
    }

    if msg_type != i32::from(NT_SEE) {
        return false;
    }

    let step = gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX];
    if step >= ZOETJE_TUTORIAL_DONE_STEP {
        return false;
    }
    // The opening greeting fires as soon as she notices a newcomer.
    let throttled = step != 0
        && gs.globals.ticker < gs.characters[player].future3[ZOETJE_TUTORIAL_NEXT_TICK_IDX];

    npc_zoetje_advance_tutorial(gs, cn, player, None, throttled)
}

/// Returns the high-priority result for Malte's special NPC driver.
///
/// # Arguments
///
/// * `_character_id` - NPC character index, unused by this legacy hook.
///
/// # Returns
///
/// * Always `false`.
pub fn npc_malte_high(_character_id: usize) -> bool {
    false
}

/// Runs the low-priority scripted state machine for Malte's NPC driver.
///
/// # Arguments
///
/// * `gs` - Active game state containing Malte's script state.
/// * `cn` - Malte character index.
///
/// # Returns
///
/// * `true` when the script consumed the tick, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or the stored target character index is invalid.
pub fn npc_malte_low(gs: &mut GameState, cn: usize) -> bool {
    let ticker = gs.globals.ticker;
    let data_2 = gs.characters[cn].data[2];
    if ticker < data_2 {
        return false;
    }

    let co = gs.characters[cn].data[0] as usize;
    let state = gs.characters[cn].data[1];

    match state {
        0 => {
            let co_name = gs.characters[co].get_name().to_owned();
            let message = format!("Thank you so much for saving me, {}!", co_name);
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, &message);

            gs.characters[cn].data[2] = ticker + TICKS * 8;
            gs.characters[cn].data[1] += 1;
            gs.characters[cn].misc_action = DR_TURN as u16;
            gs.characters[cn].misc_target1 = u16::from(DX_DOWN);
        }
        1 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "Before the monsters caught me, I discovered that you need a coin to open certain doors down here.",
            );

            gs.characters[cn].data[2] = ticker + TICKS * 8;
            gs.characters[cn].data[1] += 1;
        }
        2 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "I found this part of the coin, and I heard that Damor in Aston has another one. Ask him for the 'Black Stronghold Coin'.",
            );

            if let Some(in_item) = crate::god::God::create_item(
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                763,
            ) {
                gs.characters[cn].citem = in_item as u32;
                gs.characters[cn].data[2] = ticker + TICKS * 5;
                gs.characters[cn].data[1] += 1;
                gs.characters[cn].misc_action = DR_GIVE as u16;
                gs.characters[cn].misc_target1 = co as u16;
                gs.items[in_item].carried = cn as u16;
            }
        }
        3 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "Shiva, the mage who creates all the monsters, has the third part of it.",
            );

            gs.characters[cn].data[2] = ticker + TICKS * 8;
            gs.characters[cn].data[1] += 1;
        }
        4 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "I have no idea where the other parts are.",
            );

            gs.characters[cn].data[2] = ticker + TICKS * 8;
            gs.characters[cn].data[1] += 1;
        }
        5 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "I will recall now. I have enough of this prison!",
            );

            let (cn_x, cn_y) = (gs.characters[cn].x, gs.characters[cn].y);
            EffectManager::fx_add_effect(
                &mut gs.effects,
                7,
                0,
                i32::from(cn_x),
                i32::from(cn_y),
                0,
            );

            gs.characters[cn].data[2] = ticker + TICKS * 6;
            gs.characters[cn].data[1] += 1;
        }
        6 => {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                "Good luck my friend. And thank you for freeing me!",
            );

            player::map::plr_map_remove(
                &mut gs.map,
                &mut gs.items,
                &mut gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                cn,
            );
            God::destroy_items(&mut gs.items, &mut gs.characters, cn);
            gs.characters[cn].used = USE_EMPTY;
        }
        _ => {}
    }

    false
}

/// # Arguments
///
/// * `characters` - Character table.
fn npc_malte_gotattack(characters: &mut [core::types::Character], cn: usize, co: usize) -> bool {
    let cn_team = characters[cn].data[42];
    let co_team = characters[co].data[42];

    if cn_team != co_team {
        let cc = characters[cn].attack_cn as usize;
        if cc == 0
            || crate::driver::npc_dist(&characters[cn], &characters[co])
                < crate::driver::npc_dist(&characters[cn], &characters[cc])
        {
            characters[cn].attack_cn = co as u16;
            characters[cn].goto_x = 0;
        }
    }

    true
}

/// Handles incoming messages for Malte's NPC driver.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Malte character index receiving the message.
/// * `msg_type` - Message type constant.
/// * `dat1` - First message payload value.
/// * `_dat2` - Second message payload value, currently unused.
/// * `_dat3` - Third message payload value, currently unused.
/// * `_dat4` - Fourth message payload value, currently unused.
///
/// # Returns
///
/// * `true` when the message was handled as actionable state, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or a message payload interpreted as a character index is invalid.
pub fn npc_malte_msg(
    characters: &mut [core::types::Character],
    cn: usize,
    msg_type: i32,
    dat1: i32,
    _dat2: i32,
    _dat3: i32,
    _dat4: i32,
) -> bool {
    match msg_type {
        x if x == i32::from(NT_GOTHIT) => npc_malte_gotattack(characters, cn, dat1 as usize),
        x if x == i32::from(NT_GOTMISS) => npc_malte_gotattack(characters, cn, dat1 as usize),
        x if x == i32::from(NT_DIDHIT) => false,
        x if x == i32::from(NT_DIDMISS) => false,
        x if x == i32::from(NT_DIDKILL) => false,
        x if x == i32::from(NT_GOTEXP) => false,
        x if x == i32::from(NT_SEEKILL) => false,
        x if x == i32::from(NT_SEEHIT) => false,
        x if x == i32::from(NT_SEEMISS) => false,
        x if x == i32::from(NT_GIVE) => false,
        x if x == i32::from(NT_SEE) => false,
        x if x == i32::from(NT_DIED) => false,
        x if x == i32::from(NT_SHOUT) => false,
        x if x == i32::from(NT_HITME) => false,
        _ => {
            let name = characters[cn].get_name().to_owned();
            log::warn!("Unknown NPC message for {} ({}): {}", cn, name, msg_type);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ZOETJE, ZOETJE_FALLBACK_POS, ZOETJE_FLASK_STEP, ZOETJE_POTION_STEP,
        ZOETJE_PRACTICE_ENEMY_LIFETIME, ZOETJE_PRACTICE_ENEMY_TEMPLATE, ZOETJE_SLAIN_STEP,
        ZOETJE_START_ROOM_POS, ZOETJE_TUTORIAL_DONE_STEP, ZOETJE_TUTORIAL_NEXT_TICK_IDX,
        ZOETJE_TUTORIAL_STEP_IDX, ZoetjeDialogue, npc_zoetje_low, npc_zoetje_msg,
        zoetje_action_gate_just_cleared, zoetje_player_in_practice_room,
        zoetje_practice_enemy_killed, zoetje_send_to_aston, zoetje_spawn_practice_enemy,
        zoetje_tutorial_step_for_client,
    };
    use crate::dialogue::{Gate, gate_satisfied};
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{
        CharacterFlags, DR_IDLE, DR_TURN, DX_DOWN, DX_UP, IT_FLASK, IT_HEALING_POTION,
        IT_RED_FLOWER, SERVER_MAPX, USE_ACTIVE, WN_BODY, WN_RHAND,
    };
    use core::constants::{HOME_MERCENARY_X, HOME_START_X, HOME_START_Y};
    use core::constants::{NT_LOOK, NT_SEE, TICKS};
    use core::quests::ZOETJE_DIALOGUE_YAML as ZOETJE_YAML;
    use core::traits::Class;

    #[test]
    fn zoetje_tutorial_dialogue_personalizes_greeting_and_class_weapon() {
        assert_eq!(
            ZOETJE.render(&ZOETJE.tutorial[0].text, "Ada", Class::Templar),
            "Ada, welcome to the Temple of Rebirth. You've come back to our lands- a familiar face, reborn as a stranger."
        );
        for (class, weapon) in [
            (Class::Harakim, "Harakim Dagger"),
            (Class::Mercenary, "Mercenary Sword"),
            (Class::Templar, "Templar Two-Handed Blade"),
        ] {
            assert!(
                ZOETJE
                    .render(&ZOETJE.tutorial[2].text, "Ada", class)
                    .contains(weapon)
            );
        }
    }

    #[test]
    fn zoetje_tutorial_gates_wait_on_player_actions() {
        assert_eq!(ZOETJE.tutorial[2].wait_for, Some(Gate::Look));
        assert_eq!(ZOETJE.tutorial[4].wait_for, Some(Gate::Equipped));
        assert_eq!(ZOETJE.tutorial[6].wait_for, Some(Gate::Potion));
        assert_eq!(ZOETJE.tutorial[7].wait_for, Some(Gate::Slain));
    }

    #[test]
    fn zoetje_rejects_invalid_scripts_before_gameplay() {
        for invalid in [
            format!("{ZOETJE_YAML}\nunknown: true"),
            ZOETJE_YAML.replace("{weapon}", "{unknown}"),
            ZOETJE_YAML.replace("wait_for: slain", "wait_for: look"),
            ZOETJE_YAML.replace("reminder_seconds: 30", ""),
            ZOETJE_YAML.replace("delay_seconds: 12", ""),
        ] {
            assert!(ZoetjeDialogue::parse(&invalid).is_err());
        }
    }

    #[test]
    fn zoetje_paces_lines_and_reminders_but_responds_immediately_to_look() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            let zoetje = place_zoetje(gs);
            let notify = |gs: &mut crate::game_state::GameState, event| {
                npc_zoetje_msg(gs, zoetje, i32::from(event), player as i32, 0, 0, 0)
            };
            assert!(notify(gs, NT_SEE));
            assert!(!notify(gs, NT_LOOK));
            assert!(!notify(gs, NT_SEE));
            gs.globals.ticker += 12 * TICKS;
            assert!(notify(gs, NT_SEE));
            gs.globals.ticker += 12 * TICKS;
            assert!(notify(gs, NT_SEE));
            assert_eq!(gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX], 2);
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_NEXT_TICK_IDX],
                gs.globals.ticker + 30 * TICKS
            );
            assert!(!notify(gs, NT_SEE));
            assert!(notify(gs, NT_LOOK));
            assert_eq!(gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX], 3);
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_TUTORIAL_DONE_STEP;
            assert!(!notify(gs, NT_SEE));
            assert!(!notify(gs, NT_LOOK));
        });
    }

    /// Places Zoetje at her world position and returns her character index.
    fn place_zoetje(gs: &mut crate::game_state::GameState) -> usize {
        let zoetje = 2;
        gs.characters[zoetje] = core::types::Character::default();
        gs.characters[zoetje].used = USE_ACTIVE;
        gs.characters[zoetje].x = 484;
        gs.characters[zoetje].y = 128;
        gs.characters[zoetje].data[25] = 4;
        gs.map[484 + 128 * SERVER_MAPX as usize].ch = zoetje as u32;
        zoetje
    }

    #[test]
    fn slaying_practice_enemy_returns_player_to_zoetje_without_rebinding_home() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            place_zoetje(gs);
            let (start_x, start_y) = ZOETJE_START_ROOM_POS;
            gs.characters[player].x = 498;
            gs.characters[player].y = 125;
            gs.characters[player].temple_x = start_x as u16;
            gs.characters[player].temple_y = start_y as u16;
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_SLAIN_STEP;

            zoetje_practice_enemy_killed(gs, 13, player);
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_SLAIN_STEP
            );

            zoetje_practice_enemy_killed(gs, ZOETJE_PRACTICE_ENEMY_TEMPLATE as u16, player);

            let ch = &gs.characters[player];
            assert_eq!(
                ch.future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_TUTORIAL_DONE_STEP
            );
            assert_eq!((ch.temple_x, ch.temple_y), (start_x as u16, start_y as u16));
            assert!((i32::from(ch.x) - start_x as i32).abs() <= 3);
            assert!((i32::from(ch.y) - start_y as i32).abs() <= 3);
        });
    }

    #[test]
    fn exit_portal_sends_player_to_aston_and_binds_home_there() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);

            let portal = 50;
            gs.items[portal] = core::types::Item::default();
            gs.items[portal].used = USE_ACTIVE;
            gs.items[portal].data[0] = 512;
            gs.items[portal].data[1] = 512;

            crate::driver::teleport3(gs, player, portal);

            let ch = &gs.characters[player];
            assert_eq!((ch.temple_x, ch.temple_y), (512, 512));
            assert_eq!((ch.tavern_x, ch.tavern_y), (512, 512));
            assert!((i32::from(ch.x) - 512).abs() <= 3 && (i32::from(ch.y) - 512).abs() <= 3);
        });
    }

    #[test]
    fn zoetje_sends_player_back_to_fight_after_leaving_practice_room() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            let zoetje = place_zoetje(gs);
            gs.characters[player].x = 484;
            gs.characters[player].y = 125;
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_SLAIN_STEP;
            gs.character_templates[ZOETJE_PRACTICE_ENEMY_TEMPLATE].used = USE_ACTIVE;

            assert!(npc_zoetje_msg(
                gs,
                zoetje,
                i32::from(NT_SEE),
                player as i32,
                0,
                0,
                0
            ));

            assert!(zoetje_player_in_practice_room(&gs.characters, player));
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_SLAIN_STEP
            );
            assert!(
                gs.characters.iter().any(|c| c.used == USE_ACTIVE
                    && usize::from(c.temp) == ZOETJE_PRACTICE_ENEMY_TEMPLATE)
            );
        });
    }

    #[test]
    fn zoetje_equipped_gate_requires_both_armor_and_weapon() {
        with_test_gs(|gs| {
            let player = 1;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;

            assert!(!gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Equipped
            ));

            gs.characters[player].worn[WN_BODY] = 10;
            assert!(!gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Equipped
            ));

            gs.characters[player].worn[WN_RHAND] = 11;
            assert!(gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Equipped
            ));
        });
    }

    #[test]
    fn zoetje_potion_gate_matches_carried_and_held_potions() {
        with_test_gs(|gs| {
            let player = 1;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;
            gs.items[20].temp = IT_HEALING_POTION as u16;
            gs.items[21].temp = IT_FLASK as u16;
            gs.items[22].temp = IT_RED_FLOWER as u16;

            assert!(!gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Potion
            ));

            gs.characters[player].item[3] = 21;
            gs.characters[player].item[4] = 22;
            assert!(!gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Potion
            ));

            gs.characters[player].item[5] = 20;
            assert!(gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Potion
            ));

            gs.characters[player].item[5] = 0;
            gs.characters[player].citem = 20;
            assert!(gate_satisfied(
                &gs.items,
                &gs.characters,
                player,
                Gate::Potion
            ));
        });
    }

    #[test]
    fn zoetje_action_gate_skips_timer_only_when_cleared() {
        with_test_gs(|gs| {
            let player = 1;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;

            assert!(!zoetje_action_gate_just_cleared(
                &gs.items,
                &gs.characters,
                player,
                0,
                Gate::Pause
            ));
            assert!(!zoetje_action_gate_just_cleared(
                &gs.items,
                &gs.characters,
                player,
                2,
                Gate::Look
            ));
            assert!(!zoetje_action_gate_just_cleared(
                &gs.items,
                &gs.characters,
                player,
                ZOETJE_FLASK_STEP,
                Gate::Equipped
            ));

            gs.characters[player].worn[WN_BODY] = 10;
            gs.characters[player].worn[WN_RHAND] = 11;
            assert!(zoetje_action_gate_just_cleared(
                &gs.items,
                &gs.characters,
                player,
                ZOETJE_FLASK_STEP,
                Gate::Equipped
            ));
        });
    }

    #[test]
    fn zoetje_flask_step_waits_on_timer_when_inventory_is_full() {
        with_test_gs(|gs| {
            let player = 1;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;
            gs.characters[player].worn[WN_BODY] = 10;
            gs.characters[player].worn[WN_RHAND] = 11;
            gs.characters[player].item.fill(30);

            assert!(!zoetje_action_gate_just_cleared(
                &gs.items,
                &gs.characters,
                player,
                ZOETJE_FLASK_STEP,
                Gate::Equipped
            ));
        });
    }

    #[test]
    fn zoetje_practice_enemy_spawns_passive_beside_player() {
        with_test_gs(|gs| {
            let player = 1;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;
            gs.characters[player].x = 10;
            gs.characters[player].y = 10;
            gs.map[10 + 10 * SERVER_MAPX as usize].ch = player as u32;

            let template = &mut gs.character_templates[ZOETJE_PRACTICE_ENEMY_TEMPLATE];
            *template = core::types::Character::default();
            template.used = USE_ACTIVE;
            template.flags = CharacterFlags::Respawn.bits();
            template.data[43] = 1;
            template.data[44] = 2;
            template.data[29] = 556556;
            template.set_name("Thief");

            let cc = zoetje_spawn_practice_enemy(gs, player).expect("enemy spawned");
            let enemy = &gs.characters[cc];

            assert_eq!(enemy.get_name(), "Thief");
            assert_eq!(enemy.flags & CharacterFlags::Respawn.bits(), 0);
            assert_eq!(enemy.data[43], 0);
            assert_eq!(enemy.data[44], 0);
            assert_eq!(enemy.data[29], 0);
            assert_eq!(enemy.data[64], ZOETJE_PRACTICE_ENEMY_LIFETIME);
            assert_ne!((enemy.x, enemy.y), (10, 10));
            assert!((i32::from(enemy.x) - 10).abs() <= 2 && (i32::from(enemy.y) - 10).abs() <= 2);
        });
    }

    #[test]
    fn tutorial_step_for_client_reports_left_once_home_moves() {
        let mut ch = core::types::Character::default();
        ch.temple_x = HOME_START_X as u16;
        ch.temple_y = HOME_START_Y as u16;
        ch.future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_POTION_STEP;
        assert_eq!(
            zoetje_tutorial_step_for_client(&ch),
            ZOETJE_POTION_STEP as u8
        );

        ch.temple_x = HOME_MERCENARY_X as u16;
        assert_eq!(
            zoetje_tutorial_step_for_client(&ch),
            core::server_commands::TUTORIAL_STEP_LEFT
        );
    }

    #[test]
    fn zoetje_send_to_aston_rebinds_home_and_ends_tutorial() {
        with_test_gs(|gs| {
            let (zoetje, player) = (2, 1);
            gs.characters[zoetje] = core::types::Character::default();
            gs.characters[zoetje].used = USE_ACTIVE;
            gs.characters[player] = core::types::Character::default();
            gs.characters[player].used = USE_ACTIVE;
            gs.characters[player].flags = CharacterFlags::Player.bits();
            gs.characters[player].x = 10;
            gs.characters[player].y = 10;
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = 6;
            gs.characters[player].set_name("Ada");

            zoetje_send_to_aston(gs, zoetje, player);

            let (x, y) = ZOETJE_FALLBACK_POS;
            let ch = &gs.characters[player];
            assert_eq!((ch.temple_x, ch.temple_y), (x as u16, y as u16));
            assert_eq!((ch.tavern_x, ch.tavern_y), (x as u16, y as u16));
            assert_eq!(
                ch.future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_TUTORIAL_DONE_STEP
            );
            assert!((i32::from(ch.x) - x as i32).abs() <= 3);
            assert!((i32::from(ch.y) - y as i32).abs() <= 3);
        });
    }

    #[test]
    fn zoetje_skips_the_equip_how_to_when_already_equipped() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            let zoetje = place_zoetje(gs);
            gs.item_templates[IT_FLASK].used = USE_ACTIVE;
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_FLASK_STEP - 1;
            let see = |gs: &mut crate::game_state::GameState| {
                npc_zoetje_msg(gs, zoetje, i32::from(NT_SEE), player as i32, 0, 0, 0)
            };

            assert!(see(gs));
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_FLASK_STEP
            );

            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_FLASK_STEP - 1;
            gs.characters[player].future3[ZOETJE_TUTORIAL_NEXT_TICK_IDX] = 0;
            gs.characters[player].worn[WN_BODY] = 10;
            gs.characters[player].worn[WN_RHAND] = 11;
            assert!(see(gs));
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_FLASK_STEP + 1
            );
        });
    }

    #[test]
    fn zoetje_flask_step_hands_over_one_flask_despite_transfer_renotify() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            let zoetje = 2;
            gs.item_templates[IT_FLASK].used = USE_ACTIVE;

            gs.characters[zoetje] = core::types::Character::default();
            gs.characters[zoetje].used = USE_ACTIVE;
            gs.characters[zoetje].x = 484;
            gs.characters[zoetje].y = 128;
            gs.characters[zoetje].data[25] = 4;
            gs.map[484 + 128 * SERVER_MAPX as usize].ch = zoetje as u32;

            gs.characters[player].worn[WN_BODY] = 10;
            gs.characters[player].worn[WN_RHAND] = 11;
            gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX] = ZOETJE_FLASK_STEP;

            // Landing in the garden re-notifies Zoetje through NT_SEE.
            assert!(npc_zoetje_msg(
                gs,
                zoetje,
                i32::from(NT_SEE),
                player as i32,
                0,
                0,
                0
            ));

            let flasks = gs.characters[player]
                .item
                .iter()
                .filter(|&&it| it != 0 && usize::from(gs.items[it as usize].temp) == IT_FLASK)
                .count();
            assert_eq!(flasks, 1);
            assert_eq!(
                gs.characters[player].future3[ZOETJE_TUTORIAL_STEP_IDX],
                ZOETJE_FLASK_STEP + 1
            );
        });
    }

    #[test]
    fn zoetje_low_turns_toward_resting_direction_then_stops() {
        with_test_gs(|gs| {
            let cn = 1;
            gs.characters[cn] = core::types::Character::default();
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].x = 484;
            gs.characters[cn].y = 128;
            gs.characters[cn].dir = DX_DOWN;
            gs.characters[cn].misc_action = DR_IDLE as u16;
            gs.characters[cn].data[30] = i32::from(DX_UP);

            assert!(npc_zoetje_low(&mut gs.characters, cn));
            assert_eq!(gs.characters[cn].misc_action, DR_TURN as u16);
            assert_eq!(gs.characters[cn].misc_target1, 484);
            assert_eq!(gs.characters[cn].misc_target2, 127);

            gs.characters[cn].dir = DX_UP;
            gs.characters[cn].misc_action = DR_IDLE as u16;
            assert!(!npc_zoetje_low(&mut gs.characters, cn));
            assert_eq!(gs.characters[cn].misc_action, DR_IDLE as u16);
        });
    }

    #[test]
    fn zoetje_low_does_nothing_without_a_resting_direction() {
        with_test_gs(|gs| {
            let cn = 1;
            gs.characters[cn] = core::types::Character::default();
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].x = 484;
            gs.characters[cn].y = 128;
            gs.characters[cn].dir = DX_DOWN;
            gs.characters[cn].misc_action = DR_IDLE as u16;
            gs.characters[cn].data[30] = 0;

            assert!(!npc_zoetje_low(&mut gs.characters, cn));
            assert_eq!(gs.characters[cn].misc_action, DR_IDLE as u16);
        });
    }
}
