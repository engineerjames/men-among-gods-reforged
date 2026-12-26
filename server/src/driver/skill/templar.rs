use super::common::{
    add_skill_cooldown, add_spell, effective_resist, skill_knee_300, skill_on_cooldown,
    unbuffed_skill_power,
};
use super::{hostile_cast_preflight, resolve_offensive_target};
use crate::chlog;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::state::combat::{may_aoe_attack, remember_pvp};
use crate::state::logging::{do_area_sound, do_character_log};
use core::constants::{CharacterFlags, ItemFlags, TICKS};
use core::skills::{
    SK_CONTAGION, SK_CURSE, SK_DISARM, SK_GASH, SK_GUNPOWDER_FLASH, SK_INNER_STRENGTH,
    SK_INNER_STRENGTH2, SK_RAINS_OF_RENEWAL, SK_RESIST, SK_SEEING_RED, SK_SEEING_RED2, SK_STUN,
    SK_SUNS_BLESSING, SK_SUNS_BLESSING2, SK_THUNDEROUS_FURY, SK_WARCRY, SK_WARCRY2, SK_WEAPON,
};
use core::types::FontColor;

/// Attempts to apply Warcry effects to one target.
///
/// # Arguments
///
/// * `gs` - Active game state used for attack validation, item creation, and effects.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Warcry power checked against target resistance.
///
/// # Returns
///
/// * `true` when Warcry effects were applied, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or a created spell item index is invalid.
pub fn warcry(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    if gs.characters[cn].attack_cn as usize != co && gs.characters[co].alignment == 10000 {
        return false;
    }

    if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, co) {
        return false;
    }

    if power
        < effective_resist(
            &gs.talent_runtime,
            cn,
            i32::from(gs.characters[co].skill[SK_RESIST][5]),
        )
    {
        return false;
    }

    for n in 1..10 {
        if gs.characters[cn].data[n] as usize == co {
            return false;
        }
    }

    if (gs.characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        return false;
    }

    if gs.characters[co].flags & CharacterFlags::SpellIgnore.bits() == 0 {
        gs.do_notify_character(
            co as u32,
            i32::from(core::constants::NT_GOTHIT),
            cn as i32,
            0,
            0,
            0,
        );
    }

    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_warcry");
        return false;
    }
    let in_idx = in_opt.unwrap();

    {
        let mut name_bytes = [0u8; 40];
        let name = b"War-Stun";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_idx].name = name_bytes;
        gs.items[in_idx].flags |= ItemFlags::IF_SPELL.bits();
        gs.items[in_idx].sprite[1] = 91;
        gs.items[in_idx].duration = core::constants::TICKS as u32 * 3;
        gs.items[in_idx].active = core::constants::TICKS as u32 * 3;
        gs.items[in_idx].temp = SK_WARCRY2 as u16;
        gs.items[in_idx].power = power as u32;
    }

    add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_idx);

    let in2_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in2_opt.is_none() {
        log::error!("god_create_item failed in skill_warcry");
        return false;
    }
    let in2 = in2_opt.unwrap();
    {
        let mut name_bytes = [0u8; 40];
        let name = b"Warcry";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in2].name = name_bytes;
        gs.items[in2].flags |= ItemFlags::IF_SPELL.bits();
        for n in 0..5 {
            gs.items[in2].attrib[n][1] = -15;
        }
        gs.items[in2].sprite[1] = 89;
        gs.items[in2].duration = (TICKS * 60) as u32;
        gs.items[in2].active = (TICKS * 60) as u32;
        gs.items[in2].temp = SK_WARCRY as u16;
        gs.items[in2].power = (power / 2) as u32;
    }

    add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in2);

    let co_name = gs.characters[co].get_name().to_owned();
    chlog!(cn, "Cast Warcry on {}", co_name);

    EffectManager::fx_add_effect(
        &mut gs.effects,
        5,
        0,
        i32::from(gs.characters[co].x),
        i32::from(gs.characters[co].y),
        0,
    );

    true
}

