use super::templar::{has_active_seeing_red, is_seeing_red_blocked_temp};
use crate::game_state::GameState;
use crate::god::God;
use crate::player_logging;
use crate::state::logging::{char_play_sound, do_character_log};
use crate::state::stats::do_update_char;
use core::constants::{CharacterFlags, DX_DOWN, DX_LEFT, DX_RIGHT, DX_UP, ItemFlags};
use core::skills::{SK_BLAST, SK_CONCEN};
use core::traits::{
    KIN_ARCHHARAKIM, KIN_ARCHTEMPLAR, KIN_HARAKIM, KIN_MERCENARY, KIN_SEYAN_DU, KIN_SORCERER,
    KIN_TEMPLAR, KIN_WARRIOR,
};
use core::types::{Character, FontColor};

/// Returns whether `co` is a player or the ghost companion owned by `cn`.
///
/// # Arguments
///
/// * `cn` - Candidate owner character.
/// * `cn_idx` - Character index for `cn`.
/// * `co` - Candidate target character.
///
/// # Returns
///
/// * `true` when `cn` is a player and `co` is either a player or `cn`'s ghost companion.
pub fn player_or_ghost(cn: &Character, cn_idx: usize, co: &Character) -> bool {
    if (cn.flags & CharacterFlags::Player.bits()) == 0 {
        return false;
    }
    if (co.flags & CharacterFlags::Player.bits()) != 0 {
        return true;
    }
    if co.data[63] as usize == cn_idx {
        return true;
    }
    false
}

/// Consumes mana for a spell after applying Concentration cost reduction.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
/// * `cost` - Base spell cost in whole mana units.
///
/// # Returns
///
/// * `0` when mana was consumed successfully, or `-1` when the caster lacks mana.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn spellcost(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    cost: i32,
) -> i32 {
    // Ported from C++ spellcost(int cn, int cost)
    // concentrate:
    let mut cost = cost;
    let concen_skill = characters[cn].skill[SK_CONCEN][0];
    if concen_skill != 0 {
        let concen_val = characters[cn].skill[SK_CONCEN][5];
        let t = cost * i32::from(concen_val) / 300;
        if t > cost {
            cost = 1;
        } else {
            cost -= t;
        }
    }
    let a_mana = characters[cn].a_mana;
    if cost * 1000 > a_mana {
        player_logging::log_event(
            cn,
            player_logging::PlayerLogCategory::Spell,
            player_logging::PlayerLogOutcome::Rejected,
            "insufficient_mana",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "You don't have enough mana.\n",
        );
        return -1;
    }
    characters[cn].a_mana = a_mana - cost * 1000;
    0
}

/// Consumes endurance for a spell-like action.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
/// * `cost` - Base endurance cost in whole endurance units.
///
/// # Returns
///
/// * `0` when endurance was consumed successfully, or `-1` when the caster lacks endurance.
pub fn spellcost_endurance(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    cost: i32,
) -> i32 {
    let a_end = characters[cn].a_end;
    if cost * 1000 > a_end {
        player_logging::log_event(
            cn,
            player_logging::PlayerLogCategory::Spell,
            player_logging::PlayerLogOutcome::Rejected,
            "insufficient_endurance",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return -1;
    }
    characters[cn].a_end = a_end - cost * 1000;
    0
}

/// Performs a focus check against an opposing skill or resistance power.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
/// * `skill` - Caster skill value used for the check.
/// * `d20` - Base d20 threshold before luck adjustment.
/// * `power` - Opposing power or resistance value.
///
/// # Returns
///
/// * `0` when focus succeeds, or `-1` when focus is lost.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn chance_base(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    skill: i32,
    d20: i32,
    power: i32,
) -> i32 {
    if !focus_roll_passes(characters, cn, skill, d20, power) {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "You lost your focus!\n",
        );
        return -1;
    }
    0
}

/// Rolls the [`chance_base`] focus check without any caster feedback.
///
/// Used by passive procs, where the player did not attempt a cast and must not
/// see "You lost your focus!" when the roll fails.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Caster character index.
/// * `skill` - Caster skill value used for the check.
/// * `d20` - Base d20 threshold before luck adjustment.
/// * `power` - Opposing power or resistance value.
///
/// # Returns
///
/// * `true` when focus is kept, `false` when it is lost.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub(crate) fn focus_roll_passes(
    characters: &[core::types::Character],
    cn: usize,
    skill: i32,
    d20: i32,
    power: i32,
) -> bool {
    // Ported from C++ chance_base(int cn, int skill, int d20, int power)
    let mut chance = d20 * skill / std::cmp::max(1, power);
    let (flags, luck) = (characters[cn].flags, characters[cn].luck);
    if (flags & CharacterFlags::Player.bits()) != 0 && luck < 0 {
        chance += luck / 500 - 1;
    }

    chance = chance.clamp(0, 18);

    let roll = crate::helpers::random_mod(20);
    roll as i32 <= chance && power <= skill + (skill / 2)
}

