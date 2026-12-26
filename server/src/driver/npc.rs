use crate::dialogue::{self, Event};
use crate::driver;
use crate::driver::skill::spell_immunity;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::player;
use crate::populate;
use crate::state::inventory::do_sort;
use crate::state::logging::{do_area_log, do_character_log, do_sayx};
use crate::state::stats::do_update_char;
use crate::state::visibility::{
    can_go, check_dlight, do_add_light, do_char_can_see, do_char_can_see_item,
};
use core::constants::*;
use core::skills;
use core::string_operations::c_string_to_str;
use core::types::Character;

// Helper functions

/// Returns the X offset for a given frustration value.
///
/// # Arguments
///
/// * `f` - Frustration value
///
/// # Returns
///
/// The X offset as an i32.
pub fn get_frust_x_off(f: i32) -> i32 {
    match f % 5 {
        0 => 0,
        1 => 1,
        2 => -1,
        3 => 2,
        4 => -2,
        _ => 0,
    }
}

/// Returns the Y offset for a given frustration value.
///
/// # Arguments
///
/// * `f` - Frustration value
///
/// # Returns
///
/// The Y offset as an i32.
pub fn get_frust_y_off(f: i32) -> i32 {
    match (f / 5) % 5 {
        0 => 0,
        1 => 1,
        2 => -1,
        3 => 2,
        4 => -2,
        _ => 0,
    }
}

/// Calculates the maximum of the absolute X or Y distance between two characters.
///
/// # Arguments
///
/// * `cn` - First character number (index)
/// * `co` - Second character number (index)
///
/// # Returns
///
/// The maximum of the absolute X or Y distance as i32.
pub fn npc_dist(cn: &Character, co: &Character) -> i32 {
    i32::from(std::cmp::max((cn.x - co.x).abs(), (cn.y - co.y).abs()))
}

// ****************************************************
// NPC Message Handling and AI Functions
// ****************************************************

/// Adds an enemy to the NPC's enemy list if conditions are met.
///
/// # Arguments
///
/// * `cn` - NPC character number
/// * `co` - Enemy character number
/// * `always` - If true, always add as enemy regardless of some conditions
///
/// # Returns
///
/// `true` if the enemy was added, `false` otherwise.
/// Pure eligibility check: whether an NPC should consider `co` as a potential enemy
/// based on group membership and relative power.
pub fn npc_should_consider_enemy(cn: &Character, co: &Character, always: bool) -> bool {
    // Same group -- never fight
    if cn.data[42] == co.data[42] {
        return false;
    }
    // Group 1 mobs shall not attack ghost companions
    if !always && cn.data[42] == 1 && (co.data[42] & 0x10000) != 0 {
        return false;
    }
    // Too weak relative to the target
    if !always && (cn.points_tot + 500) * 25 < co.points_tot {
        return false;
    }
    true
}

/// Handles the legacy `npc_add_enemy` NPC driver hook.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `always` - Value passed through to the legacy `npc_add_enemy` hook.
///
/// # Returns
///
/// * `true` when `npc_add_enemy` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_add_enemy` is outside the corresponding game-state collection.
pub fn npc_add_enemy(
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
    always: bool,
) -> bool {
    if !npc_should_consider_enemy(&characters[cn], &characters[co], always) {
        return false;
    }

    let ticker = globals.ticker;
    characters[cn].data[76] =
        i32::from(characters[co].x) + i32::from(characters[co].y) * SERVER_MAPX;
    characters[cn].data[77] = ticker;

    let cc = characters[cn].attack_cn;
    let d1 = if cc > 0 && usize::from(cc) < MAXCHARS {
        npc_dist(&characters[cn], &characters[cc as usize])
    } else {
        i32::MAX
    };
    let d2 = npc_dist(&characters[cn], &characters[co]);

    // Switching to a closer enemy (d1 > d2) used to be gated behind the
    // GF_CLOSEENEMY global flag (god `/closeenemy` toggle). It is now always on.
    if characters[cn].attack_cn == 0
        || d1 > d2
        || (d1 == d2
            && (cc == 0 || characters[cc as usize].attack_cn != cn as u16)
            && characters[co].attack_cn == cn as u16)
    {
        characters[cn].attack_cn = co as u16;
        characters[cn].goto_x = 0;
        characters[cn].data[58] = 2;
    }

    let idx = co as i32 | (helpers::char_id(&characters[co]) << 16);

    // Check if already in enemy list
    for n in 80..92 {
        if characters[cn].data[n] == idx {
            return false;
        }
    }

    // Shift enemy list and add new enemy
    for n in (81..92).rev() {
        characters[cn].data[n] = characters[cn].data[n - 1];
    }
    characters[cn].data[80] = idx;

    true
}

/// Handles the legacy `npc_is_enemy` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `co_idx` - Value passed through to the legacy `npc_is_enemy` hook.
///
/// # Returns
///
/// * `true` when `npc_is_enemy` reports that it handled the legacy action, otherwise `false`.
pub fn npc_is_enemy(cn: &Character, co: &Character, co_idx: usize) -> bool {
    let idx = co_idx as i32 | (helpers::char_id(co) << 16);

    for n in 80..92 {
        if cn.data[n] == idx {
            return true;
        }
    }
    false
}

/// Handles the legacy `npc_list_enemies` NPC driver hook.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `npc` - Value passed through to the legacy `npc_list_enemies` hook.
/// * `cn` - Character index executing this legacy driver hook.
///
/// # Returns
///
/// * `true` when `npc_list_enemies` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_list_enemies` is outside the corresponding game-state collection.
pub fn npc_list_enemies(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    npc: usize,
    cn: usize,
) -> bool {
    let npc_name = c_string_to_str(&characters[npc].name).to_owned();
    let mut enemies = Vec::new();

    for n in 80..92 {
        let cv = (characters[npc].data[n] & 0xFFFF) as usize;
        if cv > 0 && cv < MAXCHARS {
            enemies.push(c_string_to_str(&characters[cv].name).to_owned());
        }
    }

    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Green,
        &format!("Enemies of {}:", npc_name),
    );

    if enemies.is_empty() {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            "-none-",
        );
        false
    } else {
        for enemy_name in enemies {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Green,
                &format!("  {}", enemy_name),
            );
        }
        true
    }
}

/// Handles the legacy `npc_remove_enemy` NPC driver hook.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `npc` - Value passed through to the legacy `npc_remove_enemy` hook.
/// * `enemy` - Value passed through to the legacy `npc_remove_enemy` hook.
///
/// # Returns
///
/// * `true` when `npc_remove_enemy` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_remove_enemy` is outside the corresponding game-state collection.
pub fn npc_remove_enemy(
    characters: &mut [core::types::Character],
    npc: usize,
    enemy: usize,
) -> bool {
    let mut found = false;

    for n in 80..92 {
        if (characters[npc].data[n] & 0xFFFF) as usize == enemy {
            found = true;
        }
        if found {
            if n < 91 {
                characters[npc].data[n] = characters[npc].data[n + 1];
            } else {
                characters[npc].data[n] = 0;
            }
        }
    }

    found
}

/// Says one of an NPC's stock lines aloud, such as a combat cry.
///
/// A line from `npc_speech.yaml` for the NPC's template replaces the legacy
/// `Character.text[n]` slot, which still speaks for templates the file does not cover.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `npc` - Speaking NPC.
/// * `n` - Legacy text slot (0 killed, 1 new enemy, 3 dying, 4 calling for help,
///   5 answering help, 8 intruder warning).
/// * `name` - Name substituted for `{target}` (legacy `%s`). A YAML line that needs
///   a target is skipped without one.
///
/// # Panics
///
/// * Panics if `npc` is outside the character array.
pub fn npc_saytext_n(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    npc: usize,
    n: usize,
    name: Option<&str>,
) {
    let ch_npc = &characters[npc];

    if (ch_npc.flags & CharacterFlags::ShutUp.bits()) != 0 {
        return;
    }

    if n >= ch_npc.text.len() {
        return;
    }

    let text = if let Some(bark) = crate::npc_speech::speech(ch_npc.temp).and_then(|s| s.bark(n)) {
        let bark = bark.replace("{npc}", ch_npc.get_name());
        match name {
            Some(name) => bark.replace("{target}", name),
            None if bark.contains("{target}") => return,
            None => bark,
        }
    } else {
        let base_text = c_string_to_str(&ch_npc.text[n]);
        if base_text.is_empty() {
            return;
        }
        match name {
            Some(name_str) => base_text.replace("%s", name_str),
            None => base_text.to_owned(),
        }
    };

    let temp = ch_npc.temp;
    let talkative = ch_npc.data[71]; // CHD_TALKATIVE

    if temp == CT_COMPANION as u16 {
        if talkative == -10 {
            do_sayx(map, characters, outbox, npc, &text);
        }
    } else {
        do_sayx(map, characters, outbox, npc, &text);
    }
}

/// Renders a sacred-weapon guard's warning for the swords a player carries.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Guard; only `data[26] == 5` guards warn.
/// * `co` - Player being checked, including their depot.
///
/// # Returns
///
/// * The personalized `npc_speech.yaml` warning, or `None` when the guard does not
///   check or the player carries no sacred weapon.
fn sacred_weapon_warning(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
    co: usize,
) -> Option<String> {
    let guard = &characters[cn];
    if guard.data[26] != crate::npc_speech::SACRED_WEAPON_CHECK {
        return None;
    }
    let count = count_uniques(&characters[co], items);
    let warning = crate::npc_speech::speech(guard.temp)?.sacred_weapon(count.max(0) as usize)?;
    Some(
        warning
            .replace("{npc}", guard.get_name())
            .replace("{player}", characters[co].get_name()),
    )
}

/// Handles the legacy `npc_gotattack` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `_dam` - Value passed through to the legacy `npc_gotattack` hook.
///
/// # Returns
///
/// * `true` when `npc_gotattack` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_gotattack` is outside the corresponding game-state collection.
pub fn npc_gotattack(gs: &mut GameState, cn: usize, co: usize, _dam: i32) -> bool {
    gs.characters[cn].data[92] = TICKS * 60;

    let ticker = gs.globals.ticker;

    // Special handling for high alignment NPCs being attacked by players
    if co > 0
        && co < MAXCHARS
        && (gs.characters[co].flags & CharacterFlags::Player.bits()) != 0
        && gs.characters[cn].alignment == 10000
        && (gs.characters[cn].get_name() != "Peacekeeper"
            || gs.characters[cn].a_hp < i32::from(gs.characters[cn].hp[5]) * 500)
        && gs.characters[cn].data[70] < ticker
    {
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            "Skua! Protect the innocent! Send me a Peacekeeper!",
        );
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
            0,
        );
        gs.characters[cn].data[70] = ticker + (TICKS * 60);

        let cc = God::create_char(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &gs.character_templates,
            80,
            true,
        );
        if let Some(cc) = cc
            && cc > 0
            && cc < MAXCHARS as i32
        {
            let cc = cc as usize;
            gs.characters[cc].temp = CT_COMPANION as u16;
            gs.characters[cc].data[42] = 65536 + cn as i32;
            gs.characters[cc].data[59] = 65536 + cn as i32;
            gs.characters[cc].data[24] = 0;
            gs.characters[cc].data[36] = 0;
            gs.characters[cc].data[43] = 0;
            gs.characters[cc].data[80] = co as i32 | (helpers::char_id(&gs.characters[co]) << 16);
            gs.characters[cc].data[63] = cn as i32;
            gs.characters[cc].data[64] = ticker + 120 * TICKS;
            gs.characters[cc].data[70] = ticker + (TICKS * 60);

            gs.characters[cc].set_name("Shadow of Peace");
            gs.characters[cc].set_reference("Shadow of Peace");
            gs.characters[cc].set_description("You see a Shadow of Peace.");

            if !God::drop_char_fuzzy(
                gs,
                cc,
                gs.characters[co].x as usize,
                gs.characters[co].y as usize,
            ) {
                God::destroy_items(&mut gs.items, &mut gs.characters, cc);
                gs.characters[cc].used = 0;
            }
        }
    }

    // Help request for good aligned characters
    if gs.characters[cn].alignment > 1000
        && gs.characters[cn].data[70] < ticker
        && gs.characters[cn].a_mana < i32::from(gs.characters[cn].mana[5]) * 333
    {
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            "Skua! Help me!",
        );
        gs.characters[cn].data[70] = ticker + (TICKS * 60 * 2);
        gs.characters[cn].a_mana = i32::from(gs.characters[cn].mana[5]) * 1000;
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
            0,
        );
    }

    // Shout for help
    if gs.characters[cn].data[52] != 0
        && gs.characters[cn].a_hp < i32::from(gs.characters[cn].hp[5]) * 666
        && gs.characters[cn].data[55] + (TICKS * 60) < ticker
    {
        gs.characters[cn].data[54] = 0;
        gs.characters[cn].data[55] = ticker;
        if co < MAXCHARS {
            let co_name = gs.characters[co].get_name().to_owned();
            npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                4,
                Some(&co_name),
            );
        }
        gs.do_npc_shout(
            cn,
            i32::from(NT_SHOUT),
            cn as i32,
            gs.characters[cn].data[52],
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
        );
    }

    // Can't see attacker - panic mode
    let character_can_see = do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    );
    if co >= MAXCHARS || character_can_see == 0 {
        gs.characters[cn].data[78] = ticker + (TICKS * 30);
        return true;
    }

    // Fight back
    if co < MAXCHARS {
        let co_name = gs.characters[co].get_name().to_owned();
        let cn_name = gs.characters[cn].get_name().to_owned();
        if npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, true) {
            npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                1,
                Some(&co_name),
            );
            log::info!(
                "NPC {} ({}) added {} ({}) to enemy list for attacking",
                cn,
                cn_name,
                co,
                co_name
            );
        }
    }

    true
}

/// Handles the legacy `npc_gothit` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `dam` - Value passed through to the legacy `npc_gothit` hook.
///
/// # Returns
///
/// * `true` when `npc_gothit` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_gothit` is outside the corresponding game-state collection.
pub fn npc_gothit(gs: &mut GameState, cn: usize, co: usize, dam: i32) -> bool {
    npc_gotattack(gs, cn, co, dam)
}

/// Handles the legacy `npc_gotmiss` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_gotmiss` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_gotmiss` is outside the corresponding game-state collection.
pub fn npc_gotmiss(gs: &mut GameState, cn: usize, co: usize) -> bool {
    npc_gotattack(gs, cn, co, 0)
}