/// Handles direct player/NPC use of the Warcry skill over nearby targets.
///
/// # Arguments
///
/// * `gs` - Active game state used for endurance costs, nearby target lookup, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` is invalid or a scanned map index is invalid.
pub fn skill_warcry(gs: &mut GameState, cn: usize) {
    if gs.characters[cn].a_end < 150 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }

    gs.characters[cn].a_end -= 150 * 1000;

    let power = i32::from(gs.characters[cn].skill[SK_WARCRY][5]);

    let xf = std::cmp::max(1, i32::from(gs.characters[cn].x) - 10);
    let yf = std::cmp::max(1, i32::from(gs.characters[cn].y) - 10);
    let xt = std::cmp::min(
        core::constants::SERVER_MAPX - 1,
        i32::from(gs.characters[cn].x) + 10,
    );
    let yt = std::cmp::min(
        core::constants::SERVER_MAPY - 1,
        i32::from(gs.characters[cn].y) + 10,
    );

    let mut hit = 0;
    let mut miss = 0;
    // Inclusive bounds so the radius is 10 tiles in every direction.
    for x in xf..=xt {
        for y in yf..=yt {
            let m = (x + y * core::constants::SERVER_MAPX) as usize;
            let co = gs.map[m].ch as usize;
            if co != 0 {
                if warcry(gs, cn, co, power) {
                    remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, co);
                    let name = gs.characters[cn].get_name().to_owned();
                    do_character_log(
                        &gs.characters,
                        &mut gs.outbox,
                        co,
                        core::types::FontColor::Green,
                        &format!(
                            "You hear {}'s warcry. You feel frightened and immobilized.\n",
                            name
                        ),
                    );
                    hit += 1;
                } else {
                    let name = gs.characters[cn].get_name().to_owned();
                    do_character_log(
                        &gs.characters,
                        &mut gs.outbox,
                        co,
                        core::types::FontColor::Green,
                        &format!("You hear {}'s warcry.\n", name),
                    );
                    miss += 1;
                }
            }
        }
    }
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        core::types::FontColor::Green,
        &format!(
            "You cry out loud and clear. You affected {} of {} creatures in range.\n",
            hit,
            hit + miss
        ),
    );
}

/// Returns whether `temp` corresponds to a debuff blocked by Seeing Red.
///
/// Cooldown markers and passive buffs are intentionally excluded so that the
/// caster's own Seeing Red item still attaches.
///
/// # Arguments
///
/// * `temp` - The `item.temp` of an incoming spell attachment.
///
/// # Returns
///
/// * `true` if Seeing Red should refuse this attachment.
pub(crate) fn is_seeing_red_blocked_temp(temp: u16) -> bool {
    matches!(
        temp as usize,
        SK_STUN | SK_WARCRY2 | SK_CURSE | SK_CONTAGION | SK_GUNPOWDER_FLASH | SK_DISARM
    )
}

/// Returns whether `cn` currently has an active Seeing Red spell item.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Character index to inspect.
///
/// # Returns
///
/// * `true` if a Seeing Red buff (not just its cooldown marker) is present in
///   `character.spell[]`.
pub(crate) fn has_active_seeing_red(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
) -> bool {
    for n in 0..20 {
        let in_ = characters[cn].spell[n] as usize;
        if in_ != 0 && items[in_].temp == SK_SEEING_RED2 as u16 {
            return true;
        }
    }
    false
}

/// Active self-cast: Rains of Renewal. Spends endurance up front and attaches
/// a heal-over-time spell item that ticks via the spell processor in
/// `state/stats.rs`.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
pub fn skill_rains_of_renewal(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    // The heal-over-time item itself carries the `SK_RAINS_OF_RENEWAL` temp,
    // so it doubles as the cooldown marker: recasting is blocked until the
    // current rains run out.
    if skill_on_cooldown(items, characters, outbox, cn, SK_RAINS_OF_RENEWAL as u16) {
        return;
    }
    if characters[cn].a_end < 50 * 1000 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    characters[cn].a_end -= 50 * 1000;

    let power = i32::from(characters[cn].skill[SK_RAINS_OF_RENEWAL][5]);
    let duration = TICKS * 60;

    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_rains_of_renewal");
        return;
    }
    let in_idx = in_opt.unwrap();

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Rains of Renewal";
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 88; // TODO: assign unique spell-effect sprite ID once buff sprite assets are finalized
    item.duration = duration as u32;
    item.active = duration as u32;
    item.temp = SK_RAINS_OF_RENEWAL as u16;
    item.power = power.max(1) as u32;

    if add_spell(map, items, characters, cn, in_idx) == 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your blessing.\n",
        );
        return;
    }

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "Renewing rains wash over you.\n",
    );
    chlog!(cn, "Cast Rains of Renewal");
    EffectManager::fx_add_effect(
        effects,
        7,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );
}

