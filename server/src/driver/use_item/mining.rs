use super::item_damage_weapon;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers::{self};
use crate::state::logging::{char_play_sound, do_area_sound, do_character_log};
use crate::state::stats::do_update_char;
use crate::state::visibility::{add_lights, remove_lights, reset_go};
use crate::{player, points, populate};
use core::constants::{
    AT_STREN, CharacterFlags, IT_MINE_PICKAXE, ItemFlags, SERVER_MAPX, TICKS, USE_EMPTY, WN_RHAND,
};
use core::skills::{self};

/// Handles the legacy `use_crystal_sub` item-use hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `_cn` - Character index reserved for this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `use_crystal_sub` hook.
///
/// # Returns
///
/// * Value produced by the legacy `use_crystal_sub` implementation.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `use_crystal_sub` is outside the corresponding game-state collection.
pub fn use_crystal_sub(gs: &mut GameState, _cn: usize, item_idx: usize) -> i32 {
    // Get group id
    let group = gs.items[item_idx].data[0];

    // Count existing NPCs in the same group and bucket their base values
    let mut baseg = [0i32; 20];
    let mut cnt = 0i32;

    for n in 1..core::constants::MAXCHARS {
        let ch = &gs.characters[n];
        if ch.used == core::constants::USE_ACTIVE
            && (ch.flags & CharacterFlags::Body.bits()) == 0
            && ch.data[42] == group as i32
        {
            let mut base = ch.data[0];
            if base > 99 {
                base = 99;
            }
            let idx = (base / 5) as usize;
            if idx < baseg.len() {
                baseg[idx] += 1;
            }
            cnt += 1;
        }
    }

    // compute how many are still missing
    let need = gs.items[item_idx].data[1] as i32 - cnt;
    if need <= 0 {
        return 0;
    }

    // find smallest bucket
    let mut sbase = 0usize;
    let mut tmpmin = i32::MAX;
    for (i, &val) in baseg.iter().enumerate() {
        if val < tmpmin {
            tmpmin = val;
            sbase = i;
        }
    }

    log::info!(
        "Randoms: smallest base is {} with {} (miss={})",
        sbase,
        tmpmin,
        need
    );

    // choose a random template from temps
    let temps: [usize; 6] = [2, 4, 76, 78, 150, 151];
    let tmp = temps[helpers::random_mod_usize(temps.len())];

    // create char
    let cc_i32 = match God::create_char(
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        &gs.character_templates,
        tmp,
        false,
    ) {
        Some(id) => id,
        None => return 0,
    };
    let cc = cc_i32 as usize;

    // attempt to drop at crystal position
    let (item_x, item_y) = (gs.items[item_idx].x, gs.items[item_idx].y);
    if !God::drop_char_fuzzy(gs, cc, item_x as usize, item_y as usize) {
        God::destroy_items(&mut gs.items, &mut gs.characters, cc);
        gs.characters[cc].used = core::constants::USE_EMPTY;

        return 0;
    }

    // set group
    gs.characters[cc].data[42] = group as i32;

    // pick spawn tile until valid
    let m = loop {
        let m_try = (helpers::random_mod_usize(64) + 128)
            + (helpers::random_mod_usize(64) + 64) * core::constants::SERVER_MAPX as usize;
        if player::commands::plr_check_target(&gs.map, &gs.items, m_try) {
            break m_try;
        }
    };

    // configure the character

    let ch = &mut gs.characters[cc];
    ch.goto_x = (m % core::constants::SERVER_MAPX as usize) as u16;
    ch.goto_y = (m / core::constants::SERVER_MAPX as usize) as u16;
    ch.data[60] = TICKS * 20;
    ch.data[62] = 1;

    // texts (format strings)
    let t0 = b"Yes! Die, %s!";
    ch.text[0][..t0.len()].copy_from_slice(t0);
    ch.text[0][t0.len()..].fill(0);
    let t1 = b"Yahoo! An enemy! Prepare to die, %s!";
    ch.text[1][..t1.len()].copy_from_slice(t1);
    ch.text[1][t1.len()..].fill(0);
    let t3 = b"Thank you %s! Everything is better than being here.";
    ch.text[3][..t3.len()].copy_from_slice(t3);
    ch.text[3][t3.len()..].fill(0);
    ch.data[48] = 33;

    // base and attributes
    let base = (sbase * 5) as i32 + helpers::random_mod_i32(5);
    ch.data[0] = base;

    for n in 0..5 {
        let mut t = base + helpers::random_mod_i32(15);
        let diff = std::cmp::max(1, i32::from(ch.attrib[n][3]));
        t = t * 3 / diff;
        let maxv = i32::from(ch.attrib[n][2]);
        let v = std::cmp::max(10, std::cmp::min(maxv, t));
        ch.attrib[n][0] = v as u16;
    }

    for n in 0..core::skills::MAX_SKILLS {
        let mut t = base + helpers::random_mod_i32(15);
        let diff = std::cmp::max(1, i32::from(ch.skill[n][3]));
        t = t * 3 / diff;
        if ch.skill[n][2] != 0 {
            let maxv = i32::from(ch.skill[n][2]);
            ch.skill[n][0] = std::cmp::min(maxv, t) as u16;
        }
    }

    ch.hp[0] = std::cmp::max(
        50,
        std::cmp::min(i32::from(ch.hp[2]), base * 5 + helpers::random_mod_i32(50)),
    ) as u16;
    ch.end[0] = std::cmp::max(
        50,
        std::cmp::min(i32::from(ch.end[2]), base * 5 + helpers::random_mod_i32(50)),
    ) as u16;
    ch.mana[0] = std::cmp::max(
        50,
        std::cmp::min(
            i32::from(ch.mana[2]),
            base * 5 + helpers::random_mod_i32(50),
        ),
    ) as u16;

    // calculate experience points
    let mut pts = 0i32;
    for z in 0..5 {
        for m in 10..i32::from(ch.attrib[z][0]) {
            pts += points::attrib_needed(m, 3);
        }
    }
    for m in 50..i32::from(ch.hp[0]) {
        pts += points::hp_needed(m, 3);
    }
    for m in 50..i32::from(ch.end[0]) {
        pts += points::end_needed(m, 2);
    }
    for m in 50..i32::from(ch.mana[0]) {
        pts += points::mana_needed(m, 3);
    }
    for z in 0..core::skills::MAX_SKILLS {
        for m in 1..i32::from(ch.skill[z][0]) {
            pts += points::skill_needed(m, 2);
        }
    }

    ch.points_tot = pts;
    ch.gold = base * base + 1;
    ch.a_hp = 999999;
    ch.a_end = 999999;
    if ch.skill[skills::SK_MEDIT][0] > 0 {
        ch.a_mana = 1000000;
    } else {
        let mut v = 1i32;
        for _ in 0..6 {
            v *= helpers::random_mod_i32(4);
        }
        ch.a_mana = v * 100;
    }

    ch.alignment = -(helpers::random_mod_i32(7500) as i16);

    log::info!("Created random dungeon NPC from crystal (template {})", tmp);

    // Equip character based on attributes/skills
    if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 90
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 90
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            94,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            95,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            98,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            97,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            99,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            96,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 72
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 72
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            75,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            76,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            79,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            78,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            80,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            77,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 40
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 40
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            69,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            71,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            73,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            72,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            74,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            70,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 24
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 24
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            63,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            65,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            67,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            66,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            68,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            64,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 16
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 16
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            57,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            59,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            61,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            60,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            62,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            58,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 12
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 12
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            51,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            53,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            55,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            54,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            56,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            52,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 10
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 10
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            39,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_HEAD] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            42,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_BODY] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            44,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_ARMS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            43,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_LEGS] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            41,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_FEET] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            40,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_CLOAK] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    }

    // choose weapon based on skills/attribs (partial port of original logic)
    if i32::from(gs.characters[cc].skill[skills::SK_WEAPON][0]) >= 60
        && i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 50
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 75
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            125,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_RHAND] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].skill[skills::SK_WEAPON][0]) >= 45
        && i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 40
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 60
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            38,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_RHAND] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].skill[skills::SK_WEAPON][0]) >= 30
        && i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 30
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 40
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            37,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_RHAND] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].skill[skills::SK_WEAPON][0]) >= 15
        && i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 20
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 24
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            36,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_RHAND] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    } else if i32::from(gs.characters[cc].skill[skills::SK_WEAPON][0]) >= 1
        && i32::from(gs.characters[cc].attrib[core::constants::AT_AGIL as usize][0]) >= 10
        && i32::from(gs.characters[cc].attrib[core::constants::AT_STREN as usize][0]) >= 12
    {
        let tmp = populate::pop_create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            35,
            cc,
        );
        if tmp != 0 {
            gs.characters[cc].worn[core::constants::WN_RHAND] = tmp as u32;
            gs.items[tmp].carried = cc as u16;
        }
    }

    // occasional extra items (partial port)
    if helpers::random_mod_i32(30) == 0
        && gs.characters[cc].data[0] > 5
        && let Some(it) = God::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            helpers::random_mod_usize(2) + 273,
        )
    {
        God::give_character_item(gs, cc, it);
    }
    if helpers::random_mod_i32(60) == 0
        && gs.characters[cc].data[0] > 15
        && let Some(it) = God::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            helpers::random_mod_usize(2) + 192,
        )
    {
        God::give_character_item(gs, cc, it);
    }
    if helpers::random_mod_i32(150) == 0
        && gs.characters[cc].data[0] > 20
        && let Some(it) = God::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            helpers::random_mod_usize(9) + 181,
        )
    {
        God::give_character_item(gs, cc, it);
    }

    // update character state
    do_update_char(&mut gs.characters, cc);

    need
}