/// Handles the legacy `npc_didhit` NPC driver hook.
///
/// # Arguments
///
/// * `_cn` - Character index reserved for this legacy driver hook.
/// * `_co` - Value passed through to the legacy `npc_didhit` hook.
/// * `_dam` - Value passed through to the legacy `npc_didhit` hook.
///
/// # Returns
///
/// * `true` when `npc_didhit` reports that it handled the legacy action, otherwise `false`.
pub fn npc_didhit(_cn: usize, _co: usize, _dam: i32) -> bool {
    false
}

/// Handles the legacy `npc_didmiss` NPC driver hook.
///
/// # Arguments
///
/// * `_cn` - Character index reserved for this legacy driver hook.
/// * `_co` - Value passed through to the legacy `npc_didmiss` hook.
///
/// # Returns
///
/// * `true` when `npc_didmiss` reports that it handled the legacy action, otherwise `false`.
pub fn npc_didmiss(_cn: usize, _co: usize) -> bool {
    false
}

/// Handles the legacy `npc_killed` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index executing this legacy driver hook.
/// * `cc` - Secondary character index for this hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_killed` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_killed` is outside the corresponding game-state collection.
pub fn npc_killed(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    cc: usize,
    co: usize,
) -> bool {
    if characters[cn].attack_cn == co as u16 {
        characters[cn].attack_cn = 0;
    }
    characters[cn].data[76] = 0;
    characters[cn].data[77] = 0;
    characters[cn].data[78] = 0;

    let idx = co as i32 | (helpers::char_id(&characters[co]) << 16);

    for n in 80..92 {
        if characters[cn].data[n] == idx {
            if cn == cc && co < MAXCHARS {
                let co_name = characters[co].get_name().to_owned();
                npc_saytext_n(map, characters, outbox, cn, 0, Some(&co_name));
                characters[cn].data[n] = 0;
            } else {
                characters[cn].data[n] = 0;
            }
            return true;
        }
    }

    false
}

/// Handles the legacy `npc_didkill` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_didkill` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_didkill` is outside the corresponding game-state collection.
pub fn npc_didkill(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) -> bool {
    npc_killed(map, characters, outbox, cn, cn, co)
}

/// Handles the legacy `npc_gotexp` NPC driver hook.
///
/// # Arguments
///
/// * `_cn` - Character index reserved for this legacy driver hook.
/// * `_amount` - Value passed through to the legacy `npc_gotexp` hook.
///
/// # Returns
///
/// * `true` when `npc_gotexp` reports that it handled the legacy action, otherwise `false`.
pub fn npc_gotexp(_cn: usize, _amount: i32) -> bool {
    false
}

/// Handles the legacy `npc_seekill` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index executing this legacy driver hook.
/// * `cc` - Secondary character index for this hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_seekill` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_seekill` is outside the corresponding game-state collection.
pub fn npc_seekill(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    cc: usize,
    co: usize,
) -> bool {
    npc_killed(map, characters, outbox, cn, cc, co)
}

/// Handles the legacy `npc_seeattack` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `cc` - Secondary character index for this hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_seeattack` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_seeattack` is outside the corresponding game-state collection.
pub fn npc_seeattack(gs: &mut GameState, cn: usize, cc: usize, co: usize) -> bool {
    gs.characters[cn].data[92] = TICKS * 60;

    let cn_can_see_co = do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    );
    let cn_can_see_cc = do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        cc,
    );

    if cn_can_see_co == 0 || cn_can_see_cc == 0 {
        return true; // Processed - can't see participants
    }

    // Prevent fight mode logic
    if gs.characters[cn].data[24] != 0 {
        let diff = (gs.characters[cc].alignment - 50) - gs.characters[co].alignment;
        let (ret, c2, c3) = if diff <= 0 {
            if gs.characters[cn].data[24] > 0 {
                (
                    npc_add_enemy(&mut gs.characters, &gs.globals, cn, cc, true),
                    cc,
                    co,
                )
            } else {
                (
                    npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, true),
                    co,
                    cc,
                )
            }
        } else {
            if gs.characters[cn].data[24] > 0 {
                (
                    npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, true),
                    co,
                    cc,
                )
            } else {
                (
                    npc_add_enemy(&mut gs.characters, &gs.globals, cn, cc, true),
                    cc,
                    co,
                )
            }
        };

        if ret {
            let c2_name = gs.characters[c2].get_name().to_owned();
            let c3_name = gs.characters[c3].get_name().to_owned();
            npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                1,
                Some(&c2_name),
            );
            log::info!(
                "NPC {} added {} to enemy list for attacking {}",
                cn,
                c2_name,
                c3_name
            );
        }
        return true;
    }

    // Protect character by template
    if gs.characters[cn].data[31] != 0
        && gs.characters[co].temp == gs.characters[cn].data[31] as u16
    {
        if npc_add_enemy(&mut gs.characters, &gs.globals, cn, cc, true) {
            let cc_name = gs.characters[cc].get_name().to_owned();
            let co_name = gs.characters[co].get_name().to_owned();
            npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                1,
                Some(&cc_name),
            );
            log::info!(
                "NPC {} added {} to enemy list for attacking {} (protect char)",
                cn,
                cc_name,
                co_name
            );
        }
        if gs.characters[cn].data[65] == 0 {
            gs.characters[cn].data[65] = co as i32;
        }
    }

    // Protect character by number (CHD_MASTER)
    if gs.characters[cn].data[63] != 0 {
        if co == gs.characters[cn].data[63] as usize {
            if npc_add_enemy(&mut gs.characters, &gs.globals, cn, cc, true) {
                let cc_name = gs.characters[cc].get_name().to_owned();
                let co_name = gs.characters[co].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&cc_name),
                );
                log::info!(
                    "NPC {} added {} to enemy list for attacking {} (protect char)",
                    cn,
                    cc_name,
                    co_name
                );
            }
            if gs.characters[cn].data[65] == 0 {
                gs.characters[cn].data[65] = co as i32;
            }
        }
        if cc == gs.characters[cn].data[63] as usize {
            if npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, true) {
                let co_name = gs.characters[co].get_name().to_owned();
                let cc_name = gs.characters[cc].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&co_name),
                );
                log::info!(
                    "NPC {} added {} to enemy list for being attacked by {} (protect char)",
                    cn,
                    co_name,
                    cc_name
                );
            }
            if gs.characters[cn].data[65] == 0 {
                gs.characters[cn].data[65] = cc as i32;
            }
        }
    }

    // Protect by group (CHD_HELPGROUP)
    if gs.characters[cn].data[59] != 0 {
        if gs.characters[cn].data[59] == gs.characters[co].data[42] {
            if npc_add_enemy(&mut gs.characters, &gs.globals, cn, cc, true) {
                let cc_name = gs.characters[cc].get_name().to_owned();
                let co_name = gs.characters[co].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&cc_name),
                );
                log::info!(
                    "NPC {} added {} to enemy list for attacking {} (protect group)",
                    cn,
                    cc_name,
                    co_name
                );
            }
            if gs.characters[cn].data[65] == 0 {
                gs.characters[cn].data[65] = co as i32;
            }
        }
        if gs.characters[cn].data[59] == gs.characters[cc].data[42] {
            if npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, true) {
                let co_name = gs.characters[co].get_name().to_owned();
                let cc_name = gs.characters[cc].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&co_name),
                );
                log::info!(
                    "NPC {} added {} to enemy list for being attacked by {} (protect group)",
                    cn,
                    co_name,
                    cc_name
                );
            }
            if gs.characters[cn].data[65] == 0 {
                gs.characters[cn].data[65] = cc as i32;
            }
        }
    }

    // If one of the participants is my companion and its master is me, register the helper index
    if gs.characters[co].temp == core::constants::CT_COMPANION as u16
        && gs.characters[co].data[63] == cn as i32
        && gs.characters[cn].data[65] == 0
    {
        gs.characters[cn].data[65] = co as i32;
    }

    if gs.characters[cc].temp == core::constants::CT_COMPANION as u16
        && gs.characters[cc].data[63] == cn as i32
        && gs.characters[cn].data[65] == 0
    {
        gs.characters[cn].data[65] = cc as i32;
    }

    false
}

/// Handles the legacy `npc_seehit` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `cc` - Secondary character index for this hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_seehit` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_seehit` is outside the corresponding game-state collection.
pub fn npc_seehit(gs: &mut GameState, cn: usize, cc: usize, co: usize) -> bool {
    if npc_seeattack(gs, cn, cc, co) {
        return true;
    }
    if npc_see(gs, cn, cc) {
        return true;
    }
    if npc_see(gs, cn, co) {
        return true;
    }
    false
}

/// Handles the legacy `npc_seemiss` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `cc` - Secondary character index for this hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_seemiss` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_seemiss` is outside the corresponding game-state collection.
pub fn npc_seemiss(gs: &mut GameState, cn: usize, cc: usize, co: usize) -> bool {
    if npc_seeattack(gs, cn, cc, co) {
        return true;
    }
    if npc_see(gs, cn, cc) {
        return true;
    }
    if npc_see(gs, cn, co) {
        return true;
    }
    false
}

fn wanted_item(npc: &Character) -> i32 {
    core::quests::wanted_item(npc.temp, npc.data[49])
}

/// Return a hand-in or its replacement to the cursor when the backpack is full.
///
/// # Arguments
/// * `gs` - Active world.
/// * `owner` - Receiving character.
/// * `item` - Detached item.
///
/// # Returns
/// * Whether the item was placed.
fn give_or_hold(gs: &mut GameState, owner: usize, item: usize) -> bool {
    let ch = &mut gs.characters[owner];
    if ch.get_next_inventory_slot().is_none() && ch.citem == 0 {
        ch.citem = item as u32;
        gs.items[item].carried = owner as u16;
        ch.set_do_update_flags();
        return true;
    }
    God::give_character_item(gs, owner, item)
}

/// Handles the legacy `npc_give` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `in_item` - Value passed through to the legacy `npc_give` hook.
/// * `money` - Value passed through to the legacy `npc_give` hook.
///
/// # Returns
///
/// * `true` when `npc_give` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_give` is outside the corresponding game-state collection.
pub fn npc_give(gs: &mut GameState, cn: usize, co: usize, in_item: usize, money: i32) -> bool {
    // If giver is a player/usurp, set active timer; otherwise ensure group active
    if (gs.characters[co].flags & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
        != 0
    {
        gs.characters[cn].data[92] = TICKS * 60;
    } else if !gs.characters[cn].group_active() {
        return false;
    }

    if in_item == 0 && money != 0 {
        // NPC doesn't take money
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            "I don't take money from you!",
        );
        gs.characters[co].gold += money;
        gs.characters[cn].gold -= money;
    } else if in_item != 0 && !accept_turn_in(gs, cn, co, in_item, cn) {
        if i32::from(gs.items[in_item].temp) != wanted_item(&gs.characters[cn]) {
            dialogue::interact(gs, cn, co, Event::WrongItem);
        }
        // Not accepted - return item to giver
        if God::take_from_char(&mut gs.items, &mut gs.characters, in_item, cn)
            && !give_or_hold(gs, co, in_item)
        {
            give_or_hold(gs, cn, in_item);
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            co,
            core::types::FontColor::Green,
            &format!(
                "{} did not accept the {}.\n",
                gs.characters[cn].get_name(),
                gs.items[in_item].get_name().to_owned()
            ),
        );
    }

    false
}

/// Attempts an auto turn-in of `in_item` (currently in `co`'s inventory) to NPC `cn`.
/// Mirrors the acceptance branches of `npc_give` but operates on items still held by the player
/// instead of items already transferred onto the NPC by `do_give`.
///
/// # Arguments
///
/// * `cn` - NPC character index.
/// * `co` - Player/usurp character index carrying the item.
/// * `in_item` - Item index to evaluate.
///
/// # Returns
///
/// * `true` when the item was accepted and consumed; `false` when the NPC would not take it.
pub fn npc_sight_turn_in(gs: &mut GameState, cn: usize, co: usize, in_item: usize) -> bool {
    accept_turn_in(gs, cn, co, in_item, co)
}

