use super::common::{
    add_exhaust, add_spell, chance_base, effective_resist, focus_roll_passes, is_exhausted,
    spell_immunity, spell_race_mod, spellcost,
};
use super::resolve_offensive_target;
use crate::chlog;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::state::combat::{may_aoe_attack, remember_pvp};
use crate::state::logging::{char_play_sound, do_character_log};
use crate::state::visibility::do_char_can_see;
use core::constants::{CharacterFlags, ItemFlags, NT_DIDHIT, NT_GOTHIT, TICKS};
use core::skills::{SK_CURSE, SK_IMMUN, SK_RESIST, SK_SENSE};
use core::string_operations::c_string_to_str;
use core::types::FontColor;

/// Applies the Curse spell to a target character.
///
/// # Arguments
///
/// * `gs` - Active game state used to create the curse item and emit combat feedback.
/// * `cn` - Caster character index.
/// * `co` - Target character index.
/// * `power` - Base curse power before immunity and race modifiers.
///
/// # Returns
///
/// * `true` when Curse was applied, or `false` when the target is immune, item creation fails, or attachment is neutralized.
///
/// # Panics
///
/// * Panics if `cn`, `co`, or the created spell item index is invalid.
pub fn spell_curse(gs: &mut GameState, cn: usize, co: usize, power: i32) -> bool {
    let flags = gs.characters[co].flags;
    if (flags & CharacterFlags::Immortal.bits()) != 0 {
        return false;
    }

    let in_opt = God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 1);
    if in_opt.is_none() {
        log::error!("god_create_item failed in spell_curse");
        return false;
    }
    let in_idx = in_opt.unwrap();

    let mut power = power;
    power = spell_immunity(power, i32::from(gs.characters[co].skill[SK_IMMUN][5]));
    power = spell_race_mod(&gs.globals, power, gs.characters[cn].kindred);

    {
        let mut name_bytes = [0u8; 40];
        let name = b"Curse";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        gs.items[in_idx].name = name_bytes;
        gs.items[in_idx].flags |= ItemFlags::IF_SPELL.bits();
        for n in 0..5 {
            gs.items[in_idx].attrib[n][1] = -((power / 3) as i16);
        }
        gs.items[in_idx].sprite[1] = 89;
        gs.items[in_idx].duration = (TICKS * 60 * 2) as u32;
        gs.items[in_idx].active = (TICKS * 60 * 2) as u32;
        gs.items[in_idx].temp = SK_CURSE as u16;
        gs.items[in_idx].power = power as u32;
    }

    if add_spell(&gs.map, &mut gs.items, &mut gs.characters, co, in_idx) == 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!(
                "Magical interference neutralised the {}'s effect.\n",
                gs.items[in_idx].get_name().to_owned()
            ),
        );
        return false;
    }

    let sense = gs.characters[co].skill[SK_SENSE][5];
    if (i32::from(sense) + 10) > power {
        let reference = gs.characters[cn].reference;
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            co,
            FontColor::Green,
            &format!("{} cast curse on you.\n", c_string_to_str(&reference)),
        );
    } else {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            co,
            FontColor::Green,
            "You have been cursed.\n",
        );
    }

    let name = gs.characters[co].get_name().to_owned();
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!("{} was cursed.\n", name),
    );

    // Match C: don't generate spell-attack notifications when the target is ignoring spells.
    if (gs.characters[co].flags & CharacterFlags::SpellIgnore.bits()) == 0 {
        gs.do_notify_character(co as u32, i32::from(NT_GOTHIT), cn as i32, 0, 0, 0);
    }
    gs.do_notify_character(cn as u32, i32::from(NT_DIDHIT), co as i32, 0, 0, 0);

    let sound = gs.characters[cn].sound;
    char_play_sound(&mut gs.outbox, co, i32::from(sound) + 7, -150, 0);
    char_play_sound(&mut gs.outbox, cn, i32::from(sound) + 1, -150, 0);
    chlog!(
        cn,
        "Cast Curse on {}",
        gs.characters[co].get_name().to_owned()
    );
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