/// Reduces spell power by a target immunity value.
///
/// # Arguments
///
/// * `power` - Incoming spell power.
/// * `immun` - Target immunity skill value.
///
/// # Returns
///
/// * Effective spell power after immunity mitigation, with a minimum of `1`.
pub fn spell_immunity(power: i32, immun: i32) -> i32 {
    // Ported from C++ spell_immunity(int power, int immun)
    let immun = immun / 2;
    if power <= immun { 1 } else { power - immun }
}

/// Modified skill at which ability curves reach their design value. Top-rank
/// players sit around modified 275–300 in their main skills.
pub(crate) const SKILL_KNEE: i32 = 300;

/// Shared ability scaling curve: linear from `at_0` at skill 0 to `at_300` at
/// [`SKILL_KNEE`], then continuing at half that slope so gear past the knee
/// still pays off. Callers clamp the result when the effect must stay bounded.
///
/// # Arguments
///
/// * `power` - Modified skill value (negative values are treated as 0).
/// * `at_0` - Value at skill 0.
/// * `at_300` - Value at skill [`SKILL_KNEE`].
///
/// # Returns
///
/// * The scaled value, rounded toward `at_0`.
pub(crate) fn skill_knee_300(power: i32, at_0: i32, at_300: i32) -> i32 {
    let p = i64::from(power.max(0));
    let knee = i64::from(SKILL_KNEE);
    let (lo, hi) = (i64::from(at_0), i64::from(at_300));
    let span = hi - lo;
    let value = if p <= knee {
        lo + span * p / knee
    } else {
        hi + span * (p - knee) / (2 * knee)
    };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Reduces a target's effective resistance value by the caster's talent-derived
/// spell penetration percent.
///
/// Only affects whether a spell *lands* (the `SK_RESIST` opposed rolls and
/// `chance_base` checks); it deliberately does not touch `spell_immunity`, so
/// damage-scaling spells like Blast keep their power unaffected by this talent.
///
/// # Arguments
///
/// * `talent_runtime` - Per-character talent runtime bonuses.
/// * `caster_cn` - Caster character index.
/// * `raw_resist` - Target's raw `SK_RESIST` value before penetration.
///
/// # Returns
///
/// * `raw_resist` scaled down by `100 / (100 + penetration_percent)`.
pub fn effective_resist(
    talent_runtime: &[crate::game_state::TalentRuntimeBonuses],
    caster_cn: usize,
    raw_resist: i32,
) -> i32 {
    let pct = talent_runtime[caster_cn].spell_penetration_percent;
    if pct == 0 {
        return raw_resist;
    }
    raw_resist * 100 / (100 + pct)
}

/// Applies caster kindred and moon-phase modifiers to spell power.
///
/// # Arguments
///
/// * `globals` - Global server state.
/// * `power` - Base spell power.
/// * `kindred` - Caster kindred bitfield.
///
/// # Returns
///
/// * Modified spell power after kindred and moon-phase adjustments.
pub fn spell_race_mod(globals: &core::types::Global, power: i32, kindred: i32) -> i32 {
    // Ported from C++ spell_race_mod(int power, int kindred)

    let mut modf;
    if (kindred & KIN_ARCHHARAKIM as i32) != 0 {
        modf = 1.05;
    } else if (kindred & KIN_ARCHTEMPLAR as i32) != 0 {
        modf = 0.95;
    } else if (kindred & KIN_SORCERER as i32) != 0 || (kindred & KIN_WARRIOR as i32) != 0 {
        modf = 1.10;
    } else if (kindred & KIN_SEYAN_DU as i32) != 0 {
        modf = 0.95;
    } else if (kindred & KIN_HARAKIM as i32) != 0 {
        modf = 1.00;
    } else if (kindred & KIN_MERCENARY as i32) != 0 {
        modf = 1.05;
    } else if (kindred & KIN_TEMPLAR as i32) != 0 {
        modf = 0.90;
    } else {
        modf = 1.00;
    }

    if globals.newmoon != 0 {
        modf -= 0.15;
    }
    if globals.fullmoon != 0 {
        modf += 0.15;
    }

    (f64::from(power) * modf) as i32
}

/// Adds a spell item to a character's active spell slots.
///
/// Replaces weaker duplicate spells, rejects weaker overwrites, and evicts the
/// weakest active spell when all slots are full and the new spell is stronger.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Target character index receiving the spell.
/// * `in_` - Spell item index to attach.
///
/// # Returns
///
/// * `1` when the spell was attached, or `0` when it was rejected or neutralized.
///
/// # Panics
///
/// * Panics if `cn`, `in_`, an active spell item index, or the character's map position is invalid.
pub fn add_spell(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    in_: usize,
) -> i32 {
    // Ported from C++ add_spell(int cn, int in)
    let mut n = 0;
    let in2: usize;
    let mut weak = 999;
    let mut weakest = 99;
    let mut rejected = false;
    let m = characters[cn].x as usize
        + characters[cn].y as usize * core::constants::SERVER_MAPX as usize;
    let nomagic = map[m].flags & CharacterFlags::NoMagic.bits() != 0;
    if nomagic {
        return 0;
    }
    // Seeing Red grants immunity to new stun/slow/curse/disarm style debuffs
    // while active. Cooldown / passive temps fall outside this list, so the
    // recipient's own Seeing Red marker is never rejected here.
    if is_seeing_red_blocked_temp(items[in_].temp) && has_active_seeing_red(items, characters, cn) {
        items[in_].used = core::constants::USE_EMPTY;
        return 0;
    }
    // Overwrite spells if same spell is cast twice and the new spell is more powerful
    let mut found = false;

    for i in 0..20 {
        if characters[cn].spell[i] != 0 {
            let it_in2 = characters[cn].spell[i] as usize;
            let temp_in2 = items[it_in2].temp;
            let temp_in = items[in_].temp;
            if temp_in2 == temp_in {
                let power_in = items[in_].power;
                let power_in2 = items[it_in2].power;
                let active_in2 = items[it_in2].active;
                if power_in < power_in2 && active_in2 > core::constants::TICKS as u32 * 60 {
                    items[in_].used = core::constants::USE_EMPTY;
                    rejected = true;
                    found = true;
                    break;
                }
                items[it_in2].used = core::constants::USE_EMPTY;
                n = i;
                found = true;
                break;
            }
        }
    }
    if rejected {
        return 0;
    }
    if found {
        // n is set by the loop above
    } else {
        // Find empty slot or weakest spell
        let mut empty_found = false;
        for i in 0..20 {
            if characters[cn].spell[i] == 0 {
                n = i;
                empty_found = true;
                break;
            }
            let it_in2 = characters[cn].spell[i] as usize;
            let power_in2 = items[it_in2].power;
            if power_in2 < weak {
                weak = power_in2;
                weakest = i;
            }
        }
        if !empty_found {
            let power_in = items[in_].power;
            if weak < 999 && weak < power_in {
                n = weakest;
                in2 = characters[cn].spell[n] as usize;
                items[in2].used = core::constants::USE_EMPTY;
            } else {
                items[in_].used = core::constants::USE_EMPTY;
                return 0;
            }
        }
    }
    // Assign spell
    characters[cn].spell[n] = in_ as u32;
    items[in_].carried = cn as u16;
    do_update_char(characters, cn);
    1
}

/// Returns whether a character currently has the spell-exhaustion marker.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index to inspect.
///
/// # Returns
///
/// * `true` when a spell-exhaustion marker is active, otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or an active spell item index is invalid.
pub fn is_exhausted(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) -> bool {
    for n in 0..20 {
        let in_ = characters[cn].spell[n] as usize;
        if in_ != 0 {
            let temp = items[in_].temp;
            if temp == SK_BLAST as u16 {
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Red,
                    "You are still exhausted from your last spell!\n",
                );
                return true;
            }
        }
    }
    false
}