/// Apply the same acceptance and rewards for a manual transfer or automatic sight.
///
/// # Arguments
/// * `gs` - Active world.
/// * `cn` - Recipient NPC.
/// * `co` - Player offering the item.
/// * `in_item` - Offered item index.
/// * `owner` - NPC after a manual give, player during sight processing.
///
/// # Returns
/// * Whether the offer was accepted.
fn accept_turn_in(gs: &mut GameState, cn: usize, co: usize, in_item: usize, owner: usize) -> bool {
    let wanted = wanted_item(&gs.characters[cn]);
    if in_item == 0 || wanted == 0 || i32::from(gs.items[in_item].temp) != wanted {
        return false;
    }

    let quest = crate::quest_completion::find_by_npc_temp(gs.characters[cn].temp);
    let turn = quest.and_then(|q| q.turn_in);
    let base = turn.map_or(gs.characters[cn].data[50] as usize, |t| t.skill);
    let skill_nr = dialogue::offered_skill(&gs.characters[co], base);
    if skill_nr >= gs.characters[co].skill.len() {
        log::error!("Invalid skill {skill_nr} configured for NPC {cn}");
        return false;
    }
    if quest.map_or_else(
        || skill_nr != 0 && gs.characters[co].skill[skill_nr][0] != 0,
        |q| dialogue::finished(q, &gs.characters[co], skill_nr),
    ) {
        if owner == cn {
            dialogue::interact(gs, cn, co, Event::Greeting);
        }
        return false;
    }
    if (quest.is_some() || skill_nr != 0)
        && !God::take_from_char(&mut gs.items, &mut gs.characters, in_item, owner)
    {
        log::error!("Cannot take quest item {in_item} from character {owner}");
        return false;
    }
    if let Some(q) = quest {
        crate::quest_completion::set_quest_bit(gs, co, 1, q.id);
        dialogue::interact(
            gs,
            cn,
            co,
            Event::Accepted {
                skill: skill_nr,
                sighted: owner == co,
            },
        );
        gs.items[in_item].used = core::constants::USE_EMPTY;
        let reward = dialogue::Reward {
            skill: skill_nr,
            exp: turn.map_or(0, |t| t.exp),
        };
        dialogue::grant_after_speech(gs, cn, co, reward);
        if skill_nr != 0 || gs.characters[cn].temp != 518 {
            return true;
        }
        gs.characters[co].data[43] += 1;
        gs.characters[co].set_do_update_flags();
        do_area_log(
            &gs.map,
            &gs.characters,
            &mut gs.outbox,
            cn,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
            core::types::FontColor::Yellow,
            &format!(
                "The Cityguard is impressed by {}'s deed.\n",
                gs.characters[co].get_name()
            ),
        );
        return true;
    }

    if skill_nr != 0 {
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            &format!("Now I'll teach you {}.", skills::get_skill_name(skill_nr)),
        );
        let reward = dialogue::Reward {
            skill: skill_nr,
            exp: gs.characters[cn].data[51],
        };
        dialogue::grant(gs, co, reward);
        gs.items[in_item].used = core::constants::USE_EMPTY;
        return true;
    }

    // Return-gift branch.
    let give_temp = gs.characters[cn].data[66];
    if give_temp != 0 {
        let Some(new_item) = God::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            give_temp as usize,
        ) else {
            log::error!("Could not create exchange item {give_temp} for NPC {cn}");
            return false;
        };
        if !God::take_from_char(&mut gs.items, &mut gs.characters, in_item, owner) {
            gs.items[new_item].used = USE_EMPTY;
            log::error!("Cannot take exchange item {in_item} from character {owner}");
            return false;
        }
        if !give_or_hold(gs, co, new_item) {
            gs.items[new_item].used = USE_EMPTY;
            give_or_hold(gs, owner, in_item);
            return false;
        }
        gs.items[in_item].used = core::constants::USE_EMPTY;
        if !dialogue::interact(
            gs,
            cn,
            co,
            Event::Accepted {
                skill: 0,
                sighted: owner == co,
            },
        ) {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                &format!(
                    "Here is your {} in exchange.",
                    c_string_to_str(&gs.item_templates[give_temp as usize].reference).to_owned()
                ),
            );
        }
        return true;
    }

    // Riddle-giver branch.
    let ar = gs.characters[cn].data[72];
    if gs.characters[co].is_player()
        && (core::constants::RIDDLE_MIN_AREA..=core::constants::RIDDLE_MAX_AREA).contains(&ar)
    {
        let idx = (ar - core::constants::RIDDLE_MIN_AREA) as usize;
        let still = crate::lab9::lab9_get_guesser(&gs.lab9, idx);
        if still != 0 && still as usize != co {
            {
                let message = &format!(
                    "I'm still riddling {}; please come back later!\n",
                    gs.characters[still as usize].get_name().to_owned()
                );
                do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
            };
            return false;
        }
        if !God::take_from_char(&mut gs.items, &mut gs.characters, in_item, owner) {
            log::error!("Cannot take riddle item {in_item} from character {owner}");
            return false;
        }
        gs.items[in_item].used = core::constants::USE_EMPTY;
        dialogue::interact(
            gs,
            cn,
            co,
            Event::Accepted {
                skill: 0,
                sighted: owner == co,
            },
        );
        crate::lab9::lab9_pose_riddle(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            &mut gs.lab9,
            cn,
            co,
        );
        return true;
    }

    if owner == cn {
        return true;
    }
    // Generic sight acceptance with no special reward.
    God::take_from_char(&mut gs.items, &mut gs.characters, in_item, co);
    gs.items[in_item].used = core::constants::USE_EMPTY;
    true
}

