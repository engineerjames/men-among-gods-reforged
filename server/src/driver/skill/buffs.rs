use super::common::{
    add_exhaust, add_spell, is_exhausted, player_or_ghost, spell_race_mod, spellcost, spellpower,
    unbuffed_skill_power,
};
use crate::chlog;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::state::logging::{char_play_sound, do_area_log, do_character_log};
use crate::state::stats::do_update_char;
use crate::state::visibility::do_char_can_see;
use core::constants::{CNTSAY, CharacterFlags, ItemFlags, MAXSAY, TICKS};
use core::skills::{
    SK_BLESS, SK_ENHANCE, SK_HEAL, SK_LIGHT, SK_MSHIELD, SK_PROTECT, SK_SENSE, SK_WIMPY,
};
use core::string_operations::c_string_to_str;
use core::types::FontColor;

/// Applies the Light spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the spell item and emit feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base spell power before race and moon modifiers.
///
/// # Returns
///
/// * `true` when Light was applied, or `false` when item creation or attachment failed.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_light(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    // Ported from C++ spell_light(int cn, int co, int power)
    let in_ = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_.is_none() {
        log::error!("god_create_item failed in spell_light");
        return false;
    }
    let power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);
    {
        let in_idx = in_.unwrap();
        let mut name_bytes = [0u8; 40];
        let name = b"Light";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_idx].name = name_bytes;
        gs.items[in_idx].flags |= ItemFlags::IF_SPELL.bits();
        gs.items[in_idx].light[1] = std::cmp::min(250, power * 4) as i16;
        gs.items[in_idx].sprite[1] = 85;
        gs.items[in_idx].duration = (TICKS * 60 * 30) as u32;
        gs.items[in_idx].active = (TICKS * 60 * 30) as u32;
        gs.items[in_idx].temp = SK_LIGHT as u16;
        gs.items[in_idx].power = power as u32;
    }
    if cn != co {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_.unwrap()) == 0 {
            let name = gs.items[in_.unwrap()].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        let sense = gs.characters[co].skill[SK_SENSE][5];
        if sense + 10 > power as u16 {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                core::types::FontColor::Green,
                &format!("{} cast light on you.\n", c_string_to_str(&reference)),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                core::types::FontColor::Green,
                "You start to emit light.\n",
            );
        }
        let name = gs.characters[co].name;
        let (x, y) = (gs.characters[co].x, gs.characters[co].y);
        do_area_log(
            &gs.map,
            &gs.characters,
            &mut gs.outbox,
            co,
            0,
            i32::from(x),
            i32::from(y),
            core::types::FontColor::Green,
            &format!("{} starts to emit light.\n", c_string_to_str(&name)),
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let (x, y) = (gs.characters[co].x, gs.characters[co].y);
        EffectManager::fx_add_effect(&mut gs.effects, 7, 0, i32::from(x), i32::from(y), 0);
    } else {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_.unwrap()) == 0 {
            let name = gs.items[in_.unwrap()].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            "You start to emit light.\n",
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = gs.characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Light");
        }
        crate::quest_completion::record_self_buffed(gs, cn);
        let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
        EffectManager::fx_add_effect(&mut gs.effects, 7, 0, i32::from(x), i32::from(y), 0);
    }
    let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
    EffectManager::fx_add_effect(&mut gs.effects, 7, 0, i32::from(x), i32::from(y), 0);
    true
}

/// Handles direct player/NPC use of the Light skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, costs, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` or the selected target index is invalid.
pub fn skill_light(gs: &mut GameState, cn: usize) {
    // rate limit for player
    let is_player = (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0;
    if is_player {
        gs.characters[cn].data[71] = (gs.characters[cn].data[71] + CNTSAY).min(MAXSAY + CNTSAY);
        let over = gs.characters[cn].data[71] > MAXSAY;
        if over {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Red,
                "Oops, you're a bit too fast for me!\n",
            );
            return;
        }
    }

    let co = if gs.characters[cn].skill_target1 != 0 {
        gs.characters[cn].skill_target1 as usize
    } else {
        cn
    };

    if do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    ) == 0
    {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 5) != 0 {
        return;
    }

    let light_skill = gs.characters[cn].skill[SK_LIGHT][5];
    spell_light(gs, cn, co, i32::from(light_skill));

    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS / 4,
    );
}