/// Adds a temporary spell-exhaustion marker to a character.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `cn` - Character index receiving exhaustion.
/// * `exhaust_length` - Exhaustion duration in ticks.
///
/// # Panics
///
/// * Panics if `cn` is invalid or the created item index becomes invalid.
pub fn add_exhaust(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    exhaust_length: i32,
) {
    // Ported from C++ add_exhaust(int cn, int len)
    let in_ = God::create_item(items, item_templates, characters, 1);
    if in_.is_none() {
        log::error!("god_create_item failed in add_exhaust");
        return;
    }
    {
        let item = &mut items[in_.unwrap()];
        let mut name_bytes = [0u8; 40];
        let name = b"Spell Exhaustion";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        item.name = name_bytes;
        item.flags |= ItemFlags::IF_SPELL.bits();
        item.sprite[1] = 97;
        item.duration = exhaust_length as u32;
        item.active = exhaust_length as u32;
        item.temp = SK_BLAST as u16;
        item.power = 255;
    }
    add_spell(map, items, characters, cn, in_.unwrap());
}

/// Converts an item template effect into an active spell on a character.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index receiving the copied spell effect.
/// * `in2` - Source item index providing spell metadata and bonuses.
///
/// # Panics
///
/// * Panics if `cn`, `in2`, or the created spell item index is invalid.
pub fn spell_from_item(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    in2: usize,
) {
    // Ported from C++ spell_from_item(int cn, int in2)
    let flags = characters[cn].flags;
    if (flags & CharacterFlags::NoMagic.bits()) != 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "The magic didn't work! Must be external influences.\n",
        );
        return;
    }
    let in_ = God::create_item(items, item_templates, characters, 1);
    if in_.is_none() {
        log::error!("god_create_item failed in skill_from_item");
        return;
    }

    let in_ = in_.unwrap();
    {
        items[in_].name = items[in2].name;
        items[in_].flags |= ItemFlags::IF_SPELL.bits();
        items[in_].armor[1] = items[in2].armor[1];
        items[in_].weapon[1] = items[in2].weapon[1];
        items[in_].hp[1] = items[in2].hp[1];
        items[in_].end[1] = items[in2].end[1];
        items[in_].mana[1] = items[in2].mana[1];
        items[in_].sprite_override = items[in2].sprite_override;
        for n in 0..5 {
            items[in_].attrib[n][1] = items[in2].attrib[n][1];
        }
        for n in 0..core::skills::MAX_SKILLS {
            items[in_].skill[n][1] = items[in2].skill[n][1];
        }
        let data0 = items[in2].data[0];
        if data0 != 0 {
            items[in_].sprite[1] = data0 as i16;
        } else {
            items[in_].sprite[1] = 93;
        }
        // Source items (eyes, potions, god weapons) aren't IF_SPELL, so the
        // timer migration never touched them: their durations are 18 TPS ticks.
        let duration = core::constants::scale_legacy_ticks_u32(items[in2].duration);
        items[in_].duration = duration;
        items[in_].active = duration;
        let data1 = items[in2].data[1];
        if data1 != 0 {
            items[in_].temp = data1 as u16;
        } else {
            items[in_].temp = 101;
        }
        items[in_].power = items[in2].power;
    }
    if add_spell(map, items, characters, cn, in_) == 0 {
        let name = items[in_].get_name().to_owned();
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Magical interference neutralised the {}'s effect.\n", name,),
        );
        return;
    }
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Green,
        "You feel changed.\n",
    );
    let sound = characters[cn].sound;
    char_play_sound(outbox, cn, i32::from(sound) + 1, -150, 0);
}