/// Scans the visible player `co`'s citem and inventory slots for any quest item NPC `cn` would
/// accept, and performs an auto sight-based turn-in for the first matching item found.
///
/// # Arguments
///
/// * `cn` - NPC character index.
/// * `co` - Player/usurp character index to scan.
///
/// # Returns
///
/// * `true` if a quest item was accepted (caller should stop further sight processing).
pub fn npc_scan_player_items(gs: &mut GameState, cn: usize, co: usize) -> bool {
    // Only bother when this NPC has a quest-item requirement configured.
    if (gs.characters[co].flags & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
        == 0
    {
        return false;
    }

    let wanted = wanted_item(&gs.characters[cn]);
    if wanted == 0 {
        return false;
    }

    let ch = &gs.characters[co];
    let item = std::iter::once(ch.citem)
        .chain(ch.item.iter().copied())
        .find(|&id| {
            id != 0
                && gs
                    .items
                    .get(id as usize)
                    .is_some_and(|it| i32::from(it.temp) == wanted)
        });
    item.is_some_and(|id| npc_sight_turn_in(gs, cn, co, id as usize))
}

/// Handles the legacy `npc_died` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_died` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_died` is outside the corresponding game-state collection.
pub fn npc_died(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) -> bool {
    // Mirror C++ behavior: chance = characters[cn].data[48]
    let chance = characters[cn].data[48];
    if chance != 0 && co > 0 {
        // random 0..99 < chance
        let roll = helpers::random_mod_i32(100);
        if roll < chance {
            let co_name = if co < MAXCHARS {
                characters[co].get_name().to_owned()
            } else {
                String::new()
            };
            npc_saytext_n(
                map,
                characters,
                outbox,
                cn,
                3,
                if co_name.is_empty() {
                    None
                } else {
                    Some(&co_name)
                },
            );
        }
        return true;
    }
    false
}

/// Handles the legacy `npc_shout` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `code` - Value passed through to the legacy `npc_shout` hook.
/// * `x` - Target x coordinate.
/// * `y` - Target y coordinate.
///
/// # Returns
///
/// * `true` when `npc_shout` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_shout` is outside the corresponding game-state collection.
pub fn npc_shout(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    code: i32,
    x: i32,
    y: i32,
) -> bool {
    if characters[cn].data[53] != 0 && characters[cn].data[53] == code {
        characters[cn].data[92] = TICKS * 60;
        characters[cn].data[54] = x + y * SERVER_MAPX;
        characters[cn].data[55] = globals.ticker;

        let co_name = if co < MAXCHARS {
            characters[co].get_name().to_owned()
        } else {
            String::new()
        };

        npc_saytext_n(
            map,
            characters,
            outbox,
            cn,
            5,
            if co_name.is_empty() {
                None
            } else {
                Some(&co_name)
            },
        );

        // Cancel current actions
        characters[cn].goto_x = 0;
        characters[cn].misc_action = 0;

        return true;
    }
    false
}

/// Handles the legacy `npc_hitme` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `see_map` - Per-character visibility caches.
/// * `vis` - Global visibility scratch state.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_hitme` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_hitme` is outside the corresponding game-state collection.
pub fn npc_hitme(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &[core::types::Character],
    globals: &core::types::Global,
    see_map: &mut [core::types::SeeMap],
    vis: &mut crate::state::visibility::VisScratch,
    cn: usize,
    co: usize,
) -> bool {
    let cn_can_see_co = do_char_can_see(map, items, characters, globals, see_map, vis, cn, co);

    if cn_can_see_co == 0 {
        return true;
    }

    let _data_26 = characters[cn].data[26];

    // TODO: Implement trap logic
    false
}

/// Handles the legacy `npc_msg` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `msg_type` - Message type constant being handled.
/// * `dat1` - First legacy message payload value.
/// * `dat2` - Second legacy message payload value.
/// * `dat3` - Third legacy message payload value.
/// * `dat4` - Fourth legacy message payload value.
///
/// # Returns
///
/// * `true` when `npc_msg` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_msg` is outside the corresponding game-state collection.
pub fn npc_msg(
    gs: &mut GameState,
    cn: usize,
    msg_type: i32,
    dat1: i32,
    dat2: i32,
    dat3: i32,
    dat4: i32,
) -> bool {
    // Terrified NPCs (Soul Reflection) ignore everything that would make them
    // pick a fight; they only stay awake so the flee logic keeps running.
    if npc_fear_source(&gs.characters[cn], &gs.items).is_some()
        && [
            NT_GOTHIT, NT_GOTMISS, NT_SEE, NT_SEEHIT, NT_SEEMISS, NT_SHOUT, NT_HITME,
        ]
        .iter()
        .any(|&nt| i32::from(nt) == msg_type)
    {
        gs.characters[cn].data[92] = TICKS * 60;
        return true;
    }

    // Check for special driver
    let special_driver = gs.characters[cn].data[25];

    if special_driver != 0 {
        return match special_driver {
            1 => driver::npc_stunrun_msg(
                &gs.map,
                &gs.items,
                &mut gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                cn,
                msg_type as u8,
                dat1,
                dat2,
                dat3,
                dat4,
            ),
            2 => driver::npc_cityattack_msg(
                &gs.map,
                &gs.items,
                &mut gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                cn,
                msg_type,
                dat1,
                dat2,
                dat3,
                dat4,
            ),
            3 => driver::npc_malte_msg(&mut gs.characters, cn, msg_type, dat1, dat2, dat3, dat4),
            4 => driver::npc_zoetje_msg(gs, cn, msg_type, dat1, dat2, dat3, dat4),
            _ => {
                log::error!("Unknown special driver {} for {}", special_driver, cn);
                false
            }
        };
    }

    match msg_type {
        x if x == i32::from(NT_GOTHIT) => npc_gothit(gs, cn, dat1 as usize, dat2),
        x if x == i32::from(NT_GOTMISS) => npc_gotmiss(gs, cn, dat1 as usize),
        x if x == i32::from(NT_DIDHIT) => npc_didhit(cn, dat1 as usize, dat2),
        x if x == i32::from(NT_DIDMISS) => npc_didmiss(cn, dat1 as usize),
        x if x == i32::from(NT_DIDKILL) => npc_didkill(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            dat1 as usize,
        ),
        x if x == i32::from(NT_GOTEXP) => npc_gotexp(cn, dat1),
        x if x == i32::from(NT_SEEKILL) => npc_seekill(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            dat1 as usize,
            dat2 as usize,
        ),
        x if x == i32::from(NT_SEEHIT) => npc_seehit(gs, cn, dat1 as usize, dat2 as usize),
        x if x == i32::from(NT_SEEMISS) => npc_seemiss(gs, cn, dat1 as usize, dat2 as usize),
        x if x == i32::from(NT_GIVE) => npc_give(gs, cn, dat1 as usize, dat2 as usize, dat3),
        x if x == i32::from(NT_SEE) => npc_see(gs, cn, dat1 as usize),
        x if x == i32::from(NT_DIED) => npc_died(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            dat1 as usize,
        ),
        x if x == i32::from(NT_SHOUT) => npc_shout(
            &gs.map,
            &mut gs.characters,
            &gs.globals,
            &mut gs.outbox,
            cn,
            dat1 as usize,
            dat2,
            dat3,
            dat4,
        ),
        x if x == i32::from(NT_HITME) => npc_hitme(
            &gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            cn,
            dat1 as usize,
        ),
        _ => {
            log::error!("Unknown NPC message for {}: {}", cn, msg_type);
            false
        }
    }
}

// ****************************************************
// Spell and Combat Functions
// ****************************************************

/// Handles the legacy `get_spellcost` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `spell` - Value passed through to the legacy `get_spellcost` hook.
///
/// # Returns
///
/// * Value produced by the legacy `get_spellcost` implementation.
pub fn get_spellcost(cn: &Character, spell: usize) -> i32 {
    i32::from(match spell {
        skills::SK_BLAST => cn.skill[skills::SK_BLAST][5] / 5,
        skills::SK_IDENT => 50,
        skills::SK_CURSE => 35,
        // TODO: Brian left this at 35 to reduce casting opportunity for enemy NPCs, cost used will still be 15 12/23/26
        skills::SK_BLESS => 35,
        skills::SK_ENHANCE => 15,
        skills::SK_PROTECT => 15,
        skills::SK_LIGHT => 5,
        skills::SK_STUN => 20,
        skills::SK_HEAL => 25,
        skills::SK_GHOST => 45,
        skills::SK_MSHIELD => 25,
        skills::SK_RECALL => 15,
        _ => 255, // Originally was 9999 which is invalid for a u8
    })
}

/// Handles the legacy `spellflag` NPC driver hook.
///
/// # Arguments
///
/// * `spell` - Value passed through to the legacy `spellflag` hook.
///
/// # Returns
///
/// * Value produced by the legacy `spellflag` implementation.
pub fn spellflag(spell: usize) -> u32 {
    match spell {
        skills::SK_LIGHT => SP_LIGHT,
        skills::SK_PROTECT => SP_PROTECT,
        skills::SK_ENHANCE => SP_ENHANCE,
        skills::SK_BLESS => SP_BLESS,
        skills::SK_HEAL => SP_HEAL,
        skills::SK_CURSE => SP_CURSE,
        skills::SK_STUN => SP_STUN,
        skills::SK_DISPEL => SP_DISPEL,
        _ => 0,
    }
}

/// Handles the legacy `npc_check_target` NPC driver hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `x` - Target x coordinate.
/// * `y` - Target y coordinate.
///
/// # Returns
///
/// * `true` when `npc_check_target` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_check_target` is outside the corresponding game-state collection.
pub fn npc_check_target(
    map: &[core::types::Map],
    items: &[core::types::Item],
    x: usize,
    y: usize,
) -> bool {
    if x < 1 || x >= SERVER_MAPX as usize || y < 1 || y >= SERVER_MAPY as usize {
        return false;
    }

    let m = x + y * SERVER_MAPX as usize;

    let map_item = if map[m].it == 0 {
        None
    } else {
        Some(items[map[m].it as usize])
    };

    if map_item.is_none() {
        return false;
    }

    let map_item = map_item.unwrap();
    !(map[m].flags
        & (u64::from(core::constants::MF_MOVEBLOCK) | u64::from(core::constants::MF_NOMONST))
        != 0
        || map[m].ch != 0
        || map[m].to_ch != 0
        || (map_item.flags & ItemFlags::IF_MOVEBLOCK.bits() != 0 && map_item.driver != 2))
}

/// Handles the legacy `npc_is_stunned` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `items` - Value passed through to the legacy `npc_is_stunned` hook.
///
/// # Returns
///
/// * `true` when `npc_is_stunned` reports that it handled the legacy action, otherwise `false`.
pub fn npc_is_stunned(cn: &Character, items: &[core::types::Item]) -> bool {
    for n in 0..20 {
        let active_spell = cn.spell[n];
        if active_spell != 0 && items[active_spell as usize].temp == skills::SK_STUN as u16 {
            return true;
        }
    }

    false
}

/// Returns the character an NPC is fleeing from because of Soul Reflection.
///
/// Soul Reflection attaches an [`skills::SK_SOUL_REFLECTION2`] spell item to
/// every routed NPC and records the caster index in `data[0]`.
///
/// # Arguments
///
/// * `cn` - NPC to inspect.
/// * `items` - Global item table holding the NPC's spell items.
///
/// # Returns
///
/// * `Some(caster)` while the fear effect is active, otherwise `None`.
pub fn npc_fear_source(cn: &Character, items: &[core::types::Item]) -> Option<usize> {
    cn.spell[..20]
        .iter()
        .map(|&in_| in_ as usize)
        .find(|&in_| in_ != 0 && items[in_].temp == skills::SK_SOUL_REFLECTION2 as u16)
        .map(|in_| items[in_].data[0] as usize)
}

/// How far (in tiles) a terrified NPC tries to run per flee leg.
const FEAR_FLEE_STEPS: [i32; 3] = [6, 4, 2];

/// Compass directions in rotational order, used to fan out flee candidates.
const FEAR_DIRS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

/// Drives a terrified NPC away from the character that frightened it.
///
/// Drops the NPC's current target and, unless its current destination already
/// leads away from `src`, picks a free tile up to six steps away whose
/// Chebyshev distance to `src` is larger than the NPC's current distance.
/// Directions are tried straight away from `src` first, then fanning out.
/// A cornered NPC keeps no destination and simply cowers in place.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Terrified NPC index.
/// * `src` - Character index the NPC is fleeing from.
///
/// # Panics
///
/// * Panics if `cn` is outside the character table.
pub fn npc_flee_from(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    src: usize,
) {
    characters[cn].attack_cn = 0;
    characters[cn].skill_nr = 0;
    characters[cn].data[58] = 2;
    if characters[cn].a_end > 10000 && characters[cn].mode != 2 {
        characters[cn].mode = 2;
        do_update_char(characters, cn);
    }

    let x = i32::from(characters[cn].x);
    let y = i32::from(characters[cn].y);
    let (sx, sy) = if src != 0 && src < MAXCHARS && characters[src].used != USE_EMPTY {
        (i32::from(characters[src].x), i32::from(characters[src].y))
    } else {
        (x, y)
    };
    let dist_to_src = |tx: i32, ty: i32| (tx - sx).abs().max((ty - sy).abs());
    let current = dist_to_src(x, y);

    let goto_x = i32::from(characters[cn].goto_x);
    if goto_x != 0 && dist_to_src(goto_x, i32::from(characters[cn].goto_y)) > current {
        return;
    }
    characters[cn].goto_x = 0;
    characters[cn].goto_y = 0;

    let away = ((x - sx).signum(), (y - sy).signum());
    let base = FEAR_DIRS
        .iter()
        .position(|&d| d == away)
        .unwrap_or_else(|| helpers::random_mod_usize(FEAR_DIRS.len()));
    // Randomise which side of the straight line is tried first so blocked
    // NPCs don't all pile into the same corner.
    let sign = if helpers::random_mod_i32(2) == 0 {
        1
    } else {
        -1
    };

    for steps in FEAR_FLEE_STEPS {
        for rot in [0, sign, -sign, 2 * sign, -2 * sign] {
            let (dx, dy) = FEAR_DIRS[(base as i32 + rot).rem_euclid(8) as usize];
            let (tx, ty) = (x + dx * steps, y + dy * steps);
            if tx < 1 || ty < 1 || tx >= SERVER_MAPX || ty >= SERVER_MAPY {
                continue;
            }
            if dist_to_src(tx, ty) <= current {
                continue;
            }
            let m = (tx + ty * SERVER_MAPX) as usize;
            if map[m].flags & u64::from(MF_NOMONST) != 0
                || !player::commands::plr_check_target(map, items, m)
            {
                continue;
            }
            characters[cn].goto_x = tx as u16;
            characters[cn].goto_y = ty as u16;
            return;
        }
    }
}

/// Handles the legacy `npc_is_blessed` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `items` - Value passed through to the legacy `npc_is_blessed` hook.
///
/// # Returns
///
/// * `true` when `npc_is_blessed` reports that it handled the legacy action, otherwise `false`.
pub fn npc_is_blessed(cn: &Character, items: &[core::types::Item]) -> bool {
    for n in 0..20 {
        let active_spell = cn.spell[n];
        if active_spell != 0 && items[active_spell as usize].temp == skills::SK_BLESS as u16 {
            return true;
        }
    }

    false
}

/// Pure pre-condition check: whether an NPC can consider casting `spell` on `co`
/// based on character flags, skill availability, and spell-specific feasibility.
///
/// # Arguments
///
/// * `cn` - Character index used by this function.
/// * `co` - Target or counterpart character index used by this function.
/// * `spell` - Value passed to `npc_spell_preconditions_met`.
///
/// # Returns
///
/// * `true` when `npc_spell_preconditions_met` succeeds or the condition is met, otherwise `false`.
pub fn npc_spell_preconditions_met(cn: &Character, co: &Character, spell: usize) -> bool {
    if cn.flags & CharacterFlags::NoMagic.bits() != 0 {
        return false;
    }
    if co.used != core::constants::USE_ACTIVE {
        return false;
    }
    if co.flags & CharacterFlags::Body.bits() != 0 {
        return false;
    }
    if cn.skill[spell][0] == 0 {
        return false;
    }
    if co.flags & CharacterFlags::Stoned.bits() != 0 {
        return false;
    }
    if spell == skills::SK_BLAST
        && (i32::from(cn.skill[skills::SK_BLAST][5]) - i32::from(co.armor)) < 10
    {
        return false;
    }
    if spell == skills::SK_CURSE
        && 10 * i32::from(cn.skill[skills::SK_CURSE][5])
            / i32::from(std::cmp::max(1, co.skill[skills::SK_RESIST][5]))
            < 7
    {
        return false;
    }
    if spell == skills::SK_STUN
        && 10 * i32::from(cn.skill[skills::SK_STUN][5])
            / i32::from(std::cmp::max(1, co.skill[skills::SK_RESIST][5]))
            < 5
    {
        return false;
    }
    true
}

/// Handles the legacy `npc_try_spell` NPC driver hook.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `spell` - Value passed through to the legacy `npc_try_spell` hook.
///
/// # Returns
///
/// * `true` when `npc_try_spell` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_try_spell` is outside the corresponding game-state collection.
pub fn npc_try_spell(
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    cn: usize,
    co: usize,
    spell: usize,
) -> bool {
    if !npc_spell_preconditions_met(&characters[cn], &characters[co], spell) {
        return false;
    }

    let mut should_return_false_early = false;
    for n in 0..20 {
        let item_index = characters[cn].spell[n];
        if item_index == 0 {
            continue;
        }
        if items[item_index as usize].temp as usize == skills::SK_BLAST {
            should_return_false_early = true;
            break;
        }
    }
    if should_return_false_early {
        return false;
    }

    let mana = characters[cn].a_mana / 1000;

    // C++ logic: scan target's active spells; if we find the same spell with
    // sufficient power and still > 50% duration remaining, we do NOT cast it again.
    let mut found = false;
    for n in 0..20 {
        let item_index = characters[co].spell[n];
        if item_index == 0 {
            continue;
        }

        let should_break = items[item_index as usize].temp as usize == spell
            && items[item_index as usize].power + 10
                >= spell_immunity(
                    i32::from(characters[cn].skill[spell][5]),
                    i32::from(characters[co].skill[skills::SK_IMMUN][5]),
                ) as u32
            && items[item_index as usize].active > items[item_index as usize].duration / 2;

        if should_break {
            found = true;
            break;
        }
    }

    // Match C++: only cast if such a spell was NOT found on the target.
    if !found {
        let tmp = spellflag(spell);

        if mana >= get_spellcost(&characters[cn], spell)
            && characters[co].data[96] as u32 & tmp == 0
        {
            characters[cn].skill_nr = spell as u16;
            characters[cn].skill_target1 = co as u16;
            characters[co].data[96] |= tmp as i32;
            // Match C++ parameter semantics: effect[11].data[0]=target character id,
            // effect[11].data[1]=spellflag bitmask to clear later.
            EffectManager::fx_add_effect(effects, 11, 8, co as i32, tmp as i32, 0);
            return true;
        }
    }

    false
}

/// Handles the legacy `npc_can_spell` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `spell` - Value passed through to the legacy `npc_can_spell` hook.
///
/// # Returns
///
/// * `true` when `npc_can_spell` reports that it handled the legacy action, otherwise `false`.
pub fn npc_can_spell(cn: &Character, co: &Character, spell: usize) -> bool {
    if cn.a_mana / 1000 < get_spellcost(cn, spell) {
        return false;
    }
    if cn.skill[spell][0] == 0 {
        return false;
    }
    if co.skill[spell][5] > cn.skill[spell][5] {
        return false;
    }
    true
}

/// Handles the legacy `npc_quaff_potion` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `itemp` - Value passed through to the legacy `npc_quaff_potion` hook.
/// * `stemp` - Value passed through to the legacy `npc_quaff_potion` hook.
///
/// # Returns
///
/// * `true` when `npc_quaff_potion` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_quaff_potion` is outside the corresponding game-state collection.
pub fn npc_quaff_potion(gs: &mut GameState, cn: usize, itemp: i32, stemp: i32) -> bool {
    for n in 0..20 {
        let item_index = gs.characters[cn].spell[n];

        if item_index == 0 {
            continue;
        }

        if i32::from(gs.items[item_index as usize].temp) == stemp {
            return false;
        }
    }

    // Find potion and quaff it
    let mut should_quaff = false;
    let mut name = String::new();
    let mut item_index = 0usize;
    for n in 0..40 {
        let idx = gs.characters[cn].item[n];

        if idx == 0 {
            continue;
        }

        if gs.items[idx as usize].temp == itemp as u16 {
            should_quaff = true;
            name = gs.items[idx as usize].get_name().to_owned();
            item_index = idx as usize;
            break;
        }
    }

    if !should_quaff {
        return false;
    }

    do_area_log(
        &gs.map,
        &gs.characters,
        &mut gs.outbox,
        cn,
        0,
        i32::from(gs.characters[cn].x),
        i32::from(gs.characters[cn].y),
        core::types::FontColor::Yellow,
        &format!("The {} uses a {}.\n", gs.characters[cn].get_name(), name),
    );

    driver::use_driver(gs, cn, item_index, true);

    true
}

/// Handles the legacy `die_companion` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `die_companion` is outside the corresponding game-state collection.
pub fn die_companion(gs: &mut GameState, cn: usize) {
    EffectManager::fx_add_effect(
        &mut gs.effects,
        7,
        0,
        i32::from(gs.characters[cn].x),
        i32::from(gs.characters[cn].y),
        0,
    );
    God::destroy_items(&mut gs.items, &mut gs.characters, cn);
    gs.characters[cn].gold = 0;

    gs.do_character_killed(cn, 0, false);
}

// ****************************************************
// High Priority NPC Driver
// ****************************************************

/// Handles the legacy `npc_driver_high` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
///
/// # Returns
///
/// * `true` when `npc_driver_high` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_driver_high` is outside the corresponding game-state collection.
pub fn npc_driver_high(gs: &mut GameState, cn: usize) -> bool {
    if let Some(src) = npc_fear_source(&gs.characters[cn], &gs.items) {
        npc_flee_from(&gs.map, &gs.items, &mut gs.characters, cn, src);
        return true;
    }

    // Check for special driver
    let special_driver = gs.characters[cn].data[25];
    if special_driver != 0 {
        return match special_driver {
            1 => driver::npc_stunrun_high(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                cn,
            ),
            2 => driver::npc_cityattack_high(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                cn,
            ),
            3 => driver::npc_malte_high(cn),
            4 => driver::npc_zoetje_high(cn),
            _ => {
                log::error!("Unknown special driver {} for {}", special_driver, cn);
                false
            }
        };
    }

    let ticker = gs.globals.ticker;
    let _flags = gs.globals.flags;

    // reset panic mode if expired
    if gs.characters[cn].data[78] < ticker {
        gs.characters[cn].data[78] = 0;
    }

    // self destruct
    let mut do_die = false;
    let d64 = gs.characters[cn].data[64];
    if d64 != 0 {
        if d64 < (TICKS * 60 * 15) {
            gs.characters[cn].data[64] = d64 + ticker;
        }
        if gs.characters[cn].data[64] < ticker {
            // NPC should self-destruct
            do_die = true;
        }
    }
    if do_die {
        do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, "Free!");
        God::destroy_items(&mut gs.items, &mut gs.characters, cn);
        player::map::plr_map_remove(
            &mut gs.map,
            &mut gs.items,
            &mut gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            cn,
        );
        gs.characters[cn].used = USE_EMPTY;
        npc_remove_enemy(&mut gs.characters, cn, 0);
        return true;
    }

    // Count down master-no-see timer for player ghost companions
    let temp = gs.characters[cn].temp;
    let data64 = gs.characters[cn].data[64];
    let is_body = gs.characters[cn].flags & CharacterFlags::Body.bits() != 0;
    if temp == CT_COMPANION as u16 && data64 == 0 && !is_body {
        let co = gs.characters[cn].data[CHD_MASTER];
        let master_ok = {
            let co_usize = co as usize;
            if co_usize >= gs.characters.len() {
                false
            } else {
                // Kindred Spirit lets a master keep two companions at once,
                // tracked in separate slots; either one is a valid link.
                gs.characters[co_usize].used != USE_EMPTY
                    && (gs.characters[co_usize].data[CHD_COMPANION] == cn as i32
                        || gs.characters[co_usize].data[CHD_COMPANION2] == cn as i32)
            }
        };
        if !master_ok {
            log::warn!("{} killed for bad master({})", cn, co);
            die_companion(gs, cn);
            return true;
        }

        let should_self_destruct = gs.globals.ticker > gs.characters[cn].data[98];
        if should_self_destruct {
            let co = gs.characters[cn].data[CHD_MASTER] as usize;
            if co < gs.characters.len() {
                gs.characters[co].luck -= 1;
            }
            log::info!("{} Self-destructed because of neglect by master", cn);
            die_companion(gs, cn);
            return true;
        }
    }

    // Count down riddle timeout for riddle givers
    let area_of_knowledge = gs.characters[cn].data[72];
    if (core::constants::RIDDLE_MIN_AREA..=core::constants::RIDDLE_MAX_AREA)
        .contains(&area_of_knowledge)
    {
        crate::lab9::lab9_tick_riddle_timeout(&mut gs.characters, &mut gs.outbox, &mut gs.lab9, cn);
    }

    // heal us if we're hurt

    let a_hp = gs.characters[cn].a_hp;
    let hp5 = gs.characters[cn].hp[5];
    if a_hp < i32::from(hp5) * 600
        && npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_HEAL,
        )
    {
        return true;
    }

    // donate/destroy citem if that's our job
    let citem = gs.characters[cn].citem as usize;
    let donate_dest = gs.characters[cn].data[47];
    if citem != 0 && donate_dest != 0 {
        let it = &gs.items[citem];
        let take_action = it.damage_state != 0
            || (it.flags & ItemFlags::IF_SHOPDESTROY.bits() != 0)
            || (it.flags & ItemFlags::IF_DONATE.bits() == 0);
        if take_action {
            gs.items[citem].used = USE_EMPTY;
            gs.characters[cn].citem = 0;
        } else {
            // reset ages/damage
            gs.items[citem].current_age[0] = 0;
            gs.items[citem].current_age[1] = 0;
            gs.items[citem].current_damage = 0;
            God::donate_item(
                &mut gs.map,
                &mut gs.items,
                &gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                citem,
                donate_dest,
            );
            gs.characters[cn].citem = 0;
        }
    }

    // donate item[39]
    let it39 = gs.characters[cn].item[39] as usize;
    let donate_dest = gs.characters[cn].data[47];
    if it39 != 0 && donate_dest != 0 {
        let it = &gs.items[it39];
        let take_action = it.damage_state != 0
            || (it.flags & ItemFlags::IF_SHOPDESTROY.bits() != 0)
            || (it.flags & ItemFlags::IF_DONATE.bits() == 0);
        if take_action {
            gs.items[it39].used = USE_EMPTY;
            gs.characters[cn].citem = 0;
        } else {
            gs.items[it39].current_age[0] = 0;
            gs.items[it39].current_age[1] = 0;
            gs.items[it39].current_damage = 0;
            God::donate_item(
                &mut gs.map,
                &mut gs.items,
                &gs.characters,
                &gs.globals,
                &mut gs.see_map,
                &mut gs.vis,
                it39,
                donate_dest,
            );
            gs.characters[cn].item[39] = 0;
        }
    }

    // generic spell management
    let a_mana = gs.characters[cn].a_mana;
    let med_skill = gs.characters[cn].skill[skills::SK_MEDIT][0];
    if a_mana > i32::from(gs.characters[cn].mana[5]) * 850 && med_skill != 0 {
        if a_mana > 75000
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                cn,
                skills::SK_BLESS,
            )
        {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_PROTECT,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_MSHIELD,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_ENHANCE,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_BLESS,
        ) {
            return true;
        }
    }

    // generic endurance management (mode switching)
    let data58 = gs.characters[cn].data[58];
    let a_end = gs.characters[cn].a_end;
    if data58 > 1 && a_end > 10000 {
        if gs.characters[cn].mode != 2 {
            gs.characters[cn].mode = 2;
            do_update_char(&mut gs.characters, cn);
        }
    } else if data58 == 1 && a_end > 10000 {
        if gs.characters[cn].mode != 1 {
            gs.characters[cn].mode = 1;
            do_update_char(&mut gs.characters, cn);
        }
    } else {
        if gs.characters[cn].mode != 0 {
            gs.characters[cn].mode = 0;
            do_update_char(&mut gs.characters, cn);
        }
    }

    // create light
    let data62 = gs.characters[cn].data[62];
    let _data58 = gs.characters[cn].data[58];
    if data62 > _data58 {
        let cx = gs.characters[cn].x as usize;
        let cy = gs.characters[cn].y as usize;
        let light = check_dlight(&gs.map, &gs.globals, cx, cy);
        let idx = cx + cy * SERVER_MAPX as usize;
        let map_light = gs.map[idx].light;
        if light < 20
            && map_light < 20
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                cn,
                skills::SK_LIGHT,
            )
        {
            return true;
        }
    }

    // make sure protected character survives

    let co = gs.characters[cn].data[63] as usize;
    if co != 0 {
        let a_hp = gs.characters[co].a_hp;
        let hp5 = gs.characters[co].hp[5];
        if a_hp < i32::from(hp5) * 600
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_HEAL,
            )
        {
            return true;
        }
    }

    // help friend
    let co = gs.characters[cn].data[65] as usize;
    if co != 0 {
        let cc = gs.characters[co].attack_cn as usize;

        if gs.characters[cn].a_mana
            > (get_spellcost(&gs.characters[cn], skills::SK_BLESS) * 2
                + get_spellcost(&gs.characters[cn], skills::SK_PROTECT)
                + get_spellcost(&gs.characters[cn], skills::SK_ENHANCE))
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                cn,
                skills::SK_BLESS,
            )
        {
            return true;
        }

        if gs.characters[co].a_hp < i32::from(gs.characters[co].hp[5]) * 600
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_HEAL,
            )
        {
            return true;
        }

        if !npc_can_spell(&gs.characters[co], &gs.characters[cn], skills::SK_PROTECT)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_PROTECT,
            )
        {
            return true;
        }
        if !npc_can_spell(&gs.characters[co], &gs.characters[cn], skills::SK_ENHANCE)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_ENHANCE,
            )
        {
            return true;
        }
        if !npc_can_spell(&gs.characters[co], &gs.characters[cn], skills::SK_BLESS)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_BLESS,
            )
        {
            return true;
        }

        if cc != 0
            && gs.characters[co].a_hp < i32::from(gs.characters[co].hp[5]) * 650
            && npc_is_enemy(&gs.characters[cn], &gs.characters[cc], cc)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                cc,
                skills::SK_BLAST,
            )
        {
            return true;
        }
        gs.characters[cn].data[65] = 0;
    }

    // generic fight-magic management
    let co = gs.characters[cn].attack_cn as usize;
    let in_fight = co != 0 || gs.characters[cn].data[78] != 0;
    if in_fight {
        if npc_quaff_potion(gs, cn, 833, 254) {
            return true;
        }
        if npc_quaff_potion(gs, cn, 267, 254) {
            return true;
        }

        if co != 0
            && (gs.characters[cn].a_hp < i32::from(gs.characters[cn].hp[5]) * 600
                || helpers::random_mod_i32(10) == 0)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_BLAST,
            )
        {
            return true;
        }

        if co != 0
            && gs.globals.ticker > gs.characters[cn].data[75]
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_STUN,
            )
        {
            gs.characters[cn].data[75] = gs.globals.ticker
                + i32::from(gs.characters[cn].skill[skills::SK_STUN][5])
                + TICKS * 8;
            return true;
        }

        if gs.characters[cn].a_mana > 75000
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                cn,
                skills::SK_BLESS,
            )
        {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_PROTECT,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_MSHIELD,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_ENHANCE,
        ) {
            return true;
        }
        if npc_try_spell(
            &gs.items,
            &mut gs.characters,
            &mut gs.effects,
            cn,
            cn,
            skills::SK_BLESS,
        ) {
            return true;
        }
        if co != 0
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_CURSE,
            )
        {
            return true;
        }
        if co != 0
            && gs.globals.ticker > gs.characters[cn].data[74] + (TICKS * 10)
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_GHOST,
            )
        {
            gs.characters[cn].data[74] = gs.globals.ticker;
            return true;
        }

        if co != 0
            && gs.characters[co].armor + 5 > gs.characters[cn].weapon
            && npc_try_spell(
                &gs.items,
                &mut gs.characters,
                &mut gs.effects,
                cn,
                co,
                skills::SK_BLAST,
            )
        {
            return true;
        }
    }

    // did we panic?
    if gs.characters[cn].data[78] != 0
        && gs.characters[cn].attack_cn == 0
        && gs.characters[cn].goto_x == 0
    {
        let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
        let rx = helpers::random_mod_i32(10);
        let ry = helpers::random_mod_i32(10);
        gs.characters[cn].goto_x = (i32::from(x) + 5 - rx) as u16;
        gs.characters[cn].goto_y = (i32::from(y) + 5 - ry) as u16;
        return true;
    }

    // are we on protect and want to follow our master?
    let co = gs.characters[cn].data[69] as usize;
    if gs.characters[cn].attack_cn == 0
        && co != 0
        && driver::follow_driver(
            &gs.map,
            &gs.items,
            &mut gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            cn,
            co,
        )
    {
        let (cn_x, cn_y, co_y) = (
            gs.characters[cn].x,
            gs.characters[cn].y,
            gs.characters[co].y,
        );
        let dist = (cn_x - co_y).abs() + (cn_y - co_y).abs();
        gs.characters[cn].data[58] = if dist > 6 { 2 } else { 1 };
        return true;
    }

    // don't scan if we don't use the information
    if gs.characters[cn].data[41] == 0 && gs.characters[cn].data[47] == 0 {
        return false;
    }

    // save some work
    if gs.characters[cn].data[41] != 0 && gs.characters[cn].misc_action == DR_USE as u16 {
        return false;
    }
    if gs.characters[cn].data[47] != 0 && gs.characters[cn].misc_action == DR_PICKUP as u16 {
        return false;
    }
    if gs.characters[cn].data[47] != 0 && gs.characters[cn].misc_action == DR_USE as u16 {
        return false;
    }

    // scan nearby map for items of interest
    let ch_pos = (gs.characters[cn].x, gs.characters[cn].y);
    // indoor detection
    let indoor1 = {
        let idx = ch_pos.0 as usize + ch_pos.1 as usize * SERVER_MAPX as usize;
        (gs.map[idx].flags & u64::from(MF_INDOORS)) != 0
    };
    let min_y = std::cmp::max(i32::from(ch_pos.1) - 8, 1) as usize;
    let max_y = std::cmp::min(i32::from(ch_pos.1) + 8, SERVER_MAPY - 1) as usize;
    let min_x = std::cmp::max(i32::from(ch_pos.0) - 8, 1) as usize;
    let max_x = std::cmp::min(i32::from(ch_pos.0) + 8, SERVER_MAPX - 1) as usize;

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let m = x + y * SERVER_MAPX as usize;
            let map_it = gs.map[m].it as usize;
            if map_it == 0 {
                continue;
            }

            let indoor2 = (gs.map[m].flags & u64::from(MF_INDOORS)) != 0;
            let it_temp = i32::from(gs.items[map_it].temp);

            if it_temp == gs.characters[cn].data[41] {
                // check active and light conditions - TODO: check actual map light/dlight
                let active = gs.items[map_it].active;
                if active == 0 {
                    gs.characters[cn].misc_action = DR_USE as u16;
                    gs.characters[cn].misc_target1 = x as u16;
                    gs.characters[cn].misc_target2 = y as u16;
                    gs.characters[cn].goto_x = 0u16;
                    gs.characters[cn].data[58] = 1;
                    return true;
                }
                // TODO: handle case when active and dlight > 200 and !indoor2
            }

            if gs.characters[cn].data[47] != 0 && indoor1 == indoor2 {
                let flags = gs.items[map_it].flags;
                if flags & ItemFlags::IF_TAKE.bits() != 0 {
                    let (ch_x, ch_y) = (
                        i32::from(gs.characters[cn].x),
                        i32::from(gs.characters[cn].y),
                    );
                    let can_reach = can_go(
                        &gs.map,
                        &gs.items,
                        &mut gs.vis,
                        ch_x,
                        ch_y,
                        x as i32,
                        y as i32,
                    ) != 0;
                    let can_see = do_char_can_see_item(
                        &gs.map,
                        &gs.items,
                        &gs.characters,
                        &gs.globals,
                        &mut gs.see_map,
                        &mut gs.vis,
                        cn,
                        map_it,
                    ) != 0;

                    if can_reach && can_see && it_temp != 18 {
                        gs.characters[cn].misc_action = DR_PICKUP as u16;
                        gs.characters[cn].misc_target1 = x as u16;
                        gs.characters[cn].misc_target2 = y as u16;
                        gs.characters[cn].goto_x = 0u16;
                        gs.characters[cn].data[58] = 1;
                        return true;
                    }
                }
                if gs.items[map_it].driver == 7 {
                    let (ch_x, ch_y) = (
                        i32::from(gs.characters[cn].x),
                        i32::from(gs.characters[cn].y),
                    );
                    let can_reach = can_go(
                        &gs.map,
                        &gs.items,
                        &mut gs.vis,
                        ch_x,
                        ch_y,
                        x as i32,
                        y as i32,
                    ) != 0;
                    let can_see = do_char_can_see_item(
                        &gs.map,
                        &gs.items,
                        &gs.characters,
                        &gs.globals,
                        &mut gs.see_map,
                        &mut gs.vis,
                        cn,
                        map_it,
                    ) != 0;

                    if can_reach && can_see && x + 1 < SERVER_MAPX as usize {
                        let map_idx = x + 1 + y * SERVER_MAPX as usize;
                        let is_empty = gs.map[map_idx].it == 0;

                        if is_empty
                            && player::commands::plr_check_target(&gs.map, &gs.items, map_idx)
                            && let Some(in2) = God::create_item(
                                &mut gs.items,
                                &gs.item_templates,
                                &mut gs.characters,
                                18,
                            )
                        {
                            gs.items[in2].carried = cn as u16;
                            gs.characters[cn].citem = in2 as u32;
                            gs.characters[cn].misc_action = DR_DROP as u16;
                            gs.characters[cn].misc_target1 = (x + 1) as u16;
                            gs.characters[cn].misc_target2 = y as u16;
                            gs.characters[cn].goto_x = 0u16;
                            gs.characters[cn].data[58] = 1;
                            return true;
                        }
                    }
                }
            }
        }
    }

    false
}

