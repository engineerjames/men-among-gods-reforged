use super::common::{
    add_exhaust, add_skill_cooldown, add_spell, effective_resist, is_exhausted, skill_knee_300,
    skill_on_cooldown, spell_immunity, spell_race_mod, spellcost,
};
use super::curse::cast_curse_effect;
use super::{hostile_cast_preflight, resolve_offensive_target};
use crate::chlog;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::state::combat::{may_aoe_attack, remember_pvp};
use crate::state::logging::{do_area_sound, do_character_log};
use core::constants::{CharacterFlags, ItemFlags, NT_DIDHIT, NT_GOTHIT, TICKS, USE_EMPTY};
use core::skills::{
    SK_BLADE_DANCE, SK_CONTAGION, SK_DELIVER_DEATH, SK_DISARM, SK_GUNPOWDER_FLASH,
    SK_GUNPOWDER_FLASH2, SK_IMMUN, SK_PARASITE, SK_RESIST, SK_WEAPON,
};
use core::types::FontColor;

/// Internal helper: attach a Parasite-family DoT spell-item to `co`.
///
/// Used both for the direct Parasite/Contagion cast and for on-death spread.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `caster` - Caster character index (recorded in `item.data[0]` for lifesteal).
/// * `co` - Target character index.
/// * `power` - Caster skill power; drives damage and resistance roll.
/// * `temp` - Either `SK_PARASITE` or `SK_CONTAGION`.
/// * `duration_ticks` - Total duration in ticks.
/// * `name` - Display name shown to players.
///
/// # Returns
///
/// * `true` if the DoT was successfully attached.
pub(crate) fn apply_parasitic_dot(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    caster: usize,
    co: usize,
    power: i32,
    temp: u16,
    duration_ticks: i32,
    name: &[u8],
) -> bool {
    if (characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        return false;
    }
    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in apply_parasitic_dot");
        return false;
    }
    let in_idx = in_opt.unwrap();

    let mut power = spell_immunity(power, i32::from(characters[co].skill[SK_IMMUN][5]));
    power = spell_race_mod(globals, power, characters[caster].kindred);
    if power < 1 {
        items[in_idx].used = USE_EMPTY;
        return false;
    }

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 89;
    item.duration = duration_ticks as u32;
    item.active = duration_ticks as u32;
    item.temp = temp;
    item.power = power as u32;
    item.data[0] = caster as u32;
    // data[1] is reserved for Contagion to track the last tick at which it
    // spread, preventing repeat spreads within the same combat round.
    item.data[1] = 0;

    add_spell(map, items, characters, co, in_idx) != 0
}

/// Active spell: infest the target with parasites that drain HP over time and
/// heal the caster for a fraction of the damage dealt. The infestation also
/// jumps to enemies standing in the four tiles adjacent to the caster.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_parasite(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );
    if !hostile_cast_preflight(gs, cn, co, "You cannot infect yourself.\n") {
        return;
    }
    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 10) != 0 {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_PARASITE][5]);
    if !apply_parasitic_dot(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        &gs.globals,
        cn,
        co,
        power,
        SK_PARASITE as u16,
        TICKS * 24,
        b"Parasite",
    ) {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your parasite.\n",
        );
        return;
    }

    let name = gs.characters[co].get_name().to_owned();
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("{} was infested with parasites.\n", name),
    );
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        co,
        FontColor::Green,
        "Parasites burrow into your flesh!\n",
    );
    gs.do_notify_character(co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
    gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), co as i32, 0, 0, 0);
    chlog!(cn, "Cast Parasite on {}", name);
    EffectManager::fx_add_effect(
        &mut gs.effects,
        5,
        0,
        i32::from(gs.characters[co].x),
        i32::from(gs.characters[co].y),
        0,
    );

    // Secondary targets: the four tiles adjacent to the caster only. Parasite
    // never grows past the legacy cross, so the AoE base is pinned to zero.
    let caster_x = i32::from(gs.characters[cn].x);
    let caster_y = i32::from(gs.characters[cn].y);
    for maybe_co in helpers::skill_aoe_targets(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        Some(cn),
        caster_x,
        caster_y,
        0,
    ) {
        if maybe_co == cn || maybe_co == co {
            continue;
        }
        if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, maybe_co) {
            continue;
        }
        if !apply_parasitic_dot(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &gs.globals,
            cn,
            maybe_co,
            power,
            SK_PARASITE as u16,
            TICKS * 24,
            b"Parasite",
        ) {
            continue;
        }

        remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, maybe_co);
        let other_name = gs.characters[maybe_co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!("{} was infested with parasites.\n", other_name),
        );
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            maybe_co,
            FontColor::Green,
            "Parasites burrow into your flesh!\n",
        );
        gs.do_notify_character(maybe_co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
        gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), maybe_co as i32, 0, 0, 0);
        EffectManager::fx_add_effect(
            &mut gs.effects,
            5,
            0,
            i32::from(gs.characters[maybe_co].x),
            i32::from(gs.characters[maybe_co].y),
            0,
        );
    }
}