/// Handles the legacy `use_crystal` item-use hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `use_crystal` hook.
///
/// # Returns
///
/// * `true` when `use_crystal` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `use_crystal` is outside the corresponding game-state collection.
pub fn use_crystal(gs: &mut GameState, cn: usize, item_idx: usize) -> bool {
    let mut cnt = 0;

    // Call use_crystal_sub until it returns <= 4, up to 4 times
    while use_crystal_sub(gs, cn, item_idx) > 4 && cnt < 4 {
        cnt += 1;
    }

    cnt == 0
}

/// Handles the legacy `use_mine_respawn` item-use hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `_cn` - Character index reserved for this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `use_mine_respawn` hook.
///
/// # Returns
///
/// * `true` when `use_mine_respawn` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `use_mine_respawn` is outside the corresponding game-state collection.
pub fn use_mine_respawn(gs: &mut GameState, _cn: usize, item_idx: usize) -> bool {
    // Get group, template, and max count from item data
    let (group, template, max_cnt) = {
        let item = &gs.items[item_idx];
        (
            item.data[0] as i32,
            item.data[1] as usize,
            item.data[2] as i32,
        )
    };

    // Check if mine wall items exist (data[3-9])
    for n in 3..10 {
        let map_idx = gs.items[item_idx].data[n] as usize;
        if map_idx == 0 {
            break;
        }

        // Check if there's a mine wall item at that location
        let in2 = gs.map[map_idx].it as usize;
        if in2 == 0 {
            return false;
        }

        let driver = gs.items[in2].driver;
        if driver != 26 {
            return false;
        }
    }

    // Count active NPCs in this group
    let cnt = {
        let mut count = 0;
        for n in 1..core::constants::MAXCHARS {
            if gs.characters[n].used == core::constants::USE_ACTIVE
                && (gs.characters[n].flags & CharacterFlags::Body.bits()) == 0
                && gs.characters[n].data[42] == group
            {
                count += 1;
            }
        }
        count
    };

    // Don't spawn if too many NPCs already
    if cnt > max_cnt {
        return false;
    }

    // create the NPC from template
    let cc = match populate::pop_create_char(gs, template, false) {
        Some(cc) => cc,
        None => return false,
    };

    // drop the character near the mine item
    let (item_x, item_y) = (gs.items[item_idx].x, gs.items[item_idx].y);
    if !God::drop_char_fuzzy(gs, cc, item_x as usize, item_y as usize) {
        log::warn!("use_mine_respawn ({},{}): drop_char failed", item_x, item_y);
        // cleanup on failure
        God::destroy_items(&mut gs.items, &mut gs.characters, cc);
        gs.characters[cc].used = core::constants::USE_EMPTY;

        return false;
    }

    // ensure the new character is visible/updated
    do_update_char(&mut gs.characters, cc);

    true
}