/// Handles direct player/NPC use of the Curse skill, including area expansion.
///
/// # Arguments
///
/// * `gs` - Active game state used for target validation, combat checks, and spell application.
/// * `cn` - Caster character index.
///
/// # Panics
///
/// * Panics if `cn`, the selected target index, or an area target index is invalid.
pub fn skill_curse(gs: &mut GameState, cn: usize) {
    let co = resolve_offensive_target(
        &gs.map,
        &gs.items,
        &gs.characters,
        &gs.globals,
        &mut gs.see_map,
        &mut gs.vis,
        cn,
    );

    if cn == co {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            "You cannot curse yourself.\n",
        );
        return;
    }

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
            core::types::FontColor::Red,
            "You cannot see your target.\n",
        );
        return;
    }

    remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, co);
    if is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn) {
        return;
    }

    if !crate::state::combat::may_attack_msg(&gs.map, &gs.characters, &mut gs.outbox, cn, co, true)
    {
        chlog!(
            cn,
            "Prevented from attacking {}",
            gs.characters[co].get_name().to_owned()
        );
        return;
    }

    if spellcost(&mut gs.characters, &mut gs.outbox, cn, 15) != 0 {
        return;
    }

    // A lost focus still costs mana but must not exhaust, so the caster can retry immediately.
    if cast_curse_effect(gs, cn, co, SK_CURSE, true) {
        add_exhaust(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            cn,
            core::constants::TICKS * 4,
        );
    }
}

/// Rolls the resist/sense chance and applies Curse (with AoE splash) to `co`
/// using the caster's selected source skill level.
///
/// Shared by the direct Curse cast (`skill_curse`, after its mana/cooldown
/// gate) and the Seyan'Du Free Curse rune proc (no gate). Does not check
/// exhaustion, mana cost, or `may_attack_msg` — callers must do so first.
///
/// # Arguments
///
/// * `gs` - Active game state used for the resist roll, item creation, and effects.
/// * `cn` - Caster character index.
/// * `co` - Primary target character index.
/// * `source_skill` - Skill row that supplies Curse power and area scaling.
/// * `announce_focus_loss` - Whether a failed roll tells the caster they lost
///   focus. Passive procs pass `false` since the caster never attempted a cast.
///
/// # Returns
///
/// * `true` when the caster kept focus and the curse was cast, `false` when focus was lost.
pub fn cast_curse_effect(
    gs: &mut GameState,
    cn: usize,
    co: usize,
    source_skill: usize,
    announce_focus_loss: bool,
) -> bool {
    let source_power = gs.characters[cn].skill[source_skill][5];
    let skill = i32::from(source_power);
    let resist = effective_resist(
        &gs.talent_runtime,
        cn,
        i32::from(gs.characters[co].skill[SK_RESIST][5]),
    );
    let kept_focus = if announce_focus_loss {
        chance_base(&gs.characters, &mut gs.outbox, cn, skill, 10, resist) == 0
    } else {
        focus_roll_passes(&gs.characters, cn, skill, 10, resist)
    };
    if !kept_focus {
        if cn != co && gs.characters[co].skill[SK_SENSE][5] > (source_power + 5) {
            let reference = gs.characters[cn].reference;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                core::types::FontColor::Green,
                &format!(
                    "{} tried to cast curse on you but failed.\n",
                    c_string_to_str(&reference)
                ),
            );
            if gs.characters[co].flags & CharacterFlags::SpellIgnore.bits() == 0 {
                gs.do_notify_character(
                    co as u32,
                    i32::from(core::constants::NT_GOTMISS),
                    cn as i32,
                    0,
                    0,
                    0,
                );
            }
        }
        return false;
    }

    apply_curse_effect_after_focus(gs, cn, co, source_skill)
}