/// Gash's weapon damage amplification, in percent, for a modified skill of
/// `power`: +600% at modified skill 300, half slope beyond, at least +30%.
///
/// # Arguments
///
/// * `power` - Caster's modified Gash skill (`skill[n][5]`).
///
/// # Returns
///
/// * Bonus percentage added on top of 100% weapon damage.
pub(crate) fn gash_bonus_pct(power: i32) -> i32 {
    skill_knee_300(power, 0, 600).max(30)
}

/// Sun's Blessing's attribute bonus for an unbuffed skill of `power`: +90 at
/// skill 300, half slope beyond, limited to 120.
///
/// # Arguments
///
/// * `power` - Caster's unbuffed Sun's Blessing skill.
///
/// # Returns
///
/// * Bonus in `6..=120`.
pub(crate) fn suns_blessing_bonus(power: i32) -> i16 {
    skill_knee_300(power, 6, 90).min(120) as i16
}

/// Sun's Blessing's armor and weapon value bonus: half the attribute bonus.
///
/// # Arguments
///
/// * `power` - Caster's unbuffed Sun's Blessing skill.
///
/// # Returns
///
/// * Bonus in `3..=60`.
pub(crate) fn suns_blessing_gear_bonus(power: i32) -> i8 {
    (suns_blessing_bonus(power) / 2) as i8
}

/// Inner Strength's Weapon Skill bonus for a modified skill of `power`: +150 at
/// modified skill 300, half slope beyond.
///
/// # Arguments
///
/// * `power` - Caster's modified Inner Strength skill (`skill[n][5]`).
///
/// # Returns
///
/// * Weapon Skill bonus, at least 6.
pub(crate) fn inner_strength_bonus(power: i32) -> i16 {
    skill_knee_300(power, 6, 150).min(i32::from(i16::MAX)) as i16
}

/// Active melee strike: Gash. Pays 5% of current HP and deals weapon damage
/// scaled by the Gash skill power, then enters a short cooldown.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_gash(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );
    if !hostile_cast_preflight(gs, cn, co, "You cannot gash yourself.\n") {
        return;
    }
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_GASH as u16,
    ) {
        return;
    }
    let dx = (i32::from(gs.characters[cn].x) - i32::from(gs.characters[co].x)).abs();
    let dy = (i32::from(gs.characters[cn].y) - i32::from(gs.characters[co].y)).abs();
    if dx > 1 || dy > 1 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "Your target is too far away.\n",
        );
        return;
    }

    // Self damage: 5% of current HP, halved by the talent buff (a_hp is stored in 1/1000ths).
    let self_dam_units = (gs.characters[cn].a_hp / 40).max(1);
    if gs.characters[cn].a_hp <= self_dam_units {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You are too wounded to gash yourself.\n",
        );
        return;
    }
    gs.characters[cn].a_hp -= self_dam_units;

    let weapon = i32::from(gs.characters[cn].weapon).max(1);
    let power = i32::from(gs.characters[cn].skill[SK_GASH][5]);
    let bonus_pct = gash_bonus_pct(power);
    let dam = weapon * (100 + bonus_pct) / 100 + helpers::random_mod_i32(weapon.max(1) * 3);

    let applied = gs.do_hurt(cn, co, dam, 0);
    if applied < 1 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Your blow glances off harmlessly.\n",
        );
    } else {
        let name = gs.characters[co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!("You gash {} for {} HP.\n", name, applied),
        );
        chlog!(cn, "Cast Gash on {} for {} HP", name, applied);
    }

    let tx = i32::from(gs.characters[co].x);
    let ty = i32::from(gs.characters[co].y);
    do_area_sound(
        &gs.map,
        &gs.characters,
        &mut gs.outbox,
        co,
        0,
        tx,
        ty,
        i32::from(gs.characters[cn].sound) + 4,
    );
    EffectManager::fx_add_effect(&mut gs.effects, 5, 0, tx, ty, 0);

    add_skill_cooldown(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 10,
        SK_GASH as u16,
        b"Gash Cooldown",
    );
}