/// Action-speed points a Gunpowder Flash victim loses at the given spell power.
///
/// The slow is the low-level half of the spell: a flat 6 points from the
/// start, growing only to 8 at modified skill 300 and half slope beyond.
///
/// # Arguments
///
/// * `power` - The debuff item's `power`.
///
/// # Returns
///
/// * Points subtracted from the victim's action-speed calc, between 6 and 20.
pub(crate) fn gunpowder_flash_slow_points(power: u32) -> i32 {
    skill_knee_300(power.min(i32::MAX as u32) as i32, 6, 8).clamp(6, 20)
}

/// Speed points the Gunpowder Flash caster buff grants at the given power.
///
/// The haste is the high-level half of the spell: +3 action / +1 movement at
/// the start, +6 / +3 at modified skill 300, half slope beyond. +6 is what a
/// base-14 (normal mode, low AGI+STR) caster needs to reach `SPEEDTAB` row 0;
/// casters with a higher base speed waste the excess.
///
/// # Arguments
///
/// * `power` - The buff item's `power` (caster's raw skill).
///
/// # Returns
///
/// * `(action, movement)` points added to the caster's speed calcs.
pub(crate) fn gunpowder_flash_haste_points(power: u32) -> (i32, i32) {
    let power = power.min(i32::MAX as u32) as i32;
    (skill_knee_300(power, 3, 6), skill_knee_300(power, 1, 3))
}

/// Attribute points a Gunpowder Flash victim loses at the given spell power.
///
/// A mild curse: one third of a regular Curse's `power / 3` penalty.
///
/// # Arguments
///
/// * `power` - The debuff's power after immunity and race modifiers.
///
/// # Returns
///
/// * Points subtracted from each of the victim's five attributes (`>= 0`).
pub(crate) fn gunpowder_flash_curse_points(power: i32) -> i16 {
    (power.max(0) / 9).min(i32::from(i16::MAX)) as i16
}

/// Minimum learned Gunpowder Flash base for the splash to cover a 3x3 square.
const GUNPOWDER_FLASH_3X3_MIN_BASE: i32 = 35;
/// Minimum learned Gunpowder Flash base for the splash to cover a 5x5 square.
const GUNPOWDER_FLASH_5X5_MIN_BASE: i32 = 70;

/// Maps a caster's learned Gunpowder Flash base to the AoE base passed to
/// [`helpers::skill_aoe_targets`].
///
/// The splash starts as the legacy four-tile cross (attackers only), widens
/// to a 3x3 square at base [`GUNPOWDER_FLASH_3X3_MIN_BASE`] and a 5x5 square
/// at base [`GUNPOWDER_FLASH_5X5_MIN_BASE`].
///
/// # Arguments
///
/// * `base` - Caster's learned (unmodified) Gunpowder Flash base value.
///
/// # Returns
///
/// * `0` (cross), `4` (3x3) or `7` (5x5) in [`helpers::skill_aoe_radius`] terms.
pub(crate) fn gunpowder_flash_aoe_base(base: i32) -> i32 {
    if base >= GUNPOWDER_FLASH_5X5_MIN_BASE {
        7
    } else if base >= GUNPOWDER_FLASH_3X3_MIN_BASE {
        4
    } else {
        0
    }
}

/// Attaches the Gunpowder Flash slow and mild curse to a single target.
///
/// Applies immunity and race modifiers to `power` before creating the spell
/// item, so callers can pass the caster's raw skill value.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Caster's raw Gunpowder Flash skill value.
///
/// # Returns
///
/// * `true` if the target is now slowed.
fn apply_gunpowder_flash(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
    power: i32,
) -> bool {
    let power = spell_immunity(power, i32::from(characters[co].skill[SK_IMMUN][5]));
    let power = spell_race_mod(globals, power, characters[cn].kindred);
    if power < 1 {
        return false;
    }
    if (characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        return false;
    }

    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_gunpowder_flash");
        return false;
    }
    let in_idx = in_opt.unwrap();

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Gunpowder Flash";
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 89;
    item.duration = (TICKS * 30) as u32;
    item.active = (TICKS * 30) as u32;
    item.temp = SK_GUNPOWDER_FLASH as u16;
    item.power = power as u32;
    let curse = gunpowder_flash_curse_points(power);
    for attrib in item.attrib.iter_mut() {
        attrib[1] = -curse;
    }

    add_spell(map, items, characters, co, in_idx) != 0
}