/// Applies the Protection spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the spell item and emit feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base spell power before target cap and race modifiers.
///
/// # Returns
///
/// * `true` when Protection was applied, or `false` when item creation or attachment failed.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_protect(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_protect");
        return false;
    }
    let in_ = in_opt.unwrap();

    // cap power to target's spellpower
    let mut power = power;
    let target_spellpower = spellpower(&gs.characters[co]);
    if power > target_spellpower {
        if cn != co {
            let reference = gs.characters[co].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!(
                    "Seeing that {} is not powerful enough for your spell, you reduced its strength.\n",
                    c_string_to_str(&reference)
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                "You are not powerful enough to use the full strength of this spell.\n",
            );
        }
        power = target_spellpower;
    }

    let power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Protection";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_].name = name_bytes;
        gs.items[in_].flags |= ItemFlags::IF_SPELL.bits();
        gs.items[in_].armor[1] = (power / 4 + 4) as i8;
        gs.items[in_].sprite[1] = 86;
        gs.items[in_].duration = (TICKS * 60 * 10) as u32;
        gs.items[in_].active = (TICKS * 60 * 10) as u32;
        gs.items[in_].temp = SK_PROTECT as u16;
        gs.items[in_].power = power as u32;
    }

    if cn != co {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }

        let sense = gs.characters[co].skill[SK_SENSE][5];
        if i32::from(sense) + 10 > power {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Green,
                &format!("{} cast protect on you.\n", c_string_to_str(&reference)),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Red,
                "You feel protected.\n",
            );
        }

        let name = gs.characters[co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Yellow,
            &format!("{} is now protected.\n", name),
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let target_name = gs.characters[co].get_name().to_owned();
        chlog!(cn, "Cast Protect on {}", target_name);
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[co].x),
            i32::from(gs.characters[co].y),
            0,
        );
    } else {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "You feel protected.\n",
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = gs.characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Protect");
        }
        crate::quest_completion::record_self_buffed(gs, cn);
        let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
        EffectManager::fx_add_effect(&mut gs.effects, 6, 0, i32::from(x), i32::from(y), 0);
    }

    EffectManager::fx_add_effect(
        &mut gs.effects,
        7,
        0,
        i32::from(gs.characters[cn].x),
        i32::from(gs.characters[cn].y),
        0,
    );

    true
}

/// Handles direct player/NPC use of the Protection skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, costs, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` or the selected target index is invalid.
pub fn skill_protect(gs: &mut GameState, cn: usize) {
    let has_skill = gs.characters[cn].skill[SK_PROTECT][5] != 0;
    if !has_skill {
        return;
    }

    let mut co = if gs.characters[cn].skill_target1 != 0 {
        gs.characters[cn].skill_target1 as usize
    } else {
        cn
    };

    if do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    ) == 0
    {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if !player_or_ghost(&gs.characters[cn], cn, &gs.characters[co]) {
        let name_from = gs.characters[co].get_name().to_owned();
        let name_to = gs.characters[cn].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            &format!(
                "Changed target of spell from {} to {}.\n",
                name_from, name_to
            ),
        );
        co = cn;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 15) != 0 {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_PROTECT][5]);
    spell_protect(gs, cn, co, power);

    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS / 2,
    );
}