/// Final skill value with the attribute bonuses of active spell items removed.
///
/// `skill[5]` folds in attributes buffed by Bless / Sun's Blessing, so reading it
/// when recasting those buffs lets them feed back into their own power.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Character whose skill is read.
/// * `skill` - Skill index.
///
/// # Returns
///
/// * Skill power as if no spell item were granting attribute bonuses.
pub(super) fn unbuffed_skill_power(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
    skill: usize,
) -> i32 {
    let ch = &characters[cn];
    let (mut buffed, mut base) = (0, 0);
    for a in core::skills::get_skill_attribs(skill) {
        let spell_bonus: i32 = ch.spell[..20]
            .iter()
            .filter(|&&s| s != 0)
            .map(|&s| i32::from(items[s as usize].attrib[a][1]))
            .sum();
        buffed += i32::from(ch.attrib[a][5]);
        base += i32::from(ch.attrib[a][5]) - spell_bonus;
    }
    i32::from(ch.skill[skill][5]) - (buffed / 5 - base.max(0) / 5)
}

/// Computes the aggregate spellpower cap for a character.
///
/// # Arguments
///
/// * `cn` - Character whose primary attributes define the cap.
///
/// # Returns
///
/// * Sum of agility, strength, intelligence, willpower, and bravery base attributes.
pub fn spellpower(cn: &Character) -> i32 {
    let a = i32::from(cn.attrib[core::constants::AT_AGIL as usize][0]);
    let b = i32::from(cn.attrib[core::constants::AT_STREN as usize][0]);
    let c = i32::from(cn.attrib[core::constants::AT_INT as usize][0]);
    let d = i32::from(cn.attrib[core::constants::AT_WILL as usize][0]);
    let e = i32::from(cn.attrib[core::constants::AT_BRAVE as usize][0]);
    a + b + c + d + e
}

/// Removes all active spell items from a character.
///
/// # Arguments
///
/// * `gs` - Active game state containing character spell slots and spell items.
/// * `cn` - Character index whose spells should be removed.
///
/// # Panics
///
/// * Panics if `cn` or an active spell item index is invalid.
pub fn remove_spells(gs: &mut GameState, cn: usize) {
    for n in 0..20usize {
        let in_idx = gs.characters[cn].spell[n] as usize;
        if in_idx == 0 {
            continue;
        }
        gs.items[in_idx].used = core::constants::USE_EMPTY;
        gs.characters[cn].spell[n] = 0;
    }
    do_update_char(&mut gs.characters, cn);
}

/// Returns whether one character is facing another adjacent character.
///
/// # Arguments
///
/// * `cn` - Character whose facing direction is tested.
/// * `co` - Character whose position is compared against `cn`.
///
/// # Returns
///
/// * `true` when `co` is directly in front of `cn`, otherwise `false`.
pub fn is_facing(cn: &Character, co: &Character) -> bool {
    let dir = cn.dir;
    let cx = cn.x;
    let cy = cn.y;
    let ox = co.x;
    let oy = co.y;

    match dir {
        DX_RIGHT => cx + 1 == ox && cy == oy,
        DX_LEFT => cx - 1 == ox && cy == oy,
        DX_UP => cx == ox && cy - 1 == oy,
        DX_DOWN => cx == ox && cy + 1 == oy,
        _ => false,
    }
}