/// Active self-buff: Sun's Blessing. No resource cost. The buff is shorter
/// than the cooldown, so it cannot be kept up permanently.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
pub fn skill_suns_blessing(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    if skill_on_cooldown(items, characters, outbox, cn, SK_SUNS_BLESSING as u16) {
        return;
    }
    let power = unbuffed_skill_power(items, characters, cn, SK_SUNS_BLESSING);
    let bonus = suns_blessing_bonus(power);
    let gear_bonus = suns_blessing_gear_bonus(power);
    let buff_duration = TICKS * 45;
    let cooldown_len = TICKS * 55;

    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_suns_blessing");
        return;
    }
    let in_idx = in_opt.unwrap();

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Sun's Blessing";
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 88; // TODO: assign unique spell-effect sprite ID once buff sprite assets are finalized
    item.duration = buff_duration as u32;
    item.active = buff_duration as u32;
    item.temp = SK_SUNS_BLESSING2 as u16;
    item.power = power.max(1) as u32;
    for n in 0..5 {
        item.attrib[n][1] = bonus;
    }
    item.armor[1] = gear_bonus;
    item.weapon[1] = gear_bonus;

    if add_spell(map, items, characters, cn, in_idx) == 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your blessing.\n",
        );
        return;
    }

    add_skill_cooldown(
        map,
        items,
        item_templates,
        characters,
        cn,
        cooldown_len,
        SK_SUNS_BLESSING as u16,
        b"Sun's Blessing Cooldown",
    );

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "The sun's blessing strengthens you.\n",
    );
    chlog!(cn, "Cast Sun's Blessing");
    EffectManager::fx_add_effect(
        effects,
        6,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );
}

/// Active self-buff: Seeing Red. Spends endurance; while active the caster
/// gains a large temporary weapon-skill bonus and refuses to receive new
/// stun/curse/gunpowder-flash/disarm style debuff attachments.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
pub fn skill_seeing_red(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    if skill_on_cooldown(items, characters, outbox, cn, SK_SEEING_RED as u16) {
        return;
    }
    if characters[cn].a_end < 75 * 1000 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    characters[cn].a_end -= 75 * 1000;

    let power = i32::from(characters[cn].skill[SK_SEEING_RED][5]);
    // Flat weapon[1] bonus of 3x the caster's current weapon value, i8-capped
    // at 127 (reached at weapon value 43).
    let weapon = (i32::from(characters[cn].weapon) * 3).clamp(3, 127) as i8;
    let duration = TICKS * (15 + (power / 5).clamp(0, 75));
    let cooldown_len = TICKS * 60;

    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_seeing_red");
        return;
    }
    let in_idx = in_opt.unwrap();

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Seeing Red";
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 88; // TODO: assign unique spell-effect sprite ID once buff sprite assets are finalized
    item.duration = duration as u32;
    item.active = duration as u32;
    item.temp = SK_SEEING_RED2 as u16;
    item.power = power.max(1) as u32;
    item.weapon[1] = weapon;

    if add_spell(map, items, characters, cn, in_idx) == 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your fury.\n",
        );
        return;
    }

    add_skill_cooldown(
        map,
        items,
        item_templates,
        characters,
        cn,
        cooldown_len,
        SK_SEEING_RED as u16,
        b"Seeing Red Cooldown",
    );

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "You are seeing red!\n",
    );
    chlog!(cn, "Cast Seeing Red");
    EffectManager::fx_add_effect(
        effects,
        5,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );
}