/// Applies Curse to the primary target and eligible area targets after the
/// caster has passed the focus check.
///
/// # Arguments
///
/// * `gs` - Active game state used for spell creation and area targeting.
/// * `cn` - Caster character index.
/// * `co` - Primary target character index.
/// * `source_skill` - Skill row that supplies Curse power and area scaling.
///
/// # Returns
///
/// * `false` when the primary target is immortal (focus lost), otherwise `true`.
pub(super) fn apply_curse_effect_after_focus(
    gs: &mut GameState,
    cn: usize,
    co: usize,
    source_skill: usize,
) -> bool {
    let source_power = gs.characters[cn].skill[source_skill][5];

    if (gs.characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            "You lost your focus.\n",
        );
        return false;
    }

    spell_curse(gs, cn, co, i32::from(source_power));

    let co_orig = co;
    let curse_base = i32::from(gs.characters[cn].skill[source_skill][0]);
    let curse_power = i32::from(source_power);
    let aoe_base = if (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0 {
        curse_base
    } else {
        1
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
        if maybe_co == cn || maybe_co == co_orig {
            continue;
        }
        if use_legacy_cross && gs.characters[maybe_co].attack_cn as usize != cn {
            continue;
        }
        if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, maybe_co) {
            continue;
        }
        if curse_power + helpers::random_mod_i32(20)
            > effective_resist(
                &gs.talent_runtime,
                cn,
                i32::from(gs.characters[maybe_co].skill[SK_RESIST][5]),
            ) + helpers::random_mod_i32(20)
            && spell_curse(gs, cn, maybe_co, curse_power)
        {
            remember_pvp(&gs.map, &mut gs.characters, &gs.globals, cn, maybe_co);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::skill::tests::{active_spell_item, caster_and_target};
    use crate::test_helpers::{attach_test_socket, logged_text, with_test_gs};

    #[test]
    fn spell_curse_lowers_every_attribute_by_a_third_of_power() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);

            assert!(spell_curse(gs, cn, co, 30));

            let in_ = active_spell_item(gs, co, SK_CURSE).expect("curse");
            assert!(gs.items[in_].attrib.iter().all(|a| a[1] == -10));
            assert_eq!(gs.items[in_].power, 30);
            assert_eq!(gs.items[in_].active, (TICKS * 60 * 2) as u32);
        });
    }

    #[test]
    fn spell_curse_power_is_reduced_by_target_immunity() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[co].skill[SK_IMMUN][5] = 20;

            assert!(spell_curse(gs, cn, co, 30));

            let in_ = active_spell_item(gs, co, SK_CURSE).expect("curse");
            assert_eq!(gs.items[in_].power, 20);
            assert!(gs.items[in_].attrib.iter().all(|a| a[1] == -6));
        });
    }

    #[test]
    fn spell_curse_skips_immortal_targets() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[co].flags |= CharacterFlags::Immortal.bits();

            assert!(!spell_curse(gs, cn, co, 30));
            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
        });
    }

    #[test]
    fn skill_curse_refuses_to_target_the_caster() {
        with_test_gs(|gs| {
            let (cn, _co) = caster_and_target(gs);
            gs.characters[cn].skill_target1 = cn as u16;
            gs.characters[cn].skill[SK_CURSE][5] = 50;
            gs.characters[cn].a_mana = 100_000;

            skill_curse(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 100_000);
            assert!(active_spell_item(gs, cn, SK_CURSE).is_none());
        });
    }

    #[test]
    fn skill_curse_is_refused_while_exhausted() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CURSE][5] = 50;
            gs.characters[cn].a_mana = 100_000;
            add_exhaust(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                10,
            );

            skill_curse(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 100_000);
            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
        });
    }

    #[test]
    fn skill_curse_spends_mana_on_a_lost_focus_without_exhausting() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CURSE][5] = 10;
            gs.characters[co].skill[SK_RESIST][5] = 100;
            gs.characters[cn].a_mana = 100_000;

            skill_curse(gs, cn);

            assert_eq!(gs.characters[cn].a_mana, 85_000);
            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
            assert!(!is_exhausted(&gs.items, &gs.characters, &mut gs.outbox, cn));
        });
    }

    #[test]
    fn cast_curse_effect_fails_against_overwhelming_resistance() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CURSE][5] = 10;
            gs.characters[co].skill[SK_RESIST][5] = 100;

            for _ in 0..20 {
                cast_curse_effect(gs, cn, co, SK_CURSE, true);
            }

            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
        });
    }

    #[test]
    fn quiet_cast_curse_effect_hides_lost_focus_from_the_caster() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            let nr = gs.characters[cn].player as usize;
            attach_test_socket(gs, nr);
            gs.characters[cn].skill[SK_CURSE][5] = 10;
            gs.characters[co].skill[SK_RESIST][5] = 100;

            assert!(!cast_curse_effect(gs, cn, co, SK_CURSE, false));
            assert!(!logged_text(gs, nr).contains("focus"));

            assert!(!cast_curse_effect(gs, cn, co, SK_CURSE, true));
            assert!(logged_text(gs, nr).contains("You lost your focus!"));
        });
    }

    #[test]
    fn apply_curse_effect_after_focus_curses_the_primary_target() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CURSE][0] = 10;
            gs.characters[cn].skill[SK_CURSE][5] = 30;

            apply_curse_effect_after_focus(gs, cn, co, SK_CURSE);

            assert!(active_spell_item(gs, co, SK_CURSE).is_some());
            assert!(active_spell_item(gs, cn, SK_CURSE).is_none());
        });
    }

    #[test]
    fn apply_curse_effect_after_focus_spares_immortal_targets() {
        with_test_gs(|gs| {
            let (cn, co) = caster_and_target(gs);
            gs.characters[cn].skill[SK_CURSE][0] = 10;
            gs.characters[cn].skill[SK_CURSE][5] = 30;
            gs.characters[co].flags |= CharacterFlags::Immortal.bits();

            apply_curse_effect_after_focus(gs, cn, co, SK_CURSE);

            assert!(active_spell_item(gs, co, SK_CURSE).is_none());
        });
    }
}