/// Returns whether one character has another adjacent character behind them.
///
/// # Arguments
///
/// * `cn` - Character whose facing direction is tested.
/// * `co` - Character whose position is compared against `cn`.
///
/// # Returns
///
/// * `true` when `co` is directly behind `cn`, otherwise `false`.
pub fn is_back(cn: &Character, co: &Character) -> bool {
    let dir = cn.dir;
    let cx = cn.x;
    let cy = cn.y;
    let ox = co.x;
    let oy = co.y;

    match dir {
        DX_LEFT => cx + 1 == ox && cy == oy,
        DX_RIGHT => cx - 1 == ox && cy == oy,
        DX_DOWN => cx == ox && cy - 1 == oy,
        DX_UP => cx == ox && cy + 1 == oy,
        _ => false,
    }
}

/// Logs the standard no-magic failure message for a character.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index receiving the failure message.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn nomagic(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    player_logging::log_event(
        cn,
        player_logging::PlayerLogCategory::Spell,
        player_logging::PlayerLogOutcome::Rejected,
        "magic_disabled",
    );
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "Your magic fails. You seem to be unable to cast spells.\n",
    );
}

/// Returns true if the character currently has an active spell-item with the
/// given skill `temp`, i.e. that skill is still on cooldown.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index to inspect.
/// * `skill_temp` - The `temp` value of the cooldown spell-item to look for
///   (typically the originating skill constant such as `SK_DELIVER_DEATH`).
///
/// # Returns
///
/// * `true` if a matching cooldown spell-item is still present.
pub(super) fn skill_on_cooldown(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    skill_temp: u16,
) -> bool {
    for n in 0..20 {
        let in_ = characters[cn].spell[n] as usize;
        if in_ != 0 && items[in_].temp == skill_temp {
            do_character_log(
                characters,
                outbox,
                cn,
                FontColor::Red,
                "That ability is still recharging.\n",
            );
            return true;
        }
    }
    false
}

/// Adds a per-skill cooldown spell-item to the caster.
///
/// The created item has no stat effect; its sole purpose is to remain in
/// `character.spell[]` for `len` ticks so that `skill_on_cooldown` can detect
/// it. Mirrors the pattern of `add_exhaust` but uses a caller-supplied skill
/// `temp` so each ability tracks its own recharge timer independently.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `cn` - Character index to receive the cooldown marker.
/// * `len` - Cooldown duration in ticks.
/// * `skill_temp` - Originating skill constant stored in `item.temp`.
/// * `name` - Display name used when the cooldown is reported (must fit 40 bytes).
pub(super) fn add_skill_cooldown(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    len: i32,
    skill_temp: u16,
    name: &[u8],
) {
    let in_ = match God::create_item(items, item_templates, characters, 1) {
        Some(i) => i,
        None => {
            log::error!("god_create_item failed in add_skill_cooldown");
            return;
        }
    };

    let item = &mut items[in_];
    let mut name_bytes = [0u8; 40];
    let nlen = name.len().min(40);
    name_bytes[..nlen].copy_from_slice(&name[..nlen]);
    item.name = name_bytes;
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 97;
    item.duration = len as u32;
    item.active = len as u32;
    item.temp = skill_temp;
    item.power = 255;

    add_spell(map, items, characters, cn, in_);
}

/// Returns whether `cn` currently has an active spell-item whose `temp`
/// matches `skill_temp`.
///
/// Used by the new Harakim abilities (Revenant Conduit, Spectral Pact,
/// Anguish-Earth) to gate behaviour on whether the relevant buff/debuff is
/// still in effect.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Character index to inspect.
/// * `skill_temp` - The `temp` value to look for in `character.spell[]`.
///
/// # Returns
///
/// * `true` when an entry with a matching temp is present.
pub(crate) fn has_active_spell_temp(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
    skill_temp: u16,
) -> bool {
    for n in 0..20 {
        let in_ = characters[cn].spell[n] as usize;
        if in_ != 0 && items[in_].temp == skill_temp {
            return true;
        }
    }
    false
}