/// Active AoE: Thunderous Fury. Upgraded Warcry that stuns every nearby
/// hostile and deals a weakened blast of damage to each. Long cooldown.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_thunderous_fury(gs: &mut GameState, cn: usize) {
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_THUNDEROUS_FURY as u16,
    ) {
        return;
    }
    if gs.characters[cn].a_end < 250 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    gs.characters[cn].a_end -= 250 * 1000;

    let power = i32::from(gs.characters[cn].skill[SK_THUNDEROUS_FURY][5]);
    let blast_base = ((power * 3) / 4).max(1);

    let xf = std::cmp::max(1, i32::from(gs.characters[cn].x) - 10);
    let yf = std::cmp::max(1, i32::from(gs.characters[cn].y) - 10);
    let xt = std::cmp::min(
        core::constants::SERVER_MAPX - 1,
        i32::from(gs.characters[cn].x) + 10,
    );
    let yt = std::cmp::min(
        core::constants::SERVER_MAPY - 1,
        i32::from(gs.characters[cn].y) + 10,
    );

    let mut hit = 0;
    let mut miss = 0;
    // Inclusive bounds so the radius is 10 tiles in every direction.
    for x in xf..=xt {
        for y in yf..=yt {
            let m = (x + y * core::constants::SERVER_MAPX) as usize;
            let co = gs.map[m].ch as usize;
            if co == 0 || co == cn {
                continue;
            }
            if warcry(gs, cn, co, power) {
                remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, co);
                let name = gs.characters[cn].get_name().to_owned();
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    co,
                    FontColor::Green,
                    &format!("{}'s thunderous fury crashes over you!\n", name),
                );
                let dam = blast_base + helpers::random_mod_i32(blast_base);
                // Spell-type damage (like Blast) so armor does not swallow it.
                let _ = gs.do_hurt(cn, co, dam, 1);
                let tx = i32::from(gs.characters[co].x);
                let ty = i32::from(gs.characters[co].y);
                EffectManager::fx_add_effect(&mut gs.effects, 5, 0, tx, ty, 0);
                hit += 1;
            } else {
                miss += 1;
            }
        }
    }

    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!(
            "Your thunderous fury strikes {} of {} foes.\n",
            hit,
            hit + miss
        ),
    );
    chlog!(cn, "Cast Thunderous Fury ({} hits)", hit);

    add_skill_cooldown(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 30,
        SK_THUNDEROUS_FURY as u16,
        b"Thunderous Fury Cooldown",
    );
}