/// Applies the Enhance Weapon spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the spell item and emit feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base spell power before target cap and race modifiers.
///
/// # Returns
///
/// * `true` when Enhance Weapon was applied, or `false` when item creation or attachment failed.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_enhance(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_enhance");
        return false;
    }
    let in_ = in_opt.unwrap();

    // cap power to target's spellpower
    let mut power = power;
    let target_spellpower = spellpower(&gs.characters[co]);
    if power > target_spellpower {
        if cn != co {
            let reference = gs.characters[co].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!(
                    "Seeing that {} is not powerful enough for your spell, you reduced its strength.\n",
                    c_string_to_str(&reference)
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                "You are not powerful enough to use the full strength of this spell.\n",
            );
        }
        power = target_spellpower;
    }

    let power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Enhance Weapon";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_].name = name_bytes;
        gs.items[in_].flags |= ItemFlags::IF_SPELL.bits();
        gs.items[in_].weapon[1] = (power / 4 + 4) as i8;
        gs.items[in_].sprite[1] = 87;
        gs.items[in_].duration = (TICKS * 60 * 10) as u32;
        gs.items[in_].active = (TICKS * 60 * 10) as u32;
        gs.items[in_].temp = SK_ENHANCE as u16;
        gs.items[in_].power = power as u32;
    }

    if cn != co {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        let sense = gs.characters[co].skill[SK_SENSE][5];
        if i32::from(sense) + 10 > power {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Yellow,
                &format!(
                    "{} cast enhance weapon on you.\n",
                    c_string_to_str(&reference)
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Red,
                "Your weapon feels stronger.\n",
            );
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Yellow,
            &format!(
                "{}'s weapon is now stronger.\n",
                gs.characters[co].get_name().to_owned()
            ),
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let target_name = gs.characters[co].get_name().to_owned();
        chlog!(cn, "Cast Enhance on {}", target_name);

        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[co].x),
            i32::from(gs.characters[co].y),
            0,
        );
    } else {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Your weapon feels stronger.\n",
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = gs.characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Enhance");
        }
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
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

    true
}

/// Handles direct player/NPC use of the Enhance Weapon skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, costs, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` or the selected target index is invalid.
pub fn skill_enhance(gs: &mut GameState, cn: usize) {
    let co = if gs.characters[cn].skill_target1 != 0 {
        gs.characters[cn].skill_target1 as usize
    } else {
        cn
    };

    if do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    ) == 0
    {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if !player_or_ghost(&gs.characters[cn], cn, &gs.characters[co]) {
        let name_from = gs.characters[co].get_name().to_owned();
        let name_to = gs.characters[cn].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            &format!(
                "Changed target of spell from {} to {}.\n",
                name_from, name_to
            ),
        );
        // change target to self
        let co = cn;
        // continue with self
        if spellcost(&mut gs.characters, &mut gs.outbox, cn, 15) != 0 {
            return;
        }
        let power = i32::from(gs.characters[cn].skill[SK_ENHANCE][5]);
        spell_enhance(gs, cn, co, power);
        add_exhaust(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            cn,
            TICKS / 2,
        );
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 15) != 0 {
        return;
    }

    let power = i32::from(gs.characters[cn].skill[SK_ENHANCE][5]);
    spell_enhance(gs, cn, co, power);
    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS / 2,
    );
}

/// Applies the Bless spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the spell item and emit feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base spell power before target cap and race modifiers.
///
/// # Returns
///
/// * `true` when Bless was applied, or `false` when item creation or attachment failed.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_bless(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_bless");
        return false;
    }
    let in_ = in_opt.unwrap();

    let mut power = power;
    let tmp = spellpower(&gs.characters[co]);
    if power > tmp {
        if cn != co {
            let reference = gs.characters[co].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!(
                    "Seeing that {} is not powerful enough for your spell, you reduced its strength.\n",
                    c_string_to_str(&reference)
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                "You are not powerful enough to use the full strength of this spell.\n",
            );
        }
        power = tmp;
    }

    let power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Bless";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_].name = name_bytes;
        gs.items[in_].flags |= ItemFlags::IF_SPELL.bits();
        for n in 0..5 {
            gs.items[in_].attrib[n][1] = (power / 5 + 3) as i16;
        }
        gs.items[in_].sprite[1] = 88; // TODO: assign unique spell-effect sprite ID once buff sprite assets are finalized
        gs.items[in_].duration = (TICKS * 60 * 10) as u32;
        gs.items[in_].active = (TICKS * 60 * 10) as u32;
        gs.items[in_].temp = SK_BLESS as u16;
        gs.items[in_].power = power as u32;
    }

    if cn != co {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        let sense = gs.characters[co].skill[SK_SENSE][5];
        if i32::from(sense) + 10 > power {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Yellow,
                &format!("{} cast bless on you.\n", c_string_to_str(&reference)),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Red,
                "You have been blessed.\n",
            );
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Yellow,
            &format!("{} was blessed.\n", gs.characters[co].get_name().to_owned()),
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        chlog!(
            cn,
            "Cast Bless on {}",
            gs.characters[co].get_name().to_owned()
        );
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[co].x),
            i32::from(gs.characters[co].y),
            0,
        );
    } else {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Yellow,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "You have been blessed.\n",
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = gs.characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Bless");
        }
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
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

    true
}