// ****************************************************
// Low Priority NPC Driver
// ****************************************************

/// Handles the legacy `npc_driver_low` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_driver_low` is outside the corresponding game-state collection.
pub fn npc_driver_low(gs: &mut GameState, cn: usize) {
    // A cornered, terrified NPC cowers instead of patrolling or returning to
    // its last known enemy position.
    if npc_fear_source(&gs.characters[cn], &gs.items).is_some() {
        return;
    }

    // Check for special driver
    let special_driver = gs.characters[cn].data[25];

    if special_driver != 0 {
        match special_driver {
            1 => {
                driver::npc_stunrun_low(cn);
            }
            2 => {
                driver::npc_cityattack_low(&gs.map, &gs.items, &mut gs.characters, &gs.globals, cn);
            }
            3 => {
                driver::npc_malte_low(gs, cn);
            }
            4 => {
                driver::npc_zoetje_low(&mut gs.characters, cn);
            }
            _ => {
                log::error!("Unknown special driver {} for {}", special_driver, cn);
            }
        }
        return;
    }

    let ticker = gs.globals.ticker;

    // Handle action results
    if gs.characters[cn].last_action == ERR_SUCCESS as i8 {
        gs.characters[cn].data[36] = 0;
    } else if gs.characters[cn].last_action == ERR_FAILED as i8 {
        gs.characters[cn].data[36] += 1;
    }

    // Did someone call help? - high prio
    let (data_55, data_54) = (gs.characters[cn].data[55], gs.characters[cn].data[54]);

    if data_55 != 0 && data_55 + (TICKS * 120) > ticker && data_54 != 0 {
        let m = data_54;
        gs.characters[cn].goto_x = ((m % SERVER_MAPX) + get_frust_x_off(ticker)) as u16;
        gs.characters[cn].goto_y = ((m / SERVER_MAPX) + get_frust_y_off(ticker)) as u16;
        gs.characters[cn].data[58] = 2;
        return;
    }

    // Go to last known enemy position and stay there for up to 30 seconds
    let (data_77, data_76, data_36) = (
        gs.characters[cn].data[77],
        gs.characters[cn].data[76],
        gs.characters[cn].data[36],
    );

    if data_77 != 0 && data_77 + (TICKS * 30) > ticker {
        let m = data_76;
        gs.characters[cn].goto_x = ((m % SERVER_MAPX) + get_frust_x_off(data_36)) as u16;
        gs.characters[cn].goto_y = ((m / SERVER_MAPX) + get_frust_y_off(data_36)) as u16;
        return;
    }

    // We're hurt: rest
    let (a_hp, hp_5) = (gs.characters[cn].a_hp, gs.characters[cn].hp[5]);

    if a_hp < (i32::from(hp_5) * 750) {
        return;
    }

    // Close door, medium prio
    for n in 20..24 {
        let m = gs.characters[cn].data[n];

        if m != 0 {
            let m = m as usize;
            // Check if the door is free
            let is_free = gs.map[m].ch == 0
                && gs.map[m].to_ch == 0
                && gs.map[m + 1].ch == 0
                && gs.map[m + 1].to_ch == 0
                && gs.map[m - 1].ch == 0
                && gs.map[m - 1].to_ch == 0
                && gs.map[m + SERVER_MAPX as usize].ch == 0
                && gs.map[m + SERVER_MAPX as usize].to_ch == 0
                && gs.map[m - SERVER_MAPX as usize].ch == 0
                && gs.map[m - SERVER_MAPX as usize].to_ch == 0;

            if is_free {
                let it_idx = gs.map[m].it;
                let is_active = if it_idx != 0 {
                    gs.items[it_idx as usize].active
                } else {
                    0
                };

                if it_idx != 0 && is_active != 0 {
                    gs.characters[cn].misc_action = core::constants::DR_USE as u16;
                    gs.characters[cn].misc_target1 = (m % SERVER_MAPX as usize) as u16;
                    gs.characters[cn].misc_target2 = (m / SERVER_MAPX as usize) as u16;
                    gs.characters[cn].data[58] = 1;
                    return;
                }
            }
        }
    }

    // Activate light, medium prio
    for n in 32..36 {
        let m = gs.characters[cn].data[n];

        if m != 0 && m < (SERVER_MAPX * SERVER_MAPY) {
            let m = m as usize;
            let it_idx = gs.map[m].it;
            let is_active = if it_idx != 0 {
                gs.items[it_idx as usize].active
            } else {
                1
            };

            if it_idx != 0 && is_active == 0 {
                gs.characters[cn].misc_action = core::constants::DR_USE as u16;
                gs.characters[cn].misc_target1 = (m % SERVER_MAPX as usize) as u16;
                gs.characters[cn].misc_target2 = (m / SERVER_MAPX as usize) as u16;
                gs.characters[cn].data[58] = 1;
                return;
            }
        }
    }

    // Patrol, low
    let data_10 = gs.characters[cn].data[10];
    if data_10 != 0 {
        let mut n = gs.characters[cn].data[19];

        if !(10..=18).contains(&n) {
            n = 10;
            gs.characters[cn].data[19] = n;
        }

        let data_57 = gs.characters[cn].data[57];
        if data_57 > ticker {
            return;
        }

        let m = gs.characters[cn].data[n as usize];
        let data_36 = gs.characters[cn].data[36];
        let ch_x = gs.characters[cn].x;
        let ch_y = gs.characters[cn].y;
        let data_79 = gs.characters[cn].data[79];

        let x = (m % SERVER_MAPX) + get_frust_x_off(data_36);
        let y = (m / SERVER_MAPX) + get_frust_y_off(data_36);

        if data_36 > 20 || ((i32::from(ch_x) - x).abs() + (i32::from(ch_y) - y).abs()) < 4 {
            if data_36 <= 20 && data_79 != 0 {
                gs.characters[cn].data[57] = ticker + data_79;
            }

            n += 1;
            if n > 18 {
                n = 10;
            }

            let data_n = gs.characters[cn].data[n as usize];
            if data_n == 0 {
                n = 10;
            }

            gs.characters[cn].data[19] = n;
            gs.characters[cn].data[36] = 0;

            return;
        }

        gs.characters[cn].goto_x = x as u16;
        gs.characters[cn].goto_y = y as u16;
        gs.characters[cn].data[58] = 0;
        return;
    }

    // Random walk, low
    let data_60 = gs.characters[cn].data[60];
    if data_60 != 0 {
        gs.characters[cn].data[58] = 0;

        let data_61 = gs.characters[cn].data[61];
        if data_61 < 1 {
            gs.characters[cn].data[61] = data_60;

            let (ch_x, ch_y, data_73, data_29) = (
                gs.characters[cn].x,
                gs.characters[cn].y,
                gs.characters[cn].data[73],
                gs.characters[cn].data[29],
            );

            let mut panic = 0;
            let mut x = 0;
            let mut y = 0;

            for attempt in 0..5 {
                x = i32::from(ch_x) - 5 + helpers::random_mod_i32(11);
                y = i32::from(ch_y) - 5 + helpers::random_mod_i32(11);

                if !(1..SERVER_MAPX).contains(&x) || !(1..=SERVER_MAPX).contains(&y) {
                    panic = attempt + 1;
                    continue;
                }

                if data_73 != 0 {
                    // Too far away from origin?
                    let xo = data_29 % SERVER_MAPX;
                    let yo = data_29 / SERVER_MAPX;

                    if (x - xo).abs() + (y - yo).abs() > data_73 {
                        // Try to return to origin
                        let plr_check_target = |tx: i32, ty: i32| -> bool {
                            npc_check_target(&gs.map, &gs.items, tx as usize, ty as usize)
                        };

                        if plr_check_target(xo, yo) {
                            gs.characters[cn].goto_x = xo as u16;
                            gs.characters[cn].goto_y = yo as u16;
                            return;
                        } else if plr_check_target(xo + 1, yo) {
                            gs.characters[cn].goto_x = (xo + 1) as u16;
                            gs.characters[cn].goto_y = yo as u16;
                            return;
                        } else if plr_check_target(xo - 1, yo) {
                            gs.characters[cn].goto_x = (xo - 1) as u16;
                            gs.characters[cn].goto_y = yo as u16;
                            return;
                        } else if plr_check_target(xo, yo + 1) {
                            gs.characters[cn].goto_x = xo as u16;
                            gs.characters[cn].goto_y = (yo + 1) as u16;
                            return;
                        } else if plr_check_target(xo, yo - 1) {
                            gs.characters[cn].goto_x = xo as u16;
                            gs.characters[cn].goto_y = (yo - 1) as u16;
                            return;
                        }
                        panic = attempt + 1;
                        continue;
                    }
                }

                if !npc_check_target(&gs.map, &gs.items, x as usize, y as usize) {
                    panic = attempt + 1;
                    continue;
                }

                if can_go(
                    &gs.map,
                    &gs.items,
                    &mut gs.vis,
                    i32::from(ch_x),
                    i32::from(ch_y),
                    x,
                    y,
                ) == 0
                {
                    panic = attempt + 1;
                    continue;
                }

                panic = attempt;
                break;
            }

            if panic == 5 {
                return;
            }

            gs.characters[cn].goto_x = x as u16;
            gs.characters[cn].goto_y = y as u16;
            return;
        }
        gs.characters[cn].data[61] -= 1;
        return;
    }

    // Resting position, lowest prio
    let data_29 = gs.characters[cn].data[29];
    if data_29 != 0 {
        let data_36 = gs.characters[cn].data[36];
        let m = data_29;
        let x = (m % SERVER_MAPX) + get_frust_x_off(data_36);
        let y = (m / SERVER_MAPX) + get_frust_y_off(data_36);

        gs.characters[cn].data[58] = 0;

        let (ch_x, ch_y, ch_dir, data_30) = (
            gs.characters[cn].x,
            gs.characters[cn].y,
            gs.characters[cn].dir,
            gs.characters[cn].data[30],
        );

        if ch_x != x as i16 || ch_y != y as i16 {
            gs.characters[cn].goto_x = x as u16;
            gs.characters[cn].goto_y = y as u16;
            return;
        }

        if i32::from(ch_dir) != data_30 {
            gs.characters[cn].misc_action = core::constants::DR_TURN as u16;

            // Turn toward an adjacent tile based on desired direction.
            // (misc_target1/misc_target2 are coordinates, not the direction value.)
            let mut target_x = x;
            let mut target_y = y;

            match data_30 {
                d if d == i32::from(DX_UP) => target_y -= 1,
                d if d == i32::from(DX_DOWN) => target_y += 1,
                d if d == i32::from(DX_LEFT) => target_x -= 1,
                d if d == i32::from(DX_RIGHT) => target_x += 1,
                d if d == i32::from(DX_LEFTUP) => {
                    target_x -= 1;
                    target_y -= 1;
                }
                d if d == i32::from(DX_LEFTDOWN) => {
                    target_x -= 1;
                    target_y += 1;
                }
                d if d == i32::from(DX_RIGHTUP) => {
                    target_x += 1;
                    target_y -= 1;
                }
                d if d == i32::from(DX_RIGHTDOWN) => {
                    target_x += 1;
                    target_y += 1;
                }
                _ => {
                    gs.characters[cn].misc_action = DR_IDLE as u16;
                    return;
                }
            }

            if !(0..SERVER_MAPX).contains(&target_x) || !(0..SERVER_MAPY).contains(&target_y) {
                gs.characters[cn].misc_action = core::constants::DR_IDLE as u16;
                return;
            }

            gs.characters[cn].misc_target1 = target_x as u16;
            gs.characters[cn].misc_target2 = target_y as u16;

            return;
        }
    }

    // Reset talked-to list
    let data_67 = gs.characters[cn].data[67];
    if data_67 + (TICKS * 60 * 5) < ticker {
        let data_37 = gs.characters[cn].data[37];
        if data_37 != 0 {
            for n in 37..41 {
                gs.characters[cn].data[n] = 1; // Hope we never have a character nr 1!
            }
        }
        gs.characters[cn].data[67] = ticker;
    }

    // Special sub-proc for Shiva (black stronghold mage)
    let (data_26, a_mana, mana_5) = (
        gs.characters[cn].data[26],
        gs.characters[cn].a_mana,
        gs.characters[cn].mana[5],
    );

    if data_26 == 2 && a_mana > (i32::from(mana_5) * 900) {
        // Count active monsters of type 27
        let mut m = 0;
        for n in 1..MAXCHARS {
            let (used, flags, data_42) = if n >= gs.characters.len() {
                (0, 0, 0)
            } else {
                (
                    gs.characters[n].used,
                    gs.characters[n].flags,
                    gs.characters[n].data[42],
                )
            };

            if used != USE_ACTIVE {
                continue;
            }
            if (flags & (CharacterFlags::Body.bits() | CharacterFlags::Respawn.bits())) != 0 {
                continue;
            }
            if data_42 == 27 {
                m += 1;
            }
        }

        if m < 15 {
            let mut n = 0;

            // Check candles
            let candle_positions = [(446, 347), (450, 351), (457, 348), (457, 340), (449, 340)];

            for (cx, cy) in &candle_positions {
                let map_idx = cx + cy * SERVER_MAPX as usize;
                let it_idx = gs.map[map_idx].it;
                let is_active = if it_idx != 0 {
                    gs.items[it_idx as usize].active
                } else {
                    0
                };

                if it_idx != 0 {
                    if is_active == 0 {
                        n += 1;
                    } else {
                        if shiva_activate_candle(gs, cn, it_idx as usize) {
                            return;
                        }
                    }
                }
            }

            if n > 0 {
                for m_idx in 0..n {
                    let co = match populate::pop_create_char(gs, 503 + m_idx, false) {
                        Some(co) => co,
                        None => {
                            do_sayx(
                                &gs.map,
                                &mut gs.characters,
                                &mut gs.outbox,
                                cn,
                                &format!("create char ({})", m_idx),
                            );
                            break;
                        }
                    };

                    if !God::drop_char_fuzzy(gs, co, 452, 345) {
                        do_sayx(
                            &gs.map,
                            &mut gs.characters,
                            &mut gs.outbox,
                            cn,
                            &format!("drop char ({})", m_idx),
                        );
                        God::destroy_items(&mut gs.items, &mut gs.characters, co);
                        gs.characters[co].used = 0;
                        break;
                    }

                    EffectManager::fx_add_effect(
                        &mut gs.effects,
                        6,
                        0,
                        i32::from(gs.characters[co].x),
                        i32::from(gs.characters[co].y),
                        0,
                    );
                }

                EffectManager::fx_add_effect(
                    &mut gs.effects,
                    7,
                    0,
                    i32::from(gs.characters[cn].x),
                    i32::from(gs.characters[cn].y),
                    0,
                );
                do_sayx(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    "Khuzak gurawin duskar!",
                );

                gs.characters[cn].a_mana -= (n * 100 * 1000) as i32;

                log::info!("created {} new monsters", n);
            }
        }

        gs.characters[cn].a_mana -= 100 * 1000;
    }
}