/// Attaches the Gunpowder Flash speed buff to the caster.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `cn` - Caster character index.
/// * `power` - Caster's raw Gunpowder Flash skill value.
fn apply_gunpowder_flash_haste(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    power: i32,
) {
    let Some(in_idx) = God::create_item(items, item_templates, characters, 1) else {
        log::error!("god_create_item failed in apply_gunpowder_flash_haste");
        return;
    };

    let item = &mut items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Gunpowder Flash";
    name_bytes[..name.len()].copy_from_slice(name);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 88;
    item.duration = (TICKS * 30) as u32;
    item.active = (TICKS * 30) as u32;
    item.temp = SK_GUNPOWDER_FLASH2 as u16;
    item.power = power.max(1) as u32;

    add_spell(map, items, characters, cn, in_idx);
}

/// Active spell: slow and mildly curse the target and quicken the caster.
/// Nearby enemies are hit as well: at low skill only those in the four tiles
/// adjacent to the caster that are attacking the caster, widening to every
/// hostile in a 3x3 and then 5x5 square as the skill is raised (see
/// [`gunpowder_flash_aoe_base`]).
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_gunpowder_flash(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );
    if !hostile_cast_preflight(gs, cn, co, "You cannot flash yourself.\n") {
        return;
    }
    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 7) != 0 {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_GUNPOWDER_FLASH][5]);
    if (gs.characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You lost your focus.\n",
        );
        return;
    }
    if !apply_gunpowder_flash(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        &gs.globals,
        cn,
        co,
        power,
    ) {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your flash.\n",
        );
        return;
    }
    apply_gunpowder_flash_haste(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        power,
    );

    let name = gs.characters[co].get_name().to_owned();
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("{} is blinded by the flash.\n", name),
    );
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        co,
        FontColor::Green,
        "A flash of powder blinds you!\n",
    );
    gs.do_notify_character(co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
    gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), co as i32, 0, 0, 0);
    chlog!(cn, "Cast Gunpowder Flash on {}", name);
    EffectManager::fx_add_effect(
        &mut gs.effects,
        5,
        0,
        i32::from(gs.characters[co].x),
        i32::from(gs.characters[co].y),
        0,
    );

    // Secondary targets: the legacy cross only catches enemies attacking the
    // caster (like Stun); the wider squares catch every hostile in range.
    let aoe_base = if (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0 {
        gunpowder_flash_aoe_base(i32::from(gs.characters[cn].skill[SK_GUNPOWDER_FLASH][0]))
    } else {
        0
    };
    let use_legacy_cross = helpers::skill_aoe_uses_legacy_cross(aoe_base);
    let caster_x = i32::from(gs.characters[cn].x);
    let caster_y = i32::from(gs.characters[cn].y);
    for maybe_co in helpers::skill_aoe_targets(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        Some(cn),
        caster_x,
        caster_y,
        aoe_base,
    ) {
        if maybe_co == cn || maybe_co == co {
            continue;
        }
        if use_legacy_cross && gs.characters[maybe_co].attack_cn != cn as u16 {
            continue;
        }
        if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, maybe_co) {
            continue;
        }
        if !apply_gunpowder_flash(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &gs.globals,
            cn,
            maybe_co,
            power,
        ) {
            continue;
        }

        remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, maybe_co);
        let other_name = gs.characters[maybe_co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!("{} is blinded by the flash.\n", other_name),
        );
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            maybe_co,
            FontColor::Green,
            "A flash of powder blinds you!\n",
        );
        gs.do_notify_character(maybe_co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
        gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), maybe_co as i32, 0, 0, 0);
        EffectManager::fx_add_effect(
            &mut gs.effects,
            5,
            0,
            i32::from(gs.characters[maybe_co].x),
            i32::from(gs.characters[maybe_co].y),
            0,
        );
    }
}

/// Percent multiplier applied to weapon-based Mercenary/Seyan'Du strikes so
/// they scale with the skill used: 50% at skill 0, 100% at modified skill
/// 150 and 150% at modified skill 300, then half slope beyond (see
/// [`skill_knee_300`]).
///
/// # Arguments
///
/// * `power` - Modified skill value of the ability being used.
///
/// # Returns
///
/// * Damage multiplier in percent.
fn weapon_skill_scale_pct(power: i32) -> i32 {
    skill_knee_300(power, 50, 150)
}

/// Active melee finisher: a devastating blow against a low-health adjacent
/// enemy. Deals massively amplified weapon damage when the target is below
/// 25% HP, otherwise deals modestly increased damage, scaled by the Deliver
/// Death skill (see [`weapon_skill_scale_pct`]). Long cooldown.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_deliver_death(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );
    if !hostile_cast_preflight(gs, cn, co, "You cannot strike yourself down.\n") {
        return;
    }
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_DELIVER_DEATH as u16,
    ) {
        return;
    }
    // Adjacency check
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
    if gs.characters[cn].a_end < 75 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    gs.characters[cn].a_end -= 75 * 1000;

    let weapon = i32::from(gs.characters[cn].weapon).max(1);
    let max_hp = i32::from(gs.characters[co].hp[5]).max(1);
    let cur_hp_pct = gs.characters[co].a_hp / max_hp; // 0..1000
    let base_dam = if cur_hp_pct < 250 {
        weapon * 15 + helpers::random_mod_i32(weapon * 6)
    } else {
        weapon * 6 + helpers::random_mod_i32(weapon * 3)
    };
    let power = i32::from(gs.characters[cn].skill[SK_DELIVER_DEATH][5]);
    let dam = base_dam * weapon_skill_scale_pct(power) / 100;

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
            &format!("You deliver death to {} for {} HP.\n", name, applied),
        );
        chlog!(cn, "Cast Deliver Death on {} for {} HP", name, applied);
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
        TICKS * 45,
        SK_DELIVER_DEATH as u16,
        b"Deliver Death Cooldown",
    );
}