/// Handles direct player/NPC use of the Bless skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, costs, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` or the selected target index is invalid.
pub fn skill_bless(gs: &mut GameState, cn: usize) {
    let co = if gs.characters[cn].skill_target1 != 0 {
        gs.characters[cn].skill_target1 as usize
    } else {
        cn
    };

    if do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    ) == 0
    {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if !player_or_ghost(&gs.characters[cn], cn, &gs.characters[co]) {
        let name_from = gs.characters[co].get_name().to_owned();
        let name_to = gs.characters[cn].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            &format!(
                "Changed target of spell from {} to {}.\n",
                name_from, name_to
            ),
        );
        // change target to self
        let co = cn;
        if spellcost(&mut gs.characters, &mut gs.outbox, cn, 35) != 0 {
            return;
        }
        spell_bless(
            gs,
            cn,
            co,
            unbuffed_skill_power(&gs.items, &gs.characters, cn, SK_BLESS),
        );
        add_exhaust(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            cn,
            TICKS,
        );
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 35) != 0 {
        return;
    }

    spell_bless(
        gs,
        cn,
        co,
        unbuffed_skill_power(&gs.items, &gs.characters, cn, SK_BLESS),
    );
    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS,
    );
}

/// Toggles the Guardian Angel protective spell for a character.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index activating or dismissing Guardian Angel.
///
/// # Panics
///
/// * Panics if `cn`, an active spell item index, or the created spell item index is invalid.
pub fn skill_wimp(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    // If Guardian Angel already active, remove it
    for n in 0..20 {
        let in_idx = characters[cn].spell[n];
        if in_idx != 0 {
            let temp = items[in_idx as usize].temp;
            if temp == SK_WIMPY as u16 {
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Green,
                    "Guardian Angel no longer active.\n",
                );
                items[in_idx as usize].used = core::constants::USE_EMPTY;
                characters[cn].spell[n] = 0;
                do_update_char(characters, cn);
                chlog!(cn, "Dismissed Guardian Angel");
                return;
            }
        }
    }

    let a_end = characters[cn].a_end;
    if a_end < 20000 {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "You're too exhausted to call on your Guardian Angel.\n",
        );
        return;
    }

    characters[cn].a_end -= 20000;

    let in_opt = God::create_item(items, item_templates, characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_wimp");
        return;
    }
    let in_idx = in_opt.unwrap();

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Guardian Angel";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        items[in_idx].name = name_bytes;
        items[in_idx].flags |= ItemFlags::IF_SPELL.bits() | ItemFlags::IF_PERMSPELL.bits();
        items[in_idx].hp[0] = -1;
        items[in_idx].end[0] = -1;
        items[in_idx].mana[0] = -1;
        items[in_idx].sprite[1] = 94;
        items[in_idx].duration = (TICKS * 60 * 60 * 2) as u32;
        items[in_idx].active = (TICKS * 60 * 60 * 2) as u32;
        items[in_idx].temp = SK_WIMPY as u16;
        items[in_idx].power = u32::from(characters[cn].skill[SK_WIMPY][5]);
    }

    if add_spell(map, items, characters, cn, in_idx) == 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Magical interference neutralised the {}'s effect.\n",
                items[in_idx].get_name().to_owned()
            ),
        );
        return;
    }
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Green,
        "Guardian Angel active!\n",
    );
    let sound = characters[cn].sound;
    char_play_sound(outbox, cn, i32::from(sound) + 1, -150, 0);
    chlog!(cn, "Cast Guardian Angel");
    EffectManager::fx_add_effect(
        effects,
        7,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );
    EffectManager::fx_add_effect(
        effects,
        6,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );
}