/// Removes every active spell slot whose item `temp` matches `skill_temp`.
///
/// Unlike [`remove_spells`], this only clears the matching buff(s) and leaves
/// the caster's other active spells intact. Used to support toggling a
/// self-buff off by recasting it.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Caster character index.
/// * `skill_temp` - The `item.temp` marker to remove.
///
/// # Returns
///
/// * `true` if at least one matching spell slot was removed.
pub(crate) fn remove_active_spell_temp(
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    skill_temp: u16,
) -> bool {
    let mut removed = false;
    for n in 0..20 {
        let in_ = characters[cn].spell[n] as usize;
        if in_ != 0 && items[in_].temp == skill_temp {
            items[in_].used = core::constants::USE_EMPTY;
            characters[cn].spell[n] = 0;
            removed = true;
        }
    }
    if removed {
        do_update_char(characters, cn);
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::skill::tests::{active_spell_item, attach_marker, place_attacker};
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{DX_LEFTUP, SERVER_MAPX, TICKS, USE_ACTIVE, USE_EMPTY};
    use core::skills::{
        SK_BLESS, SK_REVENANT_CONDUIT2, SK_SEEING_RED2, SK_SPECTRAL_PACT2, SK_STUN,
    };

    /// Create a standalone spell item at `item_idx` that is not yet attached to anyone.
    fn spell_item(gs: &mut GameState, item_idx: usize, temp: u16, power: u32) {
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].temp = temp;
        gs.items[item_idx].power = power;
        gs.items[item_idx].active = 100;
        gs.items[item_idx].duration = 100;
    }

    fn character_at(x: i16, y: i16, dir: u8) -> Character {
        Character {
            x,
            y,
            dir,
            ..Default::default()
        }
    }

    #[test]
    fn has_active_spell_temp_detects_present_marker() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            assert!(!has_active_spell_temp(
                &gs.items,
                &gs.characters,
                cn,
                SK_REVENANT_CONDUIT2 as u16
            ));
            attach_marker(gs, cn, 0, 10, SK_REVENANT_CONDUIT2 as u16);
            assert!(has_active_spell_temp(
                &gs.items,
                &gs.characters,
                cn,
                SK_REVENANT_CONDUIT2 as u16
            ));
            assert!(!has_active_spell_temp(
                &gs.items,
                &gs.characters,
                cn,
                SK_SPECTRAL_PACT2 as u16
            ));
        });
    }

    #[test]
    fn effective_resist_scales_down_with_penetration_percent() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            assert_eq!(effective_resist(&gs.talent_runtime, cn, 100), 100);

            gs.talent_runtime[cn].spell_penetration_percent = 25;
            assert_eq!(effective_resist(&gs.talent_runtime, cn, 100), 80);
        });
    }

    #[test]
    fn spellcost_deducts_mana_or_rejects_when_short() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].a_mana = 30_000;

            assert_eq!(spellcost(&mut gs.characters, &mut gs.outbox, cn, 25), 0);
            assert_eq!(gs.characters[cn].a_mana, 5_000);

            assert_eq!(spellcost(&mut gs.characters, &mut gs.outbox, cn, 25), -1);
            assert_eq!(gs.characters[cn].a_mana, 5_000);
        });
    }

    #[test]
    fn spellcost_concentration_reduces_cost_down_to_one() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].a_mana = 100_000;
            gs.characters[cn].skill[SK_CONCEN][0] = 1;
            gs.characters[cn].skill[SK_CONCEN][5] = 150;

            assert_eq!(spellcost(&mut gs.characters, &mut gs.outbox, cn, 30), 0);
            assert_eq!(gs.characters[cn].a_mana, 85_000);

            gs.characters[cn].skill[SK_CONCEN][5] = 1000;
            assert_eq!(spellcost(&mut gs.characters, &mut gs.outbox, cn, 30), 0);
            assert_eq!(gs.characters[cn].a_mana, 84_000);
        });
    }

    #[test]
    fn spellcost_endurance_deducts_endurance_or_rejects_when_short() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].a_end = 12_000;

            assert_eq!(
                spellcost_endurance(&mut gs.characters, &mut gs.outbox, cn, 10),
                0
            );
            assert_eq!(gs.characters[cn].a_end, 2_000);

            assert_eq!(
                spellcost_endurance(&mut gs.characters, &mut gs.outbox, cn, 10),
                -1
            );
            assert_eq!(gs.characters[cn].a_end, 2_000);
        });
    }

    #[test]
    fn spell_immunity_subtracts_half_immunity_with_floor_of_one() {
        assert_eq!(spell_immunity(50, 40), 30);
        assert_eq!(spell_immunity(20, 40), 1);
        assert_eq!(spell_immunity(10, 0), 10);
    }

    #[test]
    fn spell_race_mod_applies_kindred_and_moon_modifiers() {
        with_test_gs(|gs| {
            gs.globals.newmoon = 0;
            gs.globals.fullmoon = 0;
            assert_eq!(spell_race_mod(&gs.globals, 100, 0), 100);
            assert_eq!(spell_race_mod(&gs.globals, 100, KIN_TEMPLAR as i32), 90);
            assert_eq!(spell_race_mod(&gs.globals, 100, KIN_MERCENARY as i32), 105);
            assert_eq!(spell_race_mod(&gs.globals, 100, KIN_SORCERER as i32), 110);

            gs.globals.newmoon = 1;
            assert_eq!(spell_race_mod(&gs.globals, 100, 0), 85);

            gs.globals.newmoon = 0;
            gs.globals.fullmoon = 1;
            // 1.15 is not exactly representable, so the truncated result may land on 114.
            assert!((114..=115).contains(&spell_race_mod(&gs.globals, 100, 0)));
        });
    }

    #[test]
    fn chance_base_always_fails_against_overwhelming_power() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            for _ in 0..50 {
                assert_eq!(
                    chance_base(&gs.characters, &mut gs.outbox, cn, 10, 20, 16),
                    -1
                );
            }
        });
    }

    #[test]
    fn chance_base_usually_succeeds_against_weak_power() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let successes = (0..100)
                .filter(|_| chance_base(&gs.characters, &mut gs.outbox, cn, 100, 12, 10) == 0)
                .count();
            assert!(successes > 50, "only {successes} of 100 rolls succeeded");
        });
    }

    #[test]
    fn add_spell_replaces_same_temp_in_place() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_marker(gs, cn, 3, 500, 77);
            spell_item(gs, 501, 77, 10);

            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 501),
                1
            );

            assert_eq!(gs.characters[cn].spell[3], 501);
            assert_eq!(gs.items[500].used, USE_EMPTY);
            assert_eq!(gs.items[501].carried, cn as u16);
        });
    }

    #[test]
    fn add_spell_rejects_weaker_duplicate_of_long_running_spell() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_marker(gs, cn, 0, 500, 77);
            gs.items[500].active = TICKS as u32 * 60 + 1;
            spell_item(gs, 501, 77, 10);

            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 501),
                0
            );

            assert_eq!(gs.characters[cn].spell[0], 500);
            assert_eq!(gs.items[500].used, USE_ACTIVE);
            assert_eq!(gs.items[501].used, USE_EMPTY);

            spell_item(gs, 502, 77, 50);
            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 502),
                1
            );
            assert_eq!(gs.characters[cn].spell[0], 502);
        });
    }

    #[test]
    fn add_spell_evicts_weakest_spell_only_when_new_spell_is_stronger() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            for slot in 0..20 {
                attach_marker(gs, cn, slot, 500 + slot, 1000 + slot as u16);
                gs.items[500 + slot].power = 30 + slot as u32;
            }
            gs.items[505].power = 5;

            spell_item(gs, 600, 2000, 20);
            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 600),
                1
            );
            assert_eq!(gs.characters[cn].spell[5], 600);
            assert_eq!(gs.items[505].used, USE_EMPTY);

            spell_item(gs, 601, 2001, 1);
            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 601),
                0
            );
            assert_eq!(gs.items[601].used, USE_EMPTY);
            assert!(gs.characters[cn].spell.iter().all(|&s| s != 601));
        });
    }

    #[test]
    fn add_spell_is_neutralised_on_nomagic_tiles() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let m = 10 + 10 * SERVER_MAPX as usize;
            gs.map[m].flags |= CharacterFlags::NoMagic.bits();
            spell_item(gs, 500, 77, 10);

            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 500),
                0
            );
            assert!(active_spell_item(gs, cn, 77).is_none());
        });
    }

    #[test]
    fn add_spell_blocks_crowd_control_while_seeing_red_is_active() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_marker(gs, cn, 0, 500, SK_SEEING_RED2 as u16);
            spell_item(gs, 501, SK_STUN as u16, 10);

            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 501),
                0
            );
            assert_eq!(gs.items[501].used, USE_EMPTY);
            assert!(active_spell_item(gs, cn, SK_STUN).is_none());

            spell_item(gs, 502, SK_BLESS as u16, 10);
            assert_eq!(
                add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, 502),
                1
            );
        });
    }

    #[test]
    fn add_exhaust_marks_the_character_exhausted() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            assert!(!is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));

            add_exhaust(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                10,
            );

            assert!(is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));
            let in_ = active_spell_item(gs, cn, SK_BLAST).expect("exhaustion marker");
            assert_eq!(gs.items[in_].active, 10);
            assert_eq!(gs.items[in_].power, 255);
        });
    }

    #[test]
    fn spell_from_item_copies_bonuses_and_defaults_sprite_and_temp() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            spell_item(gs, 500, 0, 12);
            gs.items[500].armor[1] = 4;
            gs.items[500].attrib[2][1] = 3;
            gs.items[500].duration = 77;

            spell_from_item(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                500,
            );

            let in_ = active_spell_item(gs, cn, 101).expect("default temp 101");
            assert_eq!(gs.items[in_].sprite[1], 93);
            assert_eq!(gs.items[in_].armor[1], 4);
            assert_eq!(gs.items[in_].attrib[2][1], 3);
            assert_eq!(gs.items[in_].active, 154); // 77 legacy ticks at 36 TPS
            assert_eq!(gs.items[in_].power, 12);
        });
    }

    #[test]
    fn spell_from_item_uses_item_data_for_sprite_and_temp() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            spell_item(gs, 500, 0, 12);
            gs.items[500].data[0] = 321;
            gs.items[500].data[1] = 222;

            spell_from_item(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                500,
            );

            let in_ = active_spell_item(gs, cn, 222).expect("temp from data[1]");
            assert_eq!(gs.items[in_].sprite[1], 321);
        });
    }

    #[test]
    fn spell_from_item_does_nothing_for_nomagic_characters() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].flags |= CharacterFlags::NoMagic.bits();
            spell_item(gs, 500, 0, 12);

            spell_from_item(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                500,
            );

            assert!(gs.characters[cn].spell.iter().all(|&s| s == 0));
        });
    }

    #[test]
    fn unbuffed_skill_power_strips_spell_attribute_bonuses() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            for a in 0..5 {
                gs.characters[cn].attrib[a][5] = 65;
            }
            gs.characters[cn].skill[SK_BLESS][5] = 69;
            assert_eq!(
                unbuffed_skill_power(&gs.items, &gs.characters, cn, SK_BLESS),
                69
            );

            attach_marker(gs, cn, 0, 500, 77);
            for a in 0..5 {
                gs.items[500].attrib[a][1] = 15;
            }

            // Three attributes lose 15 each: 195/5 - 150/5 = 9 skill points.
            assert_eq!(
                unbuffed_skill_power(&gs.items, &gs.characters, cn, SK_BLESS),
                60
            );
        });
    }

    #[test]
    fn spellpower_sums_base_attributes() {
        let mut ch = Character::default();
        for (a, value) in [10u16, 20, 30, 40, 50].into_iter().enumerate() {
            ch.attrib[a][0] = value;
            ch.attrib[a][5] = 999;
        }
        assert_eq!(spellpower(&ch), 150);
    }

    #[test]
    fn remove_spells_clears_every_slot() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_marker(gs, cn, 0, 500, 77);
            attach_marker(gs, cn, 7, 501, 78);

            remove_spells(gs, cn);

            assert!(gs.characters[cn].spell.iter().all(|&s| s == 0));
            assert_eq!(gs.items[500].used, USE_EMPTY);
            assert_eq!(gs.items[501].used, USE_EMPTY);
        });
    }

    #[test]
    fn remove_active_spell_temp_keeps_other_spells() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_marker(gs, cn, 0, 500, 77);
            attach_marker(gs, cn, 1, 501, 78);

            assert!(remove_active_spell_temp(
                &mut gs.items,
                &mut gs.characters,
                cn,
                77
            ));
            assert!(!remove_active_spell_temp(
                &mut gs.items,
                &mut gs.characters,
                cn,
                77
            ));

            assert_eq!(gs.characters[cn].spell[0], 0);
            assert_eq!(gs.items[500].used, USE_EMPTY);
            assert_eq!(gs.characters[cn].spell[1], 501);
        });
    }

    #[test]
    fn skill_cooldown_round_trip() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            assert!(!skill_on_cooldown(
                &gs.items,
                &gs.characters,
                &mut gs.outbox,
                cn,
                77
            ));

            add_skill_cooldown(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                50,
                77,
                b"Test Cooldown",
            );

            assert!(skill_on_cooldown(
                &gs.items,
                &gs.characters,
                &mut gs.outbox,
                cn,
                77
            ));
            let in_ = active_spell_item(gs, cn, 77).expect("cooldown marker");
            assert_eq!(gs.items[in_].active, 50);
            assert_eq!(gs.items[in_].get_name(), "Test Cooldown");
        });
    }

    #[test]
    fn is_facing_and_is_back_check_the_cardinal_tile() {
        let target = character_at(11, 10, 0);
        let facing_right = character_at(10, 10, DX_RIGHT);
        let facing_left = character_at(10, 10, DX_LEFT);
        let facing_up = character_at(11, 11, DX_UP);
        let facing_down = character_at(11, 9, DX_DOWN);

        assert!(is_facing(&facing_right, &target));
        assert!(!is_back(&facing_right, &target));
        assert!(is_back(&facing_left, &target));
        assert!(!is_facing(&facing_left, &target));
        assert!(is_facing(&facing_up, &target));
        assert!(is_facing(&facing_down, &target));

        let diagonal = character_at(12, 11, DX_LEFTUP);
        assert!(!is_facing(&diagonal, &target));
        assert!(!is_back(&diagonal, &target));
    }

    #[test]
    fn player_or_ghost_accepts_players_and_own_companion_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            place_attacker(gs, cn, 2, 1, 0);
            let player = gs.characters[cn];
            let mut npc = gs.characters[2];

            assert!(!player_or_ghost(&player, cn, &npc));
            assert!(player_or_ghost(&player, cn, &player));

            npc.data[63] = cn as i32;
            assert!(player_or_ghost(&player, cn, &npc));
            assert!(!player_or_ghost(&npc, 2, &player));
        });
    }

    #[test]
    fn skill_knee_300_is_linear_to_the_knee_then_half_slope() {
        assert_eq!(skill_knee_300(-5, 30, 75), 30);
        assert_eq!(skill_knee_300(0, 30, 75), 30);
        assert_eq!(skill_knee_300(150, 30, 75), 52);
        assert_eq!(skill_knee_300(300, 30, 75), 75);
        assert_eq!(skill_knee_300(350, 30, 75), 78);
        assert_eq!(skill_knee_300(450, 30, 75), 86);
        assert_eq!(skill_knee_300(600, 0, 600), 900);
        assert!(skill_knee_300(350, 50, 150) > skill_knee_300(300, 50, 150));
    }
}