/// Handles the legacy `mine_wall` item-use hook.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `cn` - Character index executing this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `mine_wall` hook.
///
/// # Returns
///
/// * Value produced by the legacy `mine_wall` implementation.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `mine_wall` is outside the corresponding game-state collection.
pub fn mine_wall(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &[core::types::Character],
    effects: &mut [core::types::Effect],
    cn: usize,
    item_idx: usize,
) -> i32 {
    // If no item provided, get it from the map
    let in_idx = if item_idx == 0 {
        let (x, y) = {
            if cn == 0 {
                (0, 0)
            } else {
                (characters[cn].x as usize, characters[cn].y as usize)
            }
        };
        let m = x + y * core::constants::SERVER_MAPX as usize;
        let map_item = map[m].it;
        if map_item == 0 {
            return 0;
        }
        map_item as usize
    } else {
        item_idx
    };

    // Get original template, position, and carried status
    let (temp, item_x, item_y, carried, should_rebuild) = {
        (
            items[in_idx].data[0] as usize,
            i32::from(items[in_idx].x),
            i32::from(items[in_idx].y),
            items[in_idx].carried,
            items[in_idx].data[3] != 0,
        )
    };

    // Add rebuild wall effect if data[3] is set
    if should_rebuild {
        // Use the template id as the effect parameter (matches original server behavior)
        let temp_id = items[in_idx].temp;
        EffectManager::fx_add_effect(
            effects,
            10,
            core::constants::TICKS * 60 * 15,
            item_x,
            item_y,
            i32::from(temp_id),
        );
        log::info!("mine_wall: added rebuild effect (temp={})", temp_id);
    }

    // Replace the item with a copy of the item template (it_temp[temp]) and
    // restore position/carried/temp fields (this mirrors the original C++ behavior).
    let template_copy = item_templates[temp];

    items[in_idx] = template_copy;
    items[in_idx].x = item_x as u16;
    items[in_idx].y = item_y as u16;
    items[in_idx].carried = carried;
    items[in_idx].temp = temp as u16;
    if carried != 0 {
        items[in_idx].flags |= ItemFlags::IF_UPDATE.bits();
    }

    items[in_idx].data[2] as i32
}