/// Magic Shield armor bonus and power for its remaining duration.
///
/// The legacy formulas (`active / 1024 + 1` armor, `active / 256` power) count
/// 18 TPS ticks, so `active` is converted back to legacy ticks first.
///
/// # Arguments
///
/// * `active` - Remaining shield duration in current server ticks.
///
/// # Returns
///
/// * `(armor, power)` for the shield spell item.
pub(crate) fn mshield_strength(active: u32) -> (i8, u32) {
    let legacy =
        u64::from(active) * core::constants::LEGACY_TICKS as u64 / core::constants::TICKS as u64;
    ((legacy / 1024 + 1) as i8, (legacy / 256) as u32)
}

/// Applies the Magic Shield spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the spell item and emit feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base spell power before race and moon modifiers.
///
/// # Returns
///
/// * `true` when Magic Shield was applied, or `false` when item creation or attachment failed.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_mshield(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in skill_mshield");
        return false;
    }
    let in_ = in_opt.unwrap();

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Magic Shield";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_].name = name_bytes;
        gs.items[in_].flags |= ItemFlags::IF_SPELL.bits();
        gs.items[in_].sprite[1] = 95;
        let dur = core::constants::scale_legacy_ticks(spell_race_mod(
            &gs.globals,
            power * 256,
            gs.characters[cn].kindred,
        ));
        gs.items[in_].duration = dur as u32;
        gs.items[in_].active = dur as u32;
        (gs.items[in_].armor[1], gs.items[in_].power) = mshield_strength(dur as u32);
        gs.items[in_].temp = SK_MSHIELD as u16;
    }

    if cn != co {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        let sense = gs.characters[co].skill[SK_SENSE][5];
        if i32::from(sense) + 10 > power {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Green,
                &format!(
                    "{} cast magic shield on you.\n",
                    c_string_to_str(&reference)
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                FontColor::Red,
                "Magic Shield active!\n",
            );
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!(
                "{}'s Magic Shield activated.\n",
                gs.characters[co].get_name().to_owned()
            ),
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        chlog!(
            cn,
            "Cast Magic Shield on {}",
            gs.characters[co].get_name().to_owned()
        );
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[co].x),
            i32::from(gs.characters[co].y),
            0,
        );
    } else {
        if add_spell(&gs.map, &mut gs.items, &mut gs.characters, cn, in_) == 0 {
            let name = gs.items[in_].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                &format!("Magical interference neutralised the {}'s effect.\n", name),
            );
            return false;
        }
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            "Magic Shield active!\n",
        );
        let sound = gs.characters[cn].sound;
        char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = gs.characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Magic Shield");
        }
        EffectManager::fx_add_effect(
            &mut gs.effects,
            6,
            0,
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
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

    true
}

/// Handles direct player/NPC use of the Magic Shield skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for costs, focus checks, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` is not a valid character index.
pub fn skill_mshield(gs: &mut GameState, cn: usize) {
    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 25) != 0 {
        return;
    }

    spell_mshield(
        gs,
        cn,
        cn,
        i32::from(gs.characters[cn].skill[SK_MSHIELD][5]),
    );
    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        core::constants::TICKS * 3,
    );
}