/// Percent chance per landed melee hit that Disarm triggers.
const DISARM_PROC_PERCENT: i32 = 10;

/// Modified Disarm skill at which procs also spread to adjacent attackers.
const DISARM_AOE_MIN_POWER: i32 = 100;

/// Attaches the Disarm weapon-skill penalty to one target and reports it.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Attacker character index.
/// * `co` - Target character index.
/// * `power` - Attacker's raw Disarm skill value.
///
/// # Returns
///
/// * `true` if the target is now disarmed.
fn apply_disarm(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let power = spell_immunity(power, i32::from(gs.characters[co].skill[SK_IMMUN][5]));
    let power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);
    if power < 1 || (gs.characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        return false;
    }

    let Some(in_idx) = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1)
    else {
        log::error!("god_create_item failed in apply_disarm");
        return false;
    };
    // 150 at modified skill 300, half slope beyond; Weapon Skill floors at 1.
    let weapon_penalty = -(skill_knee_300(power, 0, 150).max(3)) as i16;

    let item = &mut gs.items[in_idx];
    let mut name_bytes = [0u8; 40];
    let name = b"Disarm";
    name_bytes[..name.len()].copy_from_slice(name);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 89;
    item.duration = (TICKS * 45) as u32;
    item.active = (TICKS * 45) as u32;
    item.temp = SK_DISARM as u16;
    item.power = power as u32;
    item.skill[SK_WEAPON][1] = weapon_penalty;

    if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_idx) == 0 {
        return false;
    }

    let name = gs.characters[co].get_name().to_owned();
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("{} was disarmed.\n", name),
    );
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        co,
        FontColor::Green,
        "Your weapon feels heavy and unfamiliar!\n",
    );
    gs.do_notify_character(co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
    gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), co as i32, 0, 0, 0);
    chlog!(cn, "Disarmed {}", name);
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

/// Passive Disarm: on a landed melee hit, may weaken the defender's weapon
/// skill. At [`DISARM_AOE_MIN_POWER`] and above, adjacent enemies attacking
/// the attacker are affected too.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Attacker character index.
/// * `co` - Defender hit by the primary strike.
pub fn disarm_on_hit(gs: &mut GameState, cn: usize, co: usize) {
    if gs.characters[cn].skill[SK_DISARM][0] == 0 {
        return;
    }
    if helpers::random_mod_i32(100) >= DISARM_PROC_PERCENT {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_DISARM][5]);
    apply_disarm(gs, cn, co, power);
    if power < DISARM_AOE_MIN_POWER {
        return;
    }

    // Secondary targets mirror Stun: adjacent attackers, each with a resist roll.
    let caster_x = i32::from(gs.characters[cn].x);
    let caster_y = i32::from(gs.characters[cn].y);
    for maybe_co in helpers::skill_aoe_targets(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        Some(cn),
        caster_x,
        caster_y,
        0,
    ) {
        if maybe_co == cn || maybe_co == co || gs.characters[maybe_co].attack_cn != cn as u16 {
            continue;
        }
        if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, maybe_co) {
            continue;
        }
        let resist = effective_resist(
            &gs.talent_runtime,
            cn,
            i32::from(gs.characters[maybe_co].skill[SK_RESIST][5]),
        );
        if power + helpers::random_mod_i32(20) > resist + helpers::random_mod_i32(20) {
            apply_disarm(gs, cn, maybe_co, power);
        }
    }
}

/// Active spell: a virulent parasitic infection that lasts much longer than
/// Parasite and spreads to adjacent enemies when the host dies.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_contagion(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );
    if !hostile_cast_preflight(gs, cn, co, "You cannot infect yourself.\n") {
        return;
    }
    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }
    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 20) != 0 {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_CONTAGION][5]);
    if !apply_parasitic_dot(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        &gs.globals,
        cn,
        co,
        power,
        SK_CONTAGION as u16,
        TICKS * 60,
        b"Contagion",
    ) {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Magical interference neutralised your contagion.\n",
        );
        return;
    }

    cast_curse_effect(gs, cn, co, SK_CONTAGION, true);

    let name = gs.characters[co].get_name().to_owned();
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("{} was struck by a virulent contagion.\n", name),
    );
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        co,
        FontColor::Green,
        "A virulent contagion takes hold!\n",
    );
    gs.do_notify_character(co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
    gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), co as i32, 0, 0, 0);
    chlog!(cn, "Cast Contagion on {}", name);
    EffectManager::fx_add_effect(
        &mut gs.effects,
        5,
        0,
        i32::from(gs.characters[co].x),
        i32::from(gs.characters[co].y),
        0,
    );
    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 4,
    );
}