/// Handles the legacy `use_mine` item-use hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `use_mine` hook.
///
/// # Returns
///
/// * `true` when `use_mine` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `use_mine` is outside the corresponding game-state collection.
pub fn use_mine(gs: &mut GameState, cn: usize, item_idx: usize) -> bool {
    // Get character strength
    let mut str = { i32::from(gs.characters[cn].attrib[AT_STREN as usize][5]) };

    // Check and subtract endurance
    let insufficient_endurance = {
        if gs.characters[cn].a_end < 1500 {
            true
        } else {
            gs.characters[cn].a_end -= 1000;
            false
        }
    };

    if insufficient_endurance {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            "You're too exhausted to continue digging.\n",
        );

        gs.characters[cn].misc_action = 0; // DR_IDLE

        return false;
    }

    // Check for proper tools in right hand
    let (has_pickaxe, has_weapon) = {
        let in2 = gs.characters[cn].worn[WN_RHAND] as usize;
        if in2 != 0 {
            let temp = gs.items[in2].temp as usize;
            (temp == IT_MINE_PICKAXE, true)
        } else {
            (false, false)
        }
    };

    if has_weapon {
        if has_pickaxe {
            item_damage_weapon(
                &mut gs.items,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                str / 10,
            );
            str *= 2;
        } else {
            item_damage_weapon(
                &mut gs.items,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                str * 10,
            );
            str /= 4;
        }
        char_play_sound(&mut gs.outbox, cn, 11, -150, 0);
        do_area_sound(
            &gs.map,
            &gs.characters,
            &mut gs.outbox,
            cn,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
            11,
        );
    } else {
        str /= 10;
        let low_health = {
            if gs.characters[cn].a_hp < 10000 {
                true
            } else {
                gs.characters[cn].a_hp -= 500;
                false
            }
        };

        if low_health {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                "You don't want to kill yourself beating at this wall with your bare hands, so you stop.\n",
            );
            {
                gs.characters[cn].misc_action = 0; // DR_IDLE
            };
            return false;
        }
    }

    // Apply damage to mine wall
    let tmp = {
        let current = gs.items[item_idx].data[1] as i32;
        let new_val = current - str;
        if new_val > 0 {
            gs.items[item_idx].data[1] = new_val as u32;
        }
        new_val
    };

    if tmp <= 0 {
        // Wall destroyed
        let (x, y) = (gs.items[item_idx].x, gs.items[item_idx].y);
        reset_go(
            &gs.map,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
        );
        remove_lights(
            &mut gs.map,
            &mut gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
        );

        let _result = mine_wall(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &gs.characters,
            &mut gs.effects,
            cn,
            item_idx,
        );

        reset_go(
            &gs.map,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
        );
        add_lights(
            &mut gs.map,
            &mut gs.items,
            &gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            i32::from(x),
            i32::from(y),
        );
    }

    false
}