/// Heals a target character and emits spell feedback.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Healing power used to restore hit points.
///
/// # Returns
///
/// * Always `true` after applying the heal.
///
/// # Panics
///
/// * Panics if `cn` or `co` is not a valid character index.
pub fn spell_heal(
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    power: i32,
) -> bool {
    if cn != co {
        characters[co].a_hp += spell_race_mod(globals, power * 2500, characters[cn].kindred);
        if characters[co].a_hp > i32::from(characters[co].hp[5]) * 1000 {
            characters[co].a_hp = i32::from(characters[co].hp[5]) * 1000;
        }
        let sense = characters[co].skill[SK_SENSE][5];
        if i32::from(sense) + 10 > power {
            let reference = characters[cn].reference;
            do_character_log(
                characters,
                outbox,
                co,
                FontColor::Green,
                &format!("{} cast heal on you.\n", c_string_to_str(&reference)),
            );
        } else {
            do_character_log(
                characters,
                outbox,
                co,
                FontColor::Red,
                "You have been healed.\n",
            );
        }
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            &format!("{} was healed.\n", characters[co].get_name().to_owned()),
        );
        let sound = characters[cn].sound;
        char_play_sound(outbox, co, i32::from(sound) + 1, -150, 0);
        char_play_sound(outbox, cn, i32::from(sound) + 1, -150, 0);
        chlog!(cn, "Cast Heal on {}", characters[co].get_name().to_owned());
        EffectManager::fx_add_effect(
            effects,
            6,
            0,
            i32::from(characters[co].x),
            i32::from(characters[co].y),
            0,
        );
    } else {
        characters[cn].a_hp += power * 2500;
        if characters[cn].a_hp > i32::from(characters[cn].hp[5]) * 1000 {
            characters[cn].a_hp = i32::from(characters[cn].hp[5]) * 1000;
        }
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "You have been healed.\n",
        );
        let sound = characters[cn].sound;
        char_play_sound(outbox, cn, i32::from(sound) + 1, -150, 0);
        let flags = characters[cn].flags;
        if (flags & CharacterFlags::Player.bits()) != 0 {
            chlog!(cn, "Cast Heal");
        }
        EffectManager::fx_add_effect(
            effects,
            6,
            0,
            i32::from(characters[cn].x),
            i32::from(characters[cn].y),
            0,
        );
    }

    EffectManager::fx_add_effect(
        effects,
        7,
        0,
        i32::from(characters[cn].x),
        i32::from(characters[cn].y),
        0,
    );

    true
}