/// Active melee skill: a sweeping flurry of strikes that hits every adjacent
/// hostile target for 4.5x the standard Surround Hit damage, scaled by the
/// Blade Dance skill (see [`weapon_skill_scale_pct`]). Costs endurance and
/// goes on a short cooldown afterwards.
///
/// # Arguments
///
/// * `gs` - Game state.
/// * `cn` - Caster character index.
pub fn skill_blade_dance(gs: &mut GameState, cn: usize) {
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_BLADE_DANCE as u16,
    ) {
        return;
    }
    if gs.characters[cn].a_end < 50 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    gs.characters[cn].a_end -= 50 * 1000;

    let weapon = i32::from(gs.characters[cn].weapon).max(1);
    let caster_x = i32::from(gs.characters[cn].x);
    let caster_y = i32::from(gs.characters[cn].y);
    let attacker_is_player = (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0;
    let aoe_base = if attacker_is_player { 4 } else { 1 };
    let scale_pct = weapon_skill_scale_pct(i32::from(gs.characters[cn].skill[SK_BLADE_DANCE][5]));

    let mut hits = 0;
    for co in helpers::skill_aoe_targets(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        Some(cn),
        caster_x,
        caster_y,
        aoe_base,
    ) {
        if co == cn {
            continue;
        }
        if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, co) {
            continue;
        }
        let base_dam = weapon + helpers::random_mod_i32(weapon.max(1));
        // Apply the 4.5x multiplier before rounding to whole damage points.
        let sdam = (i64::from(base_dam - base_dam / 4) * 9 * i64::from(scale_pct) / 200) as i32;
        remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, co);
        let applied = gs.do_hurt(cn, co, sdam, 0);
        if applied > 0 {
            hits += 1;
            let name = gs.characters[co].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                &format!("Your blade strikes {} for {} HP.\n", name, applied),
            );
        }
        let tx = i32::from(gs.characters[co].x);
        let ty = i32::from(gs.characters[co].y);
        EffectManager::fx_add_effect(&mut gs.effects, 5, 0, tx, ty, 0);
    }

    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("Your blade dance lands {} strike(s).\n", hits),
    );
    chlog!(cn, "Performed Blade Dance ({} hits)", hits);

    add_skill_cooldown(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 30,
        SK_BLADE_DANCE as u16,
        b"Blade Dance Cooldown",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::skill::curse::apply_curse_effect_after_focus;
    use crate::driver::skill::tests::{active_spell_item, caster_and_target, place_attacker};
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::USE_ACTIVE;
    use core::constants::{DX_RIGHT, SERVER_MAPX};
    use core::skills::SK_CURSE;
    use core::types::Character;

    fn place_hostile_target(gs: &mut GameState, cn: usize, co: usize, x: i16, y: i16) {
        gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
        gs.characters[co] = Character::default();
        gs.characters[co].used = USE_ACTIVE;
        gs.characters[co].x = x;
        gs.characters[co].y = y;
        gs.characters[co].attack_cn = cn as u16;
        gs.map[x as usize + y as usize * SERVER_MAPX as usize].ch = co as u32;
    }

    #[test]
    fn contagion_and_curse_can_coexist_using_contagion_power() {
        with_test_gs(|gs| {
            gs.item_templates[1].used = USE_ACTIVE;
            let (cn, _nr) = add_test_player(gs);
            let co = 2;
            place_hostile_target(gs, cn, co, 10, 11);
            gs.characters[cn].skill[SK_CURSE][0] = 0;
            gs.characters[cn].skill[SK_CURSE][5] = 0;
            gs.characters[cn].skill[SK_CONTAGION][0] = 4;
            gs.characters[cn].skill[SK_CONTAGION][5] = 60;

            assert!(apply_parasitic_dot(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.globals,
                cn,
                co,
                60,
                SK_CONTAGION as u16,
                TICKS * 60,
                b"Contagion"
            ));
            apply_curse_effect_after_focus(gs, cn, co, SK_CONTAGION);

            let contagion =
                active_spell_item(gs, co, SK_CONTAGION).expect("Contagion should remain attached");
            let curse = active_spell_item(gs, co, SK_CURSE).expect("Curse should also be attached");
            assert_eq!(gs.items[contagion].data[0] as usize, cn);
            assert!(gs.items[curse].power > 0);
            assert!(gs.items[curse].attrib.iter().all(|attrib| attrib[1] < 0));
        });
    }

    #[test]
    fn failed_bundled_curse_roll_leaves_contagion_attached() {
        with_test_gs(|gs| {
            gs.item_templates[1].used = USE_ACTIVE;
            let (cn, _nr) = add_test_player(gs);
            let co = 2;
            place_hostile_target(gs, cn, co, 10, 11);
            gs.characters[cn].skill[SK_CONTAGION][0] = 1;
            gs.characters[cn].skill[SK_CONTAGION][5] = 1;
            gs.characters[co].skill[SK_RESIST][5] = 100;

            assert!(apply_parasitic_dot(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.globals,
                cn,
                co,
                1,
                SK_CONTAGION as u16,
                TICKS * 60,
                b"Contagion"
            ));
            cast_curse_effect(gs, cn, co, SK_CONTAGION, true);

            assert!(active_spell_item(gs, co, SK_CONTAGION).is_some());
            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
        });
    }

    #[test]
    fn bundled_curse_uses_contagion_base_for_area_targets() {
        with_test_gs(|gs| {
            gs.item_templates[1].used = USE_ACTIVE;
            let (cn, _nr) = add_test_player(gs);
            let primary = 2;
            let splash = 3;
            place_hostile_target(gs, cn, primary, 10, 11);
            place_hostile_target(gs, cn, splash, 11, 10);
            gs.characters[cn].skill[SK_CURSE][0] = 0;
            gs.characters[cn].skill[SK_CURSE][5] = 0;
            gs.characters[cn].skill[SK_CONTAGION][0] = 4;
            gs.characters[cn].skill[SK_CONTAGION][5] = 60;

            assert!(apply_parasitic_dot(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.globals,
                cn,
                primary,
                60,
                SK_CONTAGION as u16,
                TICKS * 60,
                b"Contagion"
            ));
            apply_curse_effect_after_focus(gs, cn, primary, SK_CONTAGION);

            assert!(active_spell_item(gs, primary, SK_CURSE).is_some());
            assert!(active_spell_item(gs, splash, SK_CURSE).is_some());
            assert!(active_spell_item(gs, splash, SK_CONTAGION).is_none());
        });
    }

    fn has_spell_temp(gs: &GameState, cn: usize, temp: usize) -> bool {
        gs.characters[cn]
            .spell
            .iter()
            .any(|&i| i != 0 && gs.items[i as usize].temp == temp as u16)
    }

    #[test]
    fn gunpowder_flash_slows_attackers_only_and_hastes_caster() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            gs.characters[cn].skill[SK_GUNPOWDER_FLASH][5] = 60;
            gs.characters[cn].a_mana = 100_000;
            gs.characters[cn].skill_target1 = 0;
            gs.characters[cn].attack_cn = 0;
            gs.characters[cn].dir = DX_RIGHT;

            let (front, side, bystander) = (2, 3, 4);
            place_attacker(gs, cn, front, 1, 0);
            place_attacker(gs, cn, side, 0, 1);
            place_attacker(gs, cn, bystander, -1, 0);
            gs.characters[bystander].attack_cn = 0;

            skill_gunpowder_flash(gs, cn);

            assert!(has_spell_temp(gs, front, SK_GUNPOWDER_FLASH));
            assert!(has_spell_temp(gs, side, SK_GUNPOWDER_FLASH));
            assert!(!has_spell_temp(gs, bystander, SK_GUNPOWDER_FLASH));
            assert!(has_spell_temp(gs, cn, SK_GUNPOWDER_FLASH2));

            let flash = active_spell_item(gs, front, SK_GUNPOWDER_FLASH).expect("flash");
            assert!(gs.items[flash].attrib.iter().all(|a| a[1] == -6));
        });
    }

    #[test]
    fn gunpowder_flash_splash_widens_with_learned_base() {
        for (base, near_idle_hit, far_hit) in
            [(34, false, false), (35, true, false), (70, true, true)]
        {
            with_test_gs(move |gs| {
                let (cn, _nr) = add_test_player(gs);
                gs.item_templates[1].used = USE_ACTIVE;
                gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
                gs.characters[cn].skill[SK_GUNPOWDER_FLASH][0] = base;
                gs.characters[cn].skill[SK_GUNPOWDER_FLASH][5] = 60;
                gs.characters[cn].a_mana = 100_000;
                gs.characters[cn].skill_target1 = 0;
                gs.characters[cn].attack_cn = 0;
                gs.characters[cn].dir = DX_RIGHT;

                let (front, diagonal_idle, far_idle) = (2, 3, 4);
                place_attacker(gs, cn, front, 1, 0);
                place_attacker(gs, cn, diagonal_idle, -1, -1);
                place_attacker(gs, cn, far_idle, -2, 0);
                gs.characters[diagonal_idle].attack_cn = 0;
                gs.characters[far_idle].attack_cn = 0;

                skill_gunpowder_flash(gs, cn);

                assert!(has_spell_temp(gs, front, SK_GUNPOWDER_FLASH));
                assert_eq!(
                    has_spell_temp(gs, diagonal_idle, SK_GUNPOWDER_FLASH),
                    near_idle_hit,
                    "base {base}: diagonal idle enemy"
                );
                assert_eq!(
                    has_spell_temp(gs, far_idle, SK_GUNPOWDER_FLASH),
                    far_hit,
                    "base {base}: enemy two tiles away"
                );
            });
        }
    }

    #[test]
    fn gunpowder_flash_curse_is_a_third_of_curse() {
        assert_eq!(gunpowder_flash_curse_points(0), 0);
        assert_eq!(gunpowder_flash_curse_points(-5), 0);
        assert_eq!(gunpowder_flash_curse_points(90), 10);
        assert_eq!(gunpowder_flash_curse_points(i32::MAX), i16::MAX);
    }

    #[test]
    fn disarm_proc_hits_defender_and_adjacent_attackers_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            gs.characters[cn].skill[SK_DISARM][0] = 1;
            gs.characters[cn].skill[SK_DISARM][5] = 100;

            let (defender, side, bystander) = (2, 3, 4);
            place_attacker(gs, cn, defender, 1, 0);
            place_attacker(gs, cn, side, 0, 1);
            place_attacker(gs, cn, bystander, -1, 0);
            gs.characters[bystander].attack_cn = 0;

            // 10% proc and a resist roll on secondaries: retry until both land.
            for _ in 0..500 {
                disarm_on_hit(gs, cn, defender);
            }

            assert!(has_spell_temp(gs, defender, SK_DISARM));
            assert!(has_spell_temp(gs, side, SK_DISARM));
            assert!(!has_spell_temp(gs, bystander, SK_DISARM));
        });
    }

    #[test]
    fn disarm_below_aoe_threshold_hits_defender_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            gs.characters[cn].skill[SK_DISARM][0] = 1;
            gs.characters[cn].skill[SK_DISARM][5] = (DISARM_AOE_MIN_POWER - 1) as u16;

            let (defender, side) = (2, 3);
            place_attacker(gs, cn, defender, 1, 0);
            place_attacker(gs, cn, side, 0, 1);

            for _ in 0..500 {
                disarm_on_hit(gs, cn, defender);
            }

            assert!(has_spell_temp(gs, defender, SK_DISARM));
            assert!(!has_spell_temp(gs, side, SK_DISARM));
        });
    }

    #[test]
    fn disarm_never_procs_without_the_skill() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            place_attacker(gs, cn, 2, 1, 0);

            for _ in 0..200 {
                disarm_on_hit(gs, cn, 2);
            }

            assert!(!has_spell_temp(gs, 2, SK_DISARM));
        });
    }

    #[test]
    fn gunpowder_flash_slow_points_are_clamped() {
        assert_eq!(gunpowder_flash_slow_points(0), 6);
        assert_eq!(gunpowder_flash_slow_points(149), 6);
        assert_eq!(gunpowder_flash_slow_points(150), 7);
        assert_eq!(gunpowder_flash_slow_points(300), 8);
        assert_eq!(gunpowder_flash_slow_points(600), 9);
        assert_eq!(gunpowder_flash_slow_points(100_000), 20);
        assert_eq!(gunpowder_flash_slow_points(u32::MAX), 20);
    }

    #[test]
    fn gunpowder_flash_haste_points_scale_past_the_slow() {
        assert_eq!(gunpowder_flash_haste_points(0), (3, 1));
        assert_eq!(gunpowder_flash_haste_points(1), (3, 1));
        assert_eq!(gunpowder_flash_haste_points(150), (4, 2));
        assert_eq!(gunpowder_flash_haste_points(300), (6, 3));
        assert_eq!(gunpowder_flash_haste_points(500), (7, 3));
    }

    #[test]
    fn parasitic_dot_records_caster_power_and_duration() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[co].skill[SK_IMMUN][5] = 20;

            assert!(apply_parasitic_dot(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.globals,
                cn,
                co,
                50,
                SK_PARASITE as u16,
                TICKS * 24,
                b"Parasite"
            ));

            let item = active_spell_item(gs, co, SK_PARASITE).expect("parasite attached");
            assert_eq!(gs.items[item].data[0] as usize, cn);
            assert_eq!(gs.items[item].data[1], 0);
            assert_eq!(gs.items[item].power, 40);
            assert_eq!(gs.items[item].active, (TICKS * 24) as u32);
        });
    }

    #[test]
    fn parasitic_dot_spares_immortal_targets() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[co].flags |= CharacterFlags::Immortal.bits();

            assert!(!apply_parasitic_dot(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.globals,
                cn,
                co,
                50,
                SK_PARASITE as u16,
                TICKS * 24,
                b"Parasite"
            ));
            assert!(active_spell_item(gs, co, SK_PARASITE).is_none());
        });
    }

    #[test]
    fn parasite_costs_mana_and_infects_target_and_cross_neighbours() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_PARASITE][5] = 50;
            gs.characters[cn].a_mana = 20_000;
            let (side, diagonal) = (3, 4);
            place_attacker(gs, cn, side, 0, 1);
            place_attacker(gs, cn, diagonal, 1, 1);

            skill_parasite(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 10_000);
            assert!(active_spell_item(gs, co, SK_PARASITE).is_some());
            assert!(active_spell_item(gs, side, SK_PARASITE).is_some());
            assert!(active_spell_item(gs, diagonal, SK_PARASITE).is_none());
        });
    }

    #[test]
    fn parasite_without_mana_does_nothing() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_PARASITE][5] = 50;
            gs.characters[cn].a_mana = 9_000;

            skill_parasite(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 9_000);
            assert!(active_spell_item(gs, co, SK_PARASITE).is_none());
        });
    }

    #[test]
    fn contagion_costs_mana_and_attaches_long_dot() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CONTAGION][5] = 60;
            gs.characters[cn].a_mana = 50_000;

            skill_contagion(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 30_000);
            let item = active_spell_item(gs, co, SK_CONTAGION).expect("contagion attached");
            assert_eq!(gs.items[item].active, (TICKS * 60) as u32);
            assert!(is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));

            // While exhausted, a recast is refused without spending mana.
            skill_contagion(gs, cn);
            assert_eq!(gs.characters[cn].a_mana, 30_000);
        });
    }

    #[test]
    fn disarm_penalises_weapon_skill_for_45_seconds() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);

            assert!(apply_disarm(gs, cn, co, 40));
            let item = active_spell_item(gs, co, SK_DISARM).expect("disarm attached");
            assert_eq!(gs.items[item].skill[SK_WEAPON][1], -20);
            assert_eq!(gs.items[item].active, (TICKS * 45) as u32);

            // Floor of 3, 150 at skill 300, half slope beyond.
            for (power, expected) in [(1, -3), (300, -150), (500, -200)] {
                assert!(apply_disarm(gs, cn, co, power));
                let item = active_spell_item(gs, co, SK_DISARM).unwrap();
                assert_eq!(
                    gs.items[item].skill[SK_WEAPON][1], expected,
                    "power {power}"
                );
            }
        });
    }

    #[test]
    fn disarm_spares_immortal_targets() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[co].flags |= CharacterFlags::Immortal.bits();

            assert!(!apply_disarm(gs, cn, co, 40));
            assert!(active_spell_item(gs, co, SK_DISARM).is_none());
        });
    }

    #[test]
    fn deliver_death_requires_an_adjacent_target() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.map[11 + 10 * SERVER_MAPX as usize].ch = 0;
            place_attacker(gs, cn, co, 2, 0);
            gs.characters[cn].a_end = 100_000;

            skill_deliver_death(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 100_000);
            assert!(active_spell_item(gs, cn, SK_DELIVER_DEATH).is_none());
        });
    }

    #[test]
    fn deliver_death_requires_endurance() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].a_end = 74_999;

            skill_deliver_death(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 74_999);
            assert!(active_spell_item(gs, cn, SK_DELIVER_DEATH).is_none());
        });
    }

    #[test]
    fn deliver_death_is_blocked_while_recharging() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].a_end = 100_000;
            add_skill_cooldown(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                TICKS,
                SK_DELIVER_DEATH as u16,
                b"Cooldown",
            );

            skill_deliver_death(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 100_000);
        });
    }

    #[test]
    fn weapon_skill_scale_reaches_one_and_a_half_at_skill_300() {
        assert_eq!(weapon_skill_scale_pct(0), 50);
        assert_eq!(weapon_skill_scale_pct(150), 100);
        assert_eq!(weapon_skill_scale_pct(300), 150);
        assert_eq!(weapon_skill_scale_pct(450), 175);
    }

    #[test]
    fn blade_dance_requires_endurance() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].a_end = 49_999;

            skill_blade_dance(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 49_999);
            assert!(active_spell_item(gs, cn, SK_BLADE_DANCE).is_none());
        });
    }

    #[test]
    fn blade_dance_spends_endurance_and_starts_cooldown() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].a_end = 50_000;

            skill_blade_dance(gs, cn);
            assert_eq!(gs.characters[cn].a_end, 0);
            let cooldown = active_spell_item(gs, cn, SK_BLADE_DANCE).expect("cooldown added");
            assert_eq!(gs.items[cooldown].active, (TICKS * 30) as u32);

            gs.characters[cn].a_end = 50_000;
            skill_blade_dance(gs, cn);
            assert_eq!(gs.characters[cn].a_end, 50_000);
        });
    }

    #[test]
    fn blade_dance_active_damage_uses_reduced_multiplier() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].a_end = 50_000;
            gs.characters[cn].weapon = 1;
            gs.characters[cn].skill[SK_BLADE_DANCE][5] = 300;
            gs.characters[co].a_hp = 100_000;

            skill_blade_dance(gs, cn);

            // Base damage is 1, skill scaling is 150%, and melee mitigation is 1/4.
            assert_eq!(gs.characters[co].a_hp, 100_000 - 6 * 250);
        });
    }
}