/// Handles the legacy `use_mine_fast` item-use hook.
///
/// # Arguments
///
/// * `gs` - Active game state used by this legacy driver hook.
/// * `cn` - Character index executing this legacy driver hook.
/// * `item_idx` - Value passed through to the legacy `use_mine_fast` hook.
///
/// # Returns
///
/// * `true` when `use_mine_fast` reports that it handled the legacy action, otherwise `false`.
///
/// # Panics
///
/// * Panics if any legacy id or index parameter used by `use_mine_fast` is outside the corresponding game-state collection.
pub fn use_mine_fast(gs: &mut GameState, cn: usize, item_idx: usize) -> bool {
    if cn == 0 {
        return false;
    }

    let carried = gs.items[item_idx].carried;
    if carried != 0 {
        return false;
    }

    // Get item position and template
    let (x, y, temp) = {
        (
            gs.items[item_idx].x,
            gs.items[item_idx].y,
            gs.items[item_idx].temp,
        )
    };

    EffectManager::fx_add_effect(
        &mut gs.effects,
        10,
        core::constants::TICKS * 60 * 15,
        i32::from(x),
        i32::from(y),
        i32::from(temp),
    );

    reset_go(
        &gs.map,
        &mut gs.see_map,
        &mut gs.vis,
        i32::from(x),
        i32::from(y),
    );
    remove_lights(
        &mut gs.map,
        &mut gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        i32::from(x),
        i32::from(y),
    );

    // Remove item from map
    gs.map[x as usize + y as usize * SERVER_MAPX as usize].it = 0;
    gs.items[item_idx].used = USE_EMPTY;

    reset_go(
        &gs.map,
        &mut gs.see_map,
        &mut gs.vis,
        i32::from(x),
        i32::from(y),
    );
    add_lights(
        &mut gs.map,
        &mut gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        i32::from(x),
        i32::from(y),
    );

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_state::GameState;
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{AT_STREN, ItemFlags, USE_ACTIVE, USE_EMPTY, WN_RHAND};

    /// Places a minimal active item at a stable map coordinate.
    fn make_wall_item(gs: &mut GameState, item_idx: usize) {
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].x = 10;
        gs.items[item_idx].y = 10;
    }

    /// Installs the template copied by `mine_wall` when a wall breaks.
    fn make_replacement_template(gs: &mut GameState, template_id: usize) {
        gs.item_templates[template_id] = core::types::Item::default();
        gs.item_templates[template_id].used = USE_ACTIVE;
        gs.item_templates[template_id].driver = 26;
        gs.item_templates[template_id].data[2] = 123;
    }

    #[test]
    fn use_crystal_sub_returns_zero_when_group_has_no_spawn_need() {
        with_test_gs(|gs| {
            let crystal = 1;
            make_wall_item(gs, crystal);
            gs.items[crystal].data[1] = 0;

            assert_eq!(use_crystal_sub(gs, 0, crystal), 0);
        });
    }

    #[test]
    fn use_mine_respawn_refuses_when_linked_wall_is_missing() {
        with_test_gs(|gs| {
            let spawner = 1;
            make_wall_item(gs, spawner);
            gs.items[spawner].data[0] = 12;
            gs.items[spawner].data[1] = 2;
            gs.items[spawner].data[2] = 1;
            gs.items[spawner].data[3] = 10 + 10 * SERVER_MAPX as u32;

            assert!(!use_mine_respawn(gs, 0, spawner));
        });
    }

    #[test]
    fn mine_wall_replaces_wall_with_template_and_preserves_runtime_fields() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let wall = 1;
            let template_id = 45;
            make_wall_item(gs, wall);
            make_replacement_template(gs, template_id);
            gs.items[wall].carried = cn as u16;
            gs.items[wall].data[0] = template_id as u32;

            assert_eq!(
                mine_wall(
                    &gs.map,
                    &mut gs.items,
                    &gs.item_templates,
                    &gs.characters,
                    &mut gs.effects,
                    cn,
                    wall
                ),
                123
            );

            assert_eq!(gs.items[wall].temp as usize, template_id);
            assert_eq!(gs.items[wall].x, 10);
            assert_eq!(gs.items[wall].y, 10);
            assert_eq!(gs.items[wall].carried as usize, cn);
            assert_eq!(gs.items[wall].driver, 26);
            assert_ne!(gs.items[wall].flags & ItemFlags::IF_UPDATE.bits(), 0);
        });
    }

    #[test]
    fn mine_wall_returns_zero_when_character_tile_has_no_wall_item() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);

            assert_eq!(
                mine_wall(
                    &gs.map,
                    &mut gs.items,
                    &gs.item_templates,
                    &gs.characters,
                    &mut gs.effects,
                    cn,
                    0
                ),
                0
            );
        });
    }

    #[test]
    fn use_mine_stops_when_exhausted_without_damaging_wall() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let wall = 1;
            make_wall_item(gs, wall);
            gs.items[wall].data[1] = 50;
            gs.characters[cn].a_end = 1_499;
            gs.characters[cn].misc_action = 7;

            assert!(!use_mine(gs, cn, wall));

            assert_eq!(gs.characters[cn].a_end, 1_499);
            assert_eq!(gs.characters[cn].misc_action, 0);
            assert_eq!(gs.items[wall].data[1], 50);
        });
    }

    #[test]
    fn use_mine_bare_hands_spends_resources_and_damages_wall() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let wall = 1;
            make_wall_item(gs, wall);
            gs.items[wall].data[1] = 100;
            gs.characters[cn].attrib[AT_STREN as usize][5] = 50;
            gs.characters[cn].a_end = 2_000;
            gs.characters[cn].a_hp = 20_000;

            assert!(!use_mine(gs, cn, wall));

            assert_eq!(gs.characters[cn].a_end, 1_000);
            assert_eq!(gs.characters[cn].a_hp, 19_500);
            assert_eq!(gs.items[wall].data[1], 95);
        });
    }

    #[test]
    fn use_mine_fast_removes_uncarried_wall_from_map() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let wall = 1;
            make_wall_item(gs, wall);
            gs.items[wall].temp = 45;
            // y >= 64 overflows a u16 `y * SERVER_MAPX` index.
            gs.items[wall].y = 200;
            let map_idx =
                gs.items[wall].x as usize + gs.items[wall].y as usize * SERVER_MAPX as usize;
            gs.map[map_idx].it = wall as u32;

            assert!(use_mine_fast(gs, cn, wall));

            assert_eq!(gs.map[map_idx].it, 0);
            assert_eq!(gs.items[wall].used, USE_EMPTY);
        });
    }

    #[test]
    fn use_mine_fast_refuses_carried_wall() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let wall = 1;
            make_wall_item(gs, wall);
            gs.items[wall].carried = cn as u16;
            gs.characters[cn].worn[WN_RHAND] = wall as u32;

            assert!(!use_mine_fast(gs, cn, wall));

            assert_eq!(gs.items[wall].used, USE_ACTIVE);
        });
    }
}