// ****************************************************
// Shop Functions
// ****************************************************

/// Handles the legacy `update_shop` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `update_shop` is outside the corresponding game-state collection.
pub fn update_shop(gs: &mut GameState, cn: usize) {
    let mut sale = [0i32; 10];

    let data_copy = gs.characters[cn].data;
    sale.copy_from_slice(&data_copy[0..10]);

    do_sort(
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        "v",
    );

    let mut m = 0;
    let mut x = 0;

    for n in 0..40 {
        let in_idx = gs.characters[cn].item[n];

        if in_idx == 0 {
            m += 1;
        } else {
            let temp = gs.items[in_idx as usize].temp;

            let mut found = false;
            for item in &mut sale[..10] {
                if temp == *item as u16 {
                    *item = 0;
                    found = true;
                    break;
                }
            }

            if !found {
                x = n;
            }
        }
    }

    if m < 2 {
        let in_idx = gs.characters[cn].item[x];

        if in_idx != 0 {
            let flags = gs.items[in_idx as usize].flags;

            if (flags & ItemFlags::IF_DONATE.bits()) != 0 {
                God::donate_item(
                    &mut gs.map,
                    &mut gs.items,
                    &gs.characters,
                    &gs.globals,
                    &mut gs.see_map,
                    &mut gs.vis,
                    in_idx as usize,
                    0,
                );
                gs.items[in_idx as usize].used = USE_EMPTY;
            } else {
                gs.items[in_idx as usize].used = USE_EMPTY;
            }

            gs.characters[cn].item[x] = 0;
        }
    }

    // Check if our store is complete - create missing items
    for &temp in &sale[..10] {
        if temp == 0 {
            continue;
        }

        if let Some(in_idx) = God::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            temp as usize,
        ) && !God::give_character_item(gs, cn, in_idx)
        {
            gs.items[in_idx].used = USE_EMPTY;
        }
    }

    // Small-repair all items (reset damage and age)
    // Junk all items needing serious repair
    for n in 0..40 {
        let in_idx = gs.characters[cn].item[n];

        if in_idx != 0 {
            let damage_state = gs.items[in_idx as usize].damage_state;
            let flags = gs.items[in_idx as usize].flags;

            if damage_state != 0 || (flags & ItemFlags::IF_SHOPDESTROY.bits()) != 0 {
                gs.items[in_idx as usize].used = USE_EMPTY;
                gs.characters[cn].item[n] = 0;
            } else {
                gs.items[in_idx as usize].current_damage = 0;
                gs.items[in_idx as usize].current_age[0] = 0;
                gs.items[in_idx as usize].current_age[1] = 0;
            }
        }
    }

    do_sort(
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        "v",
    );
}