/// Active AoE + self buff: Inner Strength. Upgraded Warcry that stuns nearby
/// hostiles and grants the caster a temporary weapon-skill bonus.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_inner_strength(gs: &mut GameState, cn: usize) {
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_INNER_STRENGTH as u16,
    ) {
        return;
    }
    if gs.characters[cn].a_end < 200 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    gs.characters[cn].a_end -= 200 * 1000;

    let power = i32::from(gs.characters[cn].skill[SK_INNER_STRENGTH][5]);
    let buff_amount = inner_strength_bonus(power);
    let buff_duration = TICKS * 90;

    // Self weapon-skill buff item.
    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_inner_strength");
        return;
    }
    let in_idx = in_opt.unwrap();

    let item = &mut gs.items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Inner Strength";
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 88; // TODO: assign unique spell-effect sprite ID once buff sprite assets are finalized
    item.duration = buff_duration as u32;
    item.active = buff_duration as u32;
    item.temp = SK_INNER_STRENGTH2 as u16;
    item.power = power.max(1) as u32;
    item.skill[SK_WEAPON][1] = buff_amount;

    if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_idx) == 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your shout.\n",
        );
        return;
    }

    // AoE stun (Warcry behaviour) over the surrounding tiles.
    let xf = std::cmp::max(1, i32::from(gs.characters[cn].x) - 10);
    let yf = std::cmp::max(1, i32::from(gs.characters[cn].y) - 10);
    let xt = std::cmp::min(
        core::constants::SERVER_MAPX - 1,
        i32::from(gs.characters[cn].x) + 10,
    );
    let yt = std::cmp::min(
        core::constants::SERVER_MAPY - 1,
        i32::from(gs.characters[cn].y) + 10,
    );

    let mut hit = 0;
    let mut miss = 0;
    // Inclusive bounds so the radius is 10 tiles in every direction.
    for x in xf..=xt {
        for y in yf..=yt {
            let m = (x + y * core::constants::SERVER_MAPX) as usize;
            let co = gs.map[m].ch as usize;
            if co == 0 || co == cn {
                continue;
            }
            if warcry(gs, cn, co, power) {
                remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, co);
                hit += 1;
            } else {
                miss += 1;
            }
        }
    }

    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!(
            "Inner strength steadies you; {} of {} foes are shaken.\n",
            hit,
            hit + miss
        ),
    );
    chlog!(cn, "Cast Inner Strength ({} hits)", hit);

    add_skill_cooldown(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 30,
        SK_INNER_STRENGTH as u16,
        b"Inner Strength Cooldown",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::skill::common::is_exhausted;
    use crate::driver::skill::tests::{active_spell_item, caster_and_target, place_attacker};
    use crate::test_helpers::with_test_gs;
    use core::skills::{SK_BLESS, SK_RAINS_OF_RENEWAL};

    #[test]
    fn seeing_red_blocks_only_crowd_control_temps() {
        for temp in [
            SK_STUN,
            SK_WARCRY2,
            SK_CURSE,
            SK_CONTAGION,
            SK_GUNPOWDER_FLASH,
            SK_DISARM,
        ] {
            assert!(is_seeing_red_blocked_temp(temp as u16), "temp {temp}");
        }
        for temp in [SK_WARCRY, SK_SEEING_RED, SK_SEEING_RED2, SK_BLESS] {
            assert!(!is_seeing_red_blocked_temp(temp as u16), "temp {temp}");
        }
    }

    #[test]
    fn warcry_stuns_and_weakens_the_target() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);

            assert!(warcry(gs, cn, co, 40));

            let stun = active_spell_item(gs, co, SK_WARCRY2).expect("war-stun");
            assert_eq!(gs.items[stun].power, 40);
            assert_eq!(gs.items[stun].active, TICKS as u32 * 3);

            let weaken = active_spell_item(gs, co, SK_WARCRY).expect("warcry");
            assert_eq!(gs.items[weaken].power, 20);
            assert!(gs.items[weaken].attrib.iter().all(|a| a[1] == -15));
        });
    }

    #[test]
    fn warcry_spares_resistant_immortal_and_friendly_targets() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);

            gs.characters[co].skill[SK_RESIST][5] = 100;
            assert!(!warcry(gs, cn, co, 40));
            gs.characters[co].skill[SK_RESIST][5] = 0;

            gs.characters[co].flags |= CharacterFlags::Immortal.bits();
            assert!(!warcry(gs, cn, co, 40));
            gs.characters[co].flags &= !CharacterFlags::Immortal.bits();

            gs.characters[cn].data[3] = co as i32;
            assert!(!warcry(gs, cn, co, 40));
            gs.characters[cn].data[3] = 0;

            gs.characters[co].alignment = 10000;
            assert!(!warcry(gs, cn, co, 40));

            assert!(active_spell_item(gs, co, SK_WARCRY2).is_none());
        });
    }

    #[test]
    fn skill_warcry_requires_endurance() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_WARCRY][5] = 40;
            gs.characters[cn].a_end = 149_000;

            skill_warcry(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 149_000);
            assert!(active_spell_item(gs, co, SK_WARCRY2).is_none());
        });
    }

    #[test]
    fn skill_warcry_spends_endurance_and_hits_nearby_enemies() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            place_attacker(gs, cn, 3, 0, 5);
            gs.characters[cn].skill[SK_WARCRY][5] = 40;
            gs.characters[cn].a_end = 200_000;

            skill_warcry(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 50_000);
            assert!(active_spell_item(gs, co, SK_WARCRY2).is_some());
            assert!(active_spell_item(gs, 3, SK_WARCRY2).is_some());
            assert!(active_spell_item(gs, cn, SK_WARCRY2).is_none());
        });
    }

    #[test]
    fn rains_of_renewal_applies_a_buff_that_blocks_recasting() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_RAINS_OF_RENEWAL][5] = 0;
            gs.characters[cn].a_end = 49_000;

            skill_rains_of_renewal(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert_eq!(gs.characters[cn].a_end, 49_000);
            assert!(active_spell_item(gs, cn, SK_RAINS_OF_RENEWAL).is_none());

            gs.characters[cn].a_end = 120_000;
            skill_rains_of_renewal(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            let in_ = active_spell_item(gs, cn, SK_RAINS_OF_RENEWAL).expect("rains");
            assert_eq!(gs.items[in_].power, 1);
            assert_eq!(gs.items[in_].active, (TICKS * 60) as u32);
            assert_eq!(gs.characters[cn].a_end, 70_000);

            skill_rains_of_renewal(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert_eq!(gs.characters[cn].a_end, 70_000);
            assert_eq!(active_spell_item(gs, cn, SK_RAINS_OF_RENEWAL), Some(in_));
        });
    }

    #[test]
    fn suns_blessing_grants_bonuses_and_a_separate_cooldown() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_SUNS_BLESSING][5] = 40;

            skill_suns_blessing(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );

            let buff = active_spell_item(gs, cn, SK_SUNS_BLESSING2).expect("buff");
            assert!(gs.items[buff].attrib.iter().all(|a| a[1] == 17));
            assert_eq!(gs.items[buff].armor[1], 8);
            assert_eq!(gs.items[buff].weapon[1], 8);
            assert_eq!(gs.items[buff].active, (TICKS * 45) as u32);

            let cooldown = active_spell_item(gs, cn, SK_SUNS_BLESSING).expect("cooldown");
            assert_eq!(gs.items[cooldown].active, (TICKS * 55) as u32);

            skill_suns_blessing(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert_eq!(active_spell_item(gs, cn, SK_SUNS_BLESSING2), Some(buff));
        });
    }

    #[test]
    fn suns_blessing_bonus_is_capped() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_SUNS_BLESSING][5] = 1000;

            skill_suns_blessing(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );

            let buff = active_spell_item(gs, cn, SK_SUNS_BLESSING2).expect("buff");
            assert!(gs.items[buff].attrib.iter().all(|a| a[1] == 120));
            assert_eq!(gs.items[buff].armor[1], 60);
            assert_eq!(gs.items[buff].weapon[1], 60);
        });
    }

    #[test]
    fn templar_bonuses_reach_their_design_value_at_skill_300() {
        assert_eq!(gash_bonus_pct(0), 30);
        assert_eq!(gash_bonus_pct(150), 300);
        assert_eq!(gash_bonus_pct(300), 600);
        assert_eq!(gash_bonus_pct(450), 750);

        assert_eq!(suns_blessing_bonus(0), 6);
        assert_eq!(suns_blessing_bonus(300), 90);
        assert_eq!(suns_blessing_bonus(450), 111);
        assert_eq!(suns_blessing_bonus(2000), 120);
        assert_eq!(suns_blessing_gear_bonus(0), 3);
        assert_eq!(suns_blessing_gear_bonus(300), 45);
        assert_eq!(suns_blessing_gear_bonus(2000), 60);

        assert_eq!(inner_strength_bonus(0), 6);
        assert_eq!(inner_strength_bonus(300), 150);
        assert_eq!(inner_strength_bonus(450), 186);
    }

    #[test]
    fn gash_requires_an_adjacent_target() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            place_attacker(gs, cn, co, 2, 0);
            gs.characters[cn].a_hp = 100_000;

            skill_gash(gs, cn);

            assert_eq!(gs.characters[cn].a_hp, 100_000);
            assert!(active_spell_item(gs, cn, SK_GASH).is_none());
        });
    }

    #[test]
    fn gash_is_refused_when_too_wounded_or_recharging() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].a_hp = 1;

            skill_gash(gs, cn);
            assert_eq!(gs.characters[cn].a_hp, 1);
            assert!(active_spell_item(gs, cn, SK_GASH).is_none());

            gs.characters[cn].a_hp = 100_000;
            add_skill_cooldown(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                10,
                SK_GASH as u16,
                b"Gash Cooldown",
            );
            skill_gash(gs, cn);
            assert_eq!(gs.characters[cn].a_hp, 100_000);
        });
    }

    #[test]
    fn endurance_skills_do_nothing_without_enough_endurance() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].a_end = 74_000;

            skill_seeing_red(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            skill_thunderous_fury(gs, cn);
            skill_inner_strength(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 74_000);
            assert!(gs.characters[cn].spell.iter().all(|&s| s == 0));
            assert!(!is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));
        });
    }

    #[test]
    fn seeing_red_spends_endurance_and_starts_cooldown() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_SEEING_RED][5] = 50;
            gs.characters[cn].weapon = 10;
            gs.characters[cn].a_end = 100_000;

            skill_seeing_red(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );

            assert_eq!(gs.characters[cn].a_end, 25_000);
            assert!(has_active_seeing_red(&gs.items, &gs.characters, cn));
            assert!(skill_on_cooldown(
                &gs.items,
                &gs.characters,
                &mut gs.outbox,
                cn,
                SK_SEEING_RED as u16
            ));

            // The cooldown marker must not replace the buff item.
            let buff = active_spell_item(gs, cn, SK_SEEING_RED2).expect("buff");
            assert_eq!(gs.items[buff].weapon[1], 30);
            assert_eq!(gs.items[buff].active, (TICKS * 25) as u32);
            let cooldown = active_spell_item(gs, cn, SK_SEEING_RED).expect("cooldown");
            assert_ne!(cooldown, buff);
            assert_eq!(gs.items[cooldown].active, (TICKS * 60) as u32);

            gs.characters[cn].a_end = 100_000;
            skill_seeing_red(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert_eq!(gs.characters[cn].a_end, 100_000);
        });
    }

    #[test]
    fn thunderous_fury_spends_endurance_and_starts_cooldown() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            // Nobody else on the map, so no damage is dealt.
            gs.characters[2].used = core::constants::USE_EMPTY;
            gs.map[11 + 10 * core::constants::SERVER_MAPX as usize].ch = 0;
            gs.characters[cn].a_end = 300_000;

            skill_thunderous_fury(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 50_000);
            let in_ = active_spell_item(gs, cn, SK_THUNDEROUS_FURY).expect("cooldown");
            assert_eq!(gs.items[in_].active, (TICKS * 30) as u32);
        });
    }

    #[test]
    fn inner_strength_spends_endurance_and_shakes_nearby_foes() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_INNER_STRENGTH][5] = 50;
            gs.characters[cn].a_end = 300_000;

            skill_inner_strength(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 100_000);
            assert!(active_spell_item(gs, co, SK_WARCRY2).is_some());
            assert!(skill_on_cooldown(
                &gs.items,
                &gs.characters,
                &mut gs.outbox,
                cn,
                SK_INNER_STRENGTH as u16
            ));

            // The cooldown marker must not replace the buff item.
            let buff = active_spell_item(gs, cn, SK_INNER_STRENGTH2).expect("buff");
            assert_eq!(gs.items[buff].skill[SK_WEAPON][1], 30);
            assert_eq!(gs.items[buff].active, (TICKS * 90) as u32);
            let cooldown = active_spell_item(gs, cn, SK_INNER_STRENGTH).expect("cooldown");
            assert_ne!(cooldown, buff);
            assert_eq!(gs.items[cooldown].active, (TICKS * 30) as u32);
        });
    }

    #[test]
    fn seeing_red_cooldown_alone_does_not_block_debuffs() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            add_skill_cooldown(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                TICKS * 60,
                SK_SEEING_RED as u16,
                b"Cooldown",
            );

            assert!(!has_active_seeing_red(&gs.items, &gs.characters, cn));
        });
    }

    /// Place NPCs exactly 10 tiles from `cn` in each direction, plus two just
    /// outside that radius. Returns `(inside, outside)` character indices.
    fn ring_of_foes(gs: &mut GameState, cn: usize) -> ([usize; 4], [usize; 2]) {
        gs.characters[cn].x = 50;
        gs.characters[cn].y = 50;
        let inside = [3, 4, 5, 6];
        for (co, (dx, dy)) in inside
            .into_iter()
            .zip([(10, 0), (0, 10), (-10, 0), (0, -10)])
        {
            place_attacker(gs, cn, co, dx, dy);
        }
        let outside = [7, 8];
        place_attacker(gs, cn, outside[0], 11, 0);
        place_attacker(gs, cn, outside[1], 0, 11);
        (inside, outside)
    }

    #[test]
    fn skill_warcry_reaches_ten_tiles_in_every_direction() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            let (inside, outside) = ring_of_foes(gs, cn);
            gs.characters[cn].skill[SK_WARCRY][5] = 50;
            gs.characters[cn].a_end = 200_000;

            skill_warcry(gs, cn);

            for co in inside {
                assert!(active_spell_item(gs, co, SK_WARCRY2).is_some(), "foe {co}");
            }
            for co in outside {
                assert!(active_spell_item(gs, co, SK_WARCRY2).is_none(), "foe {co}");
            }
        });
    }

    #[test]
    fn inner_strength_reaches_ten_tiles_in_every_direction() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            let (inside, outside) = ring_of_foes(gs, cn);
            gs.characters[cn].skill[SK_INNER_STRENGTH][5] = 50;
            gs.characters[cn].a_end = 300_000;

            skill_inner_strength(gs, cn);

            for co in inside {
                assert!(active_spell_item(gs, co, SK_WARCRY2).is_some(), "foe {co}");
            }
            for co in outside {
                assert!(active_spell_item(gs, co, SK_WARCRY2).is_none(), "foe {co}");
            }
        });
    }
}