/// Handles direct player/NPC use of the Heal skill.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, costs, and healing.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn` or the selected target index is invalid.
pub fn skill_heal(gs: &mut GameState, cn: usize) {
    let mut co = if gs.characters[cn].skill_target1 != 0 {
        gs.characters[cn].skill_target1 as usize
    } else {
        cn
    };

    if do_char_can_see(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
        co,
    ) == 0
    {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if !player_or_ghost(&gs.characters[cn], cn, &gs.characters[co]) {
        let name_from = gs.characters[co].get_name().to_owned();
        let name_to = gs.characters[cn].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            &format!(
                "Changed target of spell from {} to {}.\n",
                name_from, name_to
            ),
        );
        co = cn;
        if spellcost(&mut gs.characters, &mut gs.outbox, cn, 25) != 0 {
            return;
        }
        {
            let power = i32::from(gs.characters[cn].skill[SK_HEAL][5]);
            spell_heal(
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                &mut gs.outbox,
                cn,
                co,
                power,
            )
        };
        add_exhaust(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            cn,
            TICKS * 2,
        );
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 25) != 0 {
        return;
    }

    {
        let power = i32::from(gs.characters[cn].skill[SK_HEAL][5]);
        spell_heal(
            &mut gs.characters,
            &mut gs.effects,
            &gs.globals,
            &mut gs.outbox,
            cn,
            co,
            power,
        )
    };

    add_exhaust(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 2,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::skill::common::remove_active_spell_temp;
    use crate::driver::skill::tests::{active_spell_item, place_attacker};
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::USE_ACTIVE;
    use core::traits::KIN_TEMPLAR;

    /// Player at (10,10) with neutral kindred, no moon, and a usable spell template.
    fn caster(gs: &mut GameState) -> usize {
        let (cn, _nr) = add_test_player(gs);
        gs.item_templates[1].used = USE_ACTIVE;
        gs.globals.newmoon = 0;
        gs.globals.fullmoon = 0;
        gs.characters[cn].kindred = 0;
        gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
        cn
    }

    fn set_spellpower(gs: &mut GameState, cn: usize, per_attrib: u16) {
        for a in 0..5 {
            gs.characters[cn].attrib[a][0] = per_attrib;
        }
    }

    #[test]
    fn spell_light_scales_with_power_and_caps_at_250() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            assert!(spell_light(gs, cn, cn, 10));
            let in_ = active_spell_item(gs, cn, SK_LIGHT).expect("light spell");
            assert_eq!(gs.items[in_].light[1], 40);

            assert!(spell_light(gs, cn, cn, 100));
            let in_ = active_spell_item(gs, cn, SK_LIGHT).expect("light spell");
            assert_eq!(gs.items[in_].light[1], 250);
            assert_eq!(gs.items[in_].active, (TICKS * 60 * 30) as u32);
        });
    }

    #[test]
    fn spell_light_can_target_another_character() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            place_attacker(gs, cn, 2, 1, 0);

            assert!(spell_light(gs, cn, 2, 10));

            assert!(active_spell_item(gs, 2, SK_LIGHT).is_some());
            assert!(active_spell_item(gs, cn, SK_LIGHT).is_none());
        });
    }

    #[test]
    fn spell_protect_enhance_and_bless_cap_power_at_target_spellpower() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            set_spellpower(gs, cn, 4);

            spell_protect(gs, cn, cn, 100);
            spell_enhance(gs, cn, cn, 100);
            spell_bless(gs, cn, cn, 100);

            let protect = active_spell_item(gs, cn, SK_PROTECT).expect("protect");
            assert_eq!(gs.items[protect].power, 20);
            assert_eq!(gs.items[protect].armor[1], 20 / 4 + 4);

            let enhance = active_spell_item(gs, cn, SK_ENHANCE).expect("enhance");
            assert_eq!(gs.items[enhance].power, 20);
            assert_eq!(gs.items[enhance].weapon[1], 20 / 4 + 4);

            let bless = active_spell_item(gs, cn, SK_BLESS).expect("bless");
            assert_eq!(gs.items[bless].power, 20);
            assert!(gs.items[bless].attrib.iter().all(|a| a[1] == 20 / 5 + 3));
        });
    }

    #[test]
    fn spell_protect_uses_full_power_below_the_cap() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            set_spellpower(gs, cn, 100);

            spell_protect(gs, cn, cn, 40);

            let protect = active_spell_item(gs, cn, SK_PROTECT).expect("protect");
            assert_eq!(gs.items[protect].power, 40);
            assert_eq!(gs.items[protect].armor[1], 14);
            assert_eq!(gs.items[protect].active, (TICKS * 60 * 10) as u32);
        });
    }

    #[test]
    fn spell_mshield_lasts_legacy_wall_time_with_legacy_strength() {
        with_test_gs(|gs| {
            let cn = caster(gs);

            assert!(spell_mshield(gs, cn, cn, 40));

            let in_ = active_spell_item(gs, cn, SK_MSHIELD).expect("magic shield");
            // 40 * 256 legacy ticks at 18 TPS ≈ 569 s; same wall time at 36 TPS.
            assert_eq!(gs.items[in_].active, 20480);
            assert_eq!(gs.items[in_].armor[1], 11);
            assert_eq!(gs.items[in_].power, 40);
        });
    }

    #[test]
    fn spell_heal_restores_hp_up_to_maximum() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].hp[5] = 100;
            gs.characters[cn].a_hp = 0;

            spell_heal(
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                &mut gs.outbox,
                cn,
                cn,
                10,
            );
            assert_eq!(gs.characters[cn].a_hp, 25_000);

            spell_heal(
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                &mut gs.outbox,
                cn,
                cn,
                100,
            );
            assert_eq!(gs.characters[cn].a_hp, 100_000);
        });
    }

    #[test]
    fn spell_heal_on_others_applies_caster_race_modifier() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].kindred = KIN_TEMPLAR as i32;
            place_attacker(gs, cn, 2, 1, 0);
            gs.characters[2].hp[5] = 1000;
            gs.characters[2].a_hp = 0;

            spell_heal(
                &mut gs.characters,
                &mut gs.effects,
                &gs.globals,
                &mut gs.outbox,
                cn,
                2,
                10,
            );

            assert_eq!(gs.characters[2].a_hp, 22_500);
        });
    }

    #[test]
    fn skill_wimp_toggles_guardian_angel_and_costs_endurance() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].skill[SK_WIMPY][5] = 30;
            gs.characters[cn].a_end = 25_000;

            skill_wimp(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            let in_ = active_spell_item(gs, cn, SK_WIMPY).expect("guardian angel");
            assert_eq!(gs.items[in_].power, 30);
            assert_ne!(gs.items[in_].flags & ItemFlags::IF_PERMSPELL.bits(), 0);
            assert_eq!(gs.characters[cn].a_end, 5_000);

            skill_wimp(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert!(active_spell_item(gs, cn, SK_WIMPY).is_none());
            assert_eq!(gs.characters[cn].a_end, 5_000);

            // Too exhausted to recast.
            skill_wimp(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                &mut gs.outbox,
                cn,
            );
            assert!(active_spell_item(gs, cn, SK_WIMPY).is_none());
            assert_eq!(gs.characters[cn].a_end, 5_000);
        });
    }

    #[test]
    fn skill_light_is_rate_limited_for_players() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].skill[SK_LIGHT][5] = 20;
            gs.characters[cn].a_mana = 10_000;
            gs.characters[cn].data[71] = MAXSAY;

            skill_light(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 10_000);
            assert!(active_spell_item(gs, cn, SK_LIGHT).is_none());
        });
    }

    #[test]
    fn skill_light_costs_mana_and_exhausts() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].skill[SK_LIGHT][5] = 20;
            gs.characters[cn].a_mana = 10_000;
            gs.characters[cn].data[71] = 0;

            skill_light(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 5_000);
            assert!(active_spell_item(gs, cn, SK_LIGHT).is_some());
            assert!(is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));
        });
    }

    #[test]
    fn skill_protect_does_nothing_without_the_skill() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].skill[SK_PROTECT][5] = 0;
            gs.characters[cn].a_mana = 100_000;

            skill_protect(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 100_000);
            assert!(active_spell_item(gs, cn, SK_PROTECT).is_none());
        });
    }

    #[test]
    fn friendly_buffs_on_npc_targets_are_redirected_to_the_caster() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            set_spellpower(gs, cn, 100);
            place_attacker(gs, cn, 2, 1, 0);
            gs.characters[cn].skill_target1 = 2;
            gs.characters[cn].skill[SK_PROTECT][5] = 40;
            gs.characters[cn].a_mana = 100_000;

            skill_protect(gs, cn);

            assert!(active_spell_item(gs, cn, SK_PROTECT).is_some());
            assert!(active_spell_item(gs, 2, SK_PROTECT).is_none());
            assert_eq!(gs.characters[cn].a_mana, 85_000);
            assert!(is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));
        });
    }

    #[test]
    fn skill_bless_and_heal_charge_their_mana_costs() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            set_spellpower(gs, cn, 100);
            gs.characters[cn].skill_target1 = 0;
            gs.characters[cn].skill[SK_BLESS][5] = 40;
            gs.characters[cn].skill[SK_HEAL][5] = 10;
            gs.characters[cn].hp[5] = 500;
            gs.characters[cn].a_hp = 0;
            gs.characters[cn].a_mana = 100_000;

            skill_bless(gs, cn);
            assert_eq!(gs.characters[cn].a_mana, 65_000);
            assert!(active_spell_item(gs, cn, SK_BLESS).is_some());

            // Still exhausted from Bless, so Heal is refused.
            skill_heal(gs, cn);
            assert_eq!(gs.characters[cn].a_mana, 65_000);
            assert_eq!(gs.characters[cn].a_hp, 0);

            assert!(remove_active_spell_temp(
                &mut gs.items,
                &mut gs.characters,
                cn,
                core::skills::SK_BLAST as u16
            ));

            skill_heal(gs, cn);
            assert_eq!(gs.characters[cn].a_mana, 40_000);
            assert_eq!(gs.characters[cn].a_hp, 25_000);
        });
    }

    #[test]
    fn skill_mshield_is_refused_while_exhausted() {
        with_test_gs(|gs| {
            let cn = caster(gs);
            gs.characters[cn].skill[SK_MSHIELD][5] = 40;
            gs.characters[cn].a_mana = 100_000;
            add_exhaust(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                10,
            );

            skill_mshield(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 100_000);
            assert!(active_spell_item(gs, cn, SK_MSHIELD).is_none());
        });
    }
}