// ****************************************************
// Special Functions
// ****************************************************

/// Handles the legacy `shiva_activate_candle` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `in_idx` - Value passed through to the legacy `shiva_activate_candle` hook.
///
/// # Returns
///
/// * `true` when `shiva_activate_candle` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `shiva_activate_candle` is outside the corresponding game-state collection.
pub fn shiva_activate_candle(gs: &mut GameState, cn: usize, in_idx: usize) -> bool {
    let (mdtime, mdday) = (gs.globals.mdtime, gs.globals.mdday);

    if mdtime > 2000 {
        return false;
    }

    let data_0 = gs.characters[cn].data[0];
    if data_0 >= mdday {
        return false;
    }

    log::info!(
        "Created new candle, time={}, day={}, last day={}",
        mdtime,
        mdday,
        data_0
    );

    gs.characters[cn].data[0] = mdday + 9;

    gs.items[in_idx].active = 0;

    let light_0 = gs.items[in_idx].light[0];
    let light_1 = gs.items[in_idx].light[1];
    let it_x = gs.items[in_idx].x;
    let it_y = gs.items[in_idx].y;

    if light_0 != light_1 && it_x > 0 {
        do_add_light(
            &mut gs.map,
            &gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(it_x),
            i32::from(it_y),
            i32::from(light_0) - i32::from(light_1),
        );
    }

    EffectManager::fx_add_effect(&mut gs.effects, 6, 0, i32::from(it_x), i32::from(it_y), 0);
    EffectManager::fx_add_effect(
        &mut gs.effects,
        7,
        0,
        i32::from(gs.characters[cn].x),
        i32::from(gs.characters[cn].y),
        0,
    );

    do_sayx(
        &gs.map,
        &mut gs.characters,
        &mut gs.outbox,
        cn,
        "Shirak ishagur gorweran dulak!",
    );

    gs.characters[cn].a_mana -= 800 * 1000;

    true
}

// ****************************************************
// Helper Functions for npc_see
// ****************************************************

/// Handles the legacy `is_unique_item` NPC driver hook.
///
/// # Arguments
///
/// * `it` - Value passed through to the legacy `is_unique_item` hook.
///
/// # Returns
///
/// * `true` when `is_unique_item` reports that it handled the legacy action, otherwise `false`.
pub fn is_unique_item(it: &core::types::Item) -> bool {
    const UNIQUE_TEMPS: [usize; 60] = [
        IT_SKUA_BRONZE_DAGGER,
        IT_SKUA_STEEL_DAGGER,
        IT_SKUA_GOLD_DAGGER,
        IT_SKUA_CRYSTAL_DAGGER,
        IT_SKUA_BRONZE_SWORD,
        IT_SKUA_STEEL_SWORD,
        IT_SKUA_GOLD_SWORD,
        IT_SKUA_CRYSTAL_SWORD,
        IT_SKUA_BRONZE_TWO_HANDED,
        IT_SKUA_STEEL_TWO_HANDED,
        IT_SKUA_GOLD_TWO_HANDED,
        IT_SKUA_CRYSTAL_TWO_HANDED,
        IT_SKUA_TITANIUM_TWO_HANDED,
        IT_SKUA_TITANIUM_DAGGER,
        IT_SKUA_TITANIUM_SWORD,
        IT_KWAI_BRONZE_DAGGER,
        IT_KWAI_STEEL_DAGGER,
        IT_KWAI_GOLD_DAGGER,
        IT_KWAI_CRYSTAL_DAGGER,
        IT_KWAI_TITANIUM_DAGGER,
        IT_KWAI_BRONZE_SWORD,
        IT_KWAI_STEEL_SWORD,
        IT_KWAI_GOLD_SWORD,
        IT_KWAI_CRYSTAL_SWORD,
        IT_KWAI_TITANIUM_SWORD,
        IT_KWAI_BRONZE_TWO_HANDED,
        IT_KWAI_STEEL_TWO_HANDED,
        IT_KWAI_GOLD_TWO_HANDED,
        IT_KWAI_CRYSTAL_TWO_HANDED,
        IT_KWAI_TITANIUM_TWO_HANDED,
        IT_GORN_BRONZE_DAGGER,
        IT_GORN_STEEL_DAGGER,
        IT_GORN_GOLD_DAGGER,
        IT_GORN_CRYSTAL_DAGGER,
        IT_GORN_TITANIUM_DAGGER,
        IT_GORN_BRONZE_SWORD,
        IT_GORN_STEEL_SWORD,
        IT_GORN_GOLD_SWORD,
        IT_GORN_CRYSTAL_SWORD,
        IT_GORN_TITANIUM_SWORD,
        IT_GORN_BRONZE_TWO_HANDED,
        IT_GORN_STEEL_TWO_HANDED,
        IT_GORN_GOLD_TWO_HANDED,
        IT_GORN_CRYSTAL_TWO_HANDED,
        IT_GORN_TITANIUM_TWO_HANDED,
        IT_PURPLE_ONE_BRONZE_DAGGER,
        IT_PURPLE_ONE_STEEL_DAGGER,
        IT_PURPLE_ONE_GOLD_DAGGER,
        IT_PURPLE_ONE_CRYSTAL_DAGGER,
        IT_PURPLE_ONE_TITANIUM_DAGGER,
        IT_PURPLE_ONE_BRONZE_SWORD,
        IT_PURPLE_ONE_STEEL_SWORD,
        IT_PURPLE_ONE_GOLD_SWORD,
        IT_PURPLE_ONE_CRYSTAL_SWORD,
        IT_PURPLE_ONE_TITANIUM_SWORD,
        IT_PURPLE_ONE_BRONZE_TWO_HANDED,
        IT_PURPLE_ONE_STEEL_TWO_HANDED,
        IT_PURPLE_ONE_GOLD_TWO_HANDED,
        IT_PURPLE_ONE_CRYSTAL_TWO_HANDED,
        IT_PURPLE_ONE_TITANIUM_TWO_HANDED,
    ];

    UNIQUE_TEMPS.contains(&(it.temp as usize))
}

/// Handles the legacy `count_uniques` NPC driver hook.
///
/// # Arguments
///
/// * `cn` - Character index executing this legacy driver hook.
/// * `items` - Value passed through to the legacy `count_uniques` hook.
///
/// # Returns
///
/// * Value produced by the legacy `count_uniques` implementation.
pub fn count_uniques(cn: &Character, items: &[core::types::Item]) -> i32 {
    let mut cnt = 0;

    let citem = cn.citem;
    if citem != 0 && (citem & 0x80000000) == 0 && is_unique_item(&items[citem as usize]) {
        cnt += 1;
    }

    for n in 0..40 {
        let in_idx = cn.item[n];
        if in_idx != 0 && is_unique_item(&items[in_idx as usize]) {
            cnt += 1;
        }
    }

    for n in 0..20 {
        let in_idx = cn.worn[n];
        if in_idx != 0 && is_unique_item(&items[in_idx as usize]) {
            cnt += 1;
        }
    }

    for n in 0..62 {
        let in_idx = cn.depot[n];
        if in_idx != 0 && is_unique_item(&items[in_idx as usize]) {
            cnt += 1;
        }
    }

    cnt
}

/// Handles the legacy `npc_cityguard_see` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
/// * `flag` - Value passed through to the legacy `npc_cityguard_see` hook.
///
/// # Returns
///
/// * `true` when `npc_cityguard_see` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_cityguard_see` is outside the corresponding game-state collection.
pub fn npc_cityguard_see(gs: &mut GameState, cn: usize, co: usize, flag: i32) -> bool {
    let co_group = gs.characters[co].data[42];

    if co_group == 27 {
        let ticker = gs.globals.ticker;
        let data_55 = gs.characters[cn].data[55];
        let data_52 = gs.characters[cn].data[52];
        let ch_x = gs.characters[cn].x;
        let ch_y = gs.characters[cn].y;

        if data_55 + (TICKS * 180) < ticker {
            gs.characters[cn].data[54] = 0;
            gs.characters[cn].data[55] = ticker;

            let co_name = gs.characters[co].get_name().to_owned();

            npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                4,
                Some(&co_name),
            );
            gs.do_npc_shout(
                cn,
                i32::from(NT_SHOUT),
                cn as i32,
                data_52,
                i32::from(ch_x),
                i32::from(ch_y),
            );

            for n in 1..MAXCHARS {
                if n >= gs.characters.len() {
                    break;
                }
                let is_player = (gs.characters[n].flags
                    & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
                    != 0;
                let used = gs.characters[n].used;
                let no_shout = (gs.characters[n].flags & CharacterFlags::NoShout.bits()) != 0;

                if is_player && used == USE_ACTIVE && !no_shout {
                    let message = if flag != 0 {
                        "Cityguard: \"The monsters are approaching the city! Alert!\""
                    } else {
                        "Cityguard: \"The monsters are approaching the outpost! Alert!\""
                    };
                    log::info!("[char {}] {}", n, message);
                }
            }
        }
    }

    false
}

// ****************************************************
// NPC See Function
// ****************************************************

/// Handles the legacy `npc_see` NPC driver hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `co` - Target or counterpart character index for this hook.
///
/// # Returns
///
/// * `true` when `npc_see` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `npc_see` is outside the corresponding game-state collection.
pub fn npc_see(gs: &mut GameState, cn: usize, co: usize) -> bool {
    let ticker = gs.globals.ticker;

    let co_flags = gs.characters[co].flags;
    if (co_flags & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits())) != 0 {
        gs.characters[cn].data[92] = TICKS * 60;
    } else {
        if gs.characters[cn].group_active() {
            gs.characters[cn].data[92] = TICKS * 60;
        }
    }

    let can_see = do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    );
    if can_see == 0 {
        return true;
    }

    // Auto turn-in: if this NPC wants a quest item and the player is carrying one, accept it now.
    // Four conditions:
    // 1. NPC can see player (checked above)
    // 2. Player can see NPC (checked below)
    // 3. NPC is close enough to the player (within `dialogue::TALK_RANGE`)
    // 4. NPC wants an item that the player is carrying
    let in_talk_range = do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        co,
        cn,
    ) != 0
        && helpers::get_distance(&gs.characters, cn, co) < dialogue::TALK_RANGE;

    if in_talk_range && npc_scan_player_items(gs, cn, co) {
        return true;
    }

    let temp = gs.characters[cn].temp;
    let data_63 = gs.characters[cn].data[63];

    if temp == CT_COMPANION as u16 && co == data_63 as usize {
        gs.characters[cn].data[98] = ticker + COMPANION_TIMEOUT;
    }

    let data_26 = gs.characters[cn].data[26];
    if data_26 != 0 {
        let ret = match data_26 {
            1 => npc_cityguard_see(gs, cn, co, 0),
            3 => npc_cityguard_see(gs, cn, co, 1),
            _ => false,
        };
        if ret {
            return true;
        }
    }

    let cn_x = gs.characters[cn].x;
    let cn_y = gs.characters[cn].y;
    let co_x = gs.characters[co].x;
    let co_y = gs.characters[co].y;

    let indoor1 = {
        let idx = cn_x as usize + cn_y as usize * SERVER_MAPX as usize;
        (gs.map[idx].flags & u64::from(MF_INDOORS)) != 0
    };

    let indoor2 = {
        let idx = co_x as usize + co_y as usize * SERVER_MAPX as usize;
        (gs.map[idx].flags & u64::from(MF_INDOORS)) != 0
    };

    let attack_cn = gs.characters[cn].attack_cn;
    if attack_cn == 0 {
        let co_id = helpers::char_id(&gs.characters[co]) as u32;
        let idx = co as i32 | ((co_id as i32) << 16);

        let mut found = false;
        for n in 80..92 {
            if gs.characters[cn].data[n] == idx {
                found = true;
                break;
            }
        }

        if found {
            gs.characters[cn].attack_cn = co as u16;
            gs.characters[cn].goto_x = 0;
            gs.characters[cn].data[58] = 2;
            return true;
        }
    }

    let data_43 = gs.characters[cn].data[43];
    if data_43 != 0 {
        let co_group = gs.characters[co].data[42];
        let co_temp = gs.characters[co].temp;

        let mut found = false;
        for n in 43..47 {
            let data_n = gs.characters[cn].data[n];
            if data_n != 0 && co_group == data_n {
                found = true;
                break;
            }
            if data_n == 65536
                && ((co_flags & CharacterFlags::Player.bits()) != 0
                    || co_temp == CT_COMPANION as u16)
            {
                found = true;
                break;
            }
        }

        if !found {
            let mut should_attack = true;

            let data_95 = gs.characters[cn].data[95];
            let data_93 = gs.characters[cn].data[93];
            let data_29 = gs.characters[cn].data[29];

            if data_95 == 2 && data_93 != 0 {
                let rest_x = (data_29 % SERVER_MAPX) as i16;
                let rest_y = (data_29 / SERVER_MAPX) as i16;
                let dist = std::cmp::max(
                    i32::from((rest_x - co_x).abs()),
                    i32::from((rest_y - co_y).abs()),
                );

                if dist > data_93 {
                    should_attack = false;
                }
            }

            if should_attack && npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, false) {
                let co_name = gs.characters[co].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&co_name),
                );
                log::info!(
                    "Added {} to kill list because he's not in my group",
                    co_name
                );
                return true;
            }
        }
    }

    let data_95 = gs.characters[cn].data[95];
    let data_93 = gs.characters[cn].data[93];
    let data_27 = gs.characters[cn].data[27];
    let data_29 = gs.characters[cn].data[29];
    let data_94 = gs.characters[cn].data[94];

    if data_95 == 1
        && (co_flags & CharacterFlags::Player.bits()) != 0
        && ticker > data_27 + (TICKS * 120)
    {
        let x1 = i32::from(co_x);
        let x2 = data_29 % SERVER_MAPX;
        let y1 = i32::from(co_y);
        let y2 = data_29 / SERVER_MAPX;
        let dist = (x1 - x2).abs() + (y1 - y2).abs();

        if dist <= data_93 {
            if npc_add_enemy(&mut gs.characters, &gs.globals, cn, co, false) {
                let co_name = gs.characters[co].get_name().to_owned();
                npc_saytext_n(
                    &gs.map,
                    &mut gs.characters,
                    &mut gs.outbox,
                    cn,
                    1,
                    Some(&co_name),
                );
                log::info!(
                    "Added {} to kill list because he didn't say the password",
                    co_name
                );
                return true;
            }
        } else if dist <= data_93 * 2 && data_94 + (TICKS * 15) < ticker {
            npc_saytext_n(&gs.map, &mut gs.characters, &mut gs.outbox, cn, 8, None);
            gs.characters[cn].data[94] = ticker;
            return true;
        }
    }

    let attack_cn = gs.characters[cn].attack_cn;
    let data_37 = gs.characters[cn].data[37];
    let data_56 = gs.characters[cn].data[56];

    if let Some(reach) = dialogue::scripted(temp) {
        // Ambient greetings keep the legacy range: anywhere the NPC sees the player.
        let in_reach = match reach {
            dialogue::Reach::Talk => in_talk_range,
            dialogue::Reach::Sight => true,
        };
        if attack_cn == 0
            && indoor1 == indoor2
            && in_reach
            && (data_37 != 0 || crate::quest_completion::find_by_npc_temp(temp).is_some())
        {
            let fresh = !gs.conversations.contains_key(&(co, cn));
            dialogue::interact(gs, cn, co, Event::Sight);
            // Sacred-weapon guards follow a new greeting with their warning.
            if fresh
                && gs.conversations.contains_key(&(co, cn))
                && let Some(warning) = sacred_weapon_warning(&gs.items, &gs.characters, cn, co)
            {
                dialogue::tell(&gs.characters, &mut gs.outbox, cn, co, &warning);
            }
        }
        return false;
    }

    if attack_cn == 0
        && (co_flags & CharacterFlags::Player.bits()) != 0
        && data_37 != 0
        && indoor1 == indoor2
        && data_56 < ticker
    {
        let mut already_talked = false;
        for n in 37..41 {
            if gs.characters[cn].data[n] == co as i32 {
                already_talked = true;
                break;
            }
        }

        if !already_talked {
            crate::talk::answer_greeting(gs, cn, co);

            gs.characters[cn].data[40] = gs.characters[cn].data[39];
            gs.characters[cn].data[39] = gs.characters[cn].data[38];
            gs.characters[cn].data[38] = gs.characters[cn].data[37];
            gs.characters[cn].data[37] = co as i32;
            gs.characters[cn].data[56] = ticker + (TICKS * 30);

            if let Some(warning) = sacred_weapon_warning(&gs.items, &gs.characters, cn, co) {
                do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, &warning);
            }
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::with_test_gs;
    use core::constants::{CharacterFlags, USE_ACTIVE, USE_EMPTY};
    use core::string_operations::write_ascii_into_fixed;

    fn setup_npc(gs: &mut GameState, cn: usize, name: &str) {
        gs.characters[cn] = Character::default();
        gs.characters[cn].used = USE_ACTIVE;
        gs.characters[cn].x = 10;
        gs.characters[cn].y = 10;
        write_ascii_into_fixed(&mut gs.characters[cn].name, name);
        write_ascii_into_fixed(&mut gs.characters[cn].reference, name);
    }

    fn setup_player(gs: &mut GameState, cn: usize, name: &str) {
        gs.characters[cn] = Character::default();
        gs.characters[cn].used = USE_ACTIVE;
        gs.characters[cn].flags = CharacterFlags::Player.bits();
        gs.characters[cn].x = 10;
        gs.characters[cn].y = 10;
        write_ascii_into_fixed(&mut gs.characters[cn].name, name);
        write_ascii_into_fixed(&mut gs.characters[cn].reference, name);
    }

    fn setup_item(gs: &mut GameState, item_id: usize, temp: u16, name: &str, owner: usize) {
        gs.items[item_id] = core::types::Item::default();
        gs.items[item_id].used = USE_ACTIVE;
        gs.items[item_id].temp = temp;
        gs.items[item_id].carried = owner as u16;
        write_ascii_into_fixed(&mut gs.items[item_id].name, name);
        write_ascii_into_fixed(&mut gs.items[item_id].reference, name);
    }

    // ---- npc_sight_turn_in tests ----

    #[test]
    fn sight_turn_in_return_gift_uses_new_item_index() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 1;
            let reward_temp = 600;

            setup_npc(gs, npc, "Gatekeeper");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[66] = reward_temp;
            gs.item_templates[reward_temp as usize].used = USE_ACTIVE;

            setup_item(gs, item_id, 500, "Coconut", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(npc_sight_turn_in(gs, npc, player, item_id));
            let reward = gs.characters[player].item[0] as usize;
            // Same slot, so a reused index would be invisible to the client's inventory diff.
            assert_ne!(reward, 0);
            assert_ne!(reward, item_id);
            assert_eq!(gs.items[reward].temp, reward_temp as u16);
            assert_eq!(gs.items[item_id].used, USE_EMPTY);
        });
    }

    #[test]
    fn sight_turn_in_teaches_skill_and_consumes_one_item() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Trainer");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[50] = skills::SK_BLESS as i32;

            setup_item(gs, item_id, 500, "Quest Relic", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(npc_sight_turn_in(gs, npc, player, item_id));
            assert_eq!(gs.characters[player].skill[skills::SK_BLESS][0], 1);
            assert_eq!(gs.items[item_id].used, USE_EMPTY);
            assert!(!gs.characters[player].item.contains(&(item_id as u32)));
        });
    }

    #[test]
    fn sight_turn_in_sets_quest_completion_bit() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Trainer");
            gs.characters[npc].temp = 107; // Cirrus / Bless quest
            setup_player(gs, player, "Hero");

            setup_item(gs, item_id, 107, "Ruby Amulet", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(npc_sight_turn_in(gs, npc, player, item_id));
            assert!((gs.characters[player].future3[1] >> 7) & 1 != 0);
        });
    }

    #[test]
    fn sight_turn_in_black_candle_sets_quest_completion_bit() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Cityguard");
            gs.characters[npc].temp = 518;
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 740;

            setup_item(gs, item_id, 740, "Black Candle", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(npc_sight_turn_in(gs, npc, player, item_id));
            assert!(gs.characters[player].future3[1] & 1 != 0);
        });
    }

    #[test]
    fn npc_give_sets_quest_completion_bit() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Trainer");
            gs.characters[npc].temp = 107; // Cirrus / Bless quest
            setup_player(gs, player, "Hero");

            // npc_give expects the item to already be in the NPC's inventory
            // (as do_give placed it there), not in the player's inventory.
            setup_item(gs, item_id, 107, "Ruby Amulet", npc);
            gs.characters[npc].item[0] = item_id as u32;

            // The legacy npc_give hook returns false for most successful
            // skill-teach paths, but the side effect we care about is the
            // quest-completion bit being recorded.
            npc_give(gs, npc, player, item_id, 0);
            assert!((gs.characters[player].future3[1] >> 7) & 1 != 0);
            assert_eq!(gs.characters[player].skill[skills::SK_BLESS][0], 1);
            assert_eq!(gs.items[item_id].used, USE_EMPTY);
            assert!(!gs.characters[npc].item.contains(&(item_id as u32)));
        });
    }

    #[test]
    fn seyan_can_return_for_the_second_lesson_but_not_a_third() {
        with_test_gs(|gs| {
            setup_npc(gs, 1, "Ingrid");
            gs.characters[1].temp = 90;
            setup_player(gs, 2, "Hero");
            gs.characters[2].kindred = core::traits::KIN_SEYAN_DU as i32;
            for item in 3..=5 {
                setup_item(gs, item, 127, "Greater Healing Potion", 2);
                gs.characters[2].item[0] = item as u32;
                assert_eq!(npc_scan_player_items(gs, 1, 2), item != 5);
                // A sighted lesson is granted once Ingrid finishes her completion line.
                gs.globals.ticker += 3 * core::constants::TICKS;
                crate::dialogue::tick(gs);
            }
            assert_eq!(gs.characters[2].skill[skills::SK_STUN][0], 1);
            assert_eq!(gs.characters[2].skill[skills::SK_IMMUN][0], 1);
            assert_eq!(gs.characters[2].item[0], 5);
        });
    }

    #[test]
    fn manual_wrong_item_returns_to_full_inventory_players_cursor() {
        with_test_gs(|gs| {
            setup_npc(gs, 1, "Jamil");
            gs.characters[1].temp = 25;
            gs.characters[1].data[49] = 500;
            setup_player(gs, 2, "Hero");
            gs.characters[2].item.fill(10);
            setup_item(gs, 3, 500, "Old template requirement", 1);
            gs.characters[1].citem = 3;
            npc_give(gs, 1, 2, 3, 0);
            assert_eq!(gs.characters[2].future3[1], 0);
            assert_eq!(gs.characters[1].citem, 0);
            assert_eq!(gs.characters[2].citem, 3);
            assert_eq!(gs.items[3].carried, 2);
        });
    }

    #[test]
    fn sight_turn_in_already_known_skill_leaves_item_with_player() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Trainer");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[50] = skills::SK_BLESS as i32;
            gs.characters[player].skill[skills::SK_BLESS][0] = 1;

            setup_item(gs, item_id, 500, "Quest Relic", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(!npc_sight_turn_in(gs, npc, player, item_id));
            assert_eq!(gs.items[item_id].used, USE_ACTIVE);
            assert!(gs.characters[player].item.contains(&(item_id as u32)));
        });
    }

    #[test]
    fn sight_turn_in_non_matching_item_is_untouched() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Trainer");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;

            setup_item(gs, item_id, 700, "Unrelated Item", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(!npc_sight_turn_in(gs, npc, player, item_id));
            assert_eq!(gs.items[item_id].used, USE_ACTIVE);
            assert!(gs.characters[player].item.contains(&(item_id as u32)));
        });
    }

    #[test]
    fn sight_turn_in_black_candle_is_repeatable() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_a = 3;
            let item_b = 4;

            setup_npc(gs, npc, "Cityguard");
            gs.characters[npc].temp = 518;
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 740;

            setup_item(gs, item_a, 740, "Black Candle", player);
            gs.characters[player].item[0] = item_a as u32;
            assert!(npc_sight_turn_in(gs, npc, player, item_a));

            setup_item(gs, item_b, 740, "Black Candle", player);
            gs.characters[player].item[1] = item_b as u32;
            assert!(npc_sight_turn_in(gs, npc, player, item_b));

            assert_eq!(gs.characters[player].data[43], 2);
            assert_eq!(gs.items[item_a].used, USE_EMPTY);
            assert_eq!(gs.items[item_b].used, USE_EMPTY);
        });
    }

    #[test]
    fn sight_turn_in_riddle_consumes_item_from_player() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_id = 3;

            setup_npc(gs, npc, "Riddler");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[72] = core::constants::RIDDLE_MIN_AREA;

            setup_item(gs, item_id, 500, "Riddle Gift", player);
            gs.characters[player].item[0] = item_id as u32;

            assert!(npc_sight_turn_in(gs, npc, player, item_id));
            assert_eq!(gs.items[item_id].used, USE_EMPTY);
            assert_eq!(
                gs.characters[player].data[core::constants::CHD_RIDDLER],
                npc as i32
            );
        });
    }

    // ---- npc_scan_player_items tests ----

    #[test]
    fn scan_player_items_consumes_only_one_matching_copy() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_a = 3;
            let item_b = 4;

            setup_npc(gs, npc, "Trainer");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[50] = skills::SK_BLESS as i32;

            setup_item(gs, item_a, 500, "Quest Relic", player);
            setup_item(gs, item_b, 500, "Quest Relic", player);
            gs.characters[player].item[0] = item_a as u32;
            gs.characters[player].item[1] = item_b as u32;

            assert!(npc_scan_player_items(gs, npc, player));
            assert_eq!(gs.characters[player].skill[skills::SK_BLESS][0], 1);
            // Only the first copy consumed.
            assert_eq!(gs.items[item_a].used, USE_EMPTY);
            assert_eq!(gs.items[item_b].used, USE_ACTIVE);
            assert!(gs.characters[player].item.contains(&(item_b as u32)));
        });
    }

    #[test]
    fn scan_player_items_leaves_both_copies_when_npc_would_reject() {
        with_test_gs(|gs| {
            let npc = 1;
            let player = 2;
            let item_a = 3;
            let item_b = 4;

            setup_npc(gs, npc, "Trainer");
            setup_player(gs, player, "Hero");
            gs.characters[npc].data[49] = 500;
            gs.characters[npc].data[50] = skills::SK_BLESS as i32;
            gs.characters[player].skill[skills::SK_BLESS][0] = 1;

            setup_item(gs, item_a, 500, "Quest Relic", player);
            setup_item(gs, item_b, 500, "Quest Relic", player);
            gs.characters[player].item[0] = item_a as u32;
            gs.characters[player].item[1] = item_b as u32;

            assert!(!npc_scan_player_items(gs, npc, player));
            assert_eq!(gs.items[item_a].used, USE_ACTIVE);
            assert_eq!(gs.items[item_b].used, USE_ACTIVE);
        });
    }
}
