use super::common::{add_skill_cooldown, add_spell, effective_resist, skill_on_cooldown};
use crate::aura::{self, AuraId};
use crate::chlog;
use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::state::combat::may_aoe_attack;
use crate::state::logging::do_character_log;
use core::constants::{CharacterFlags, ItemFlags, TICKS};
use core::skills::{SK_RESIST, SK_SOUL_REFLECTION, SK_SOUL_REFLECTION2};
use core::types::FontColor;

/// How long a routed NPC stays terrified, in ticks.
const SOUL_REFLECTION_FEAR_TICKS: i32 = TICKS * 10;

/// Attaches the Soul Reflection fear marker to `co`.
///
/// The marker's `data[0]` records the caster so the NPC driver knows whom to
/// flee from (see `driver::npc::npc_fear_source`).
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `cn` - Caster character index.
/// * `co` - NPC being terrified.
/// * `power` - Caster's Soul Reflection power.
///
/// # Returns
///
/// * `true` when the marker was attached, `false` if item creation failed or
///   the spell was neutralised (e.g. a no-magic tile).
fn attach_fear(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    co: usize,
    power: i32,
) -> bool {
    let Some(in_) = God::create_item(items, item_templates, characters, 1) else {
        log::error!("god_create_item failed in skill_soul_reflection");
        return false;
    };
    let item = &mut items[in_];
    let name = b"Terrified";
    item.name = [0; 40];
    item.name[..name.len()].copy_from_slice(name);
    item.flags |= ItemFlags::IF_SPELL.bits();
    item.sprite[1] = 91;
    item.duration = SOUL_REFLECTION_FEAR_TICKS as u32;
    item.active = SOUL_REFLECTION_FEAR_TICKS as u32;
    item.temp = SK_SOUL_REFLECTION2 as u16;
    item.power = power.max(0) as u32;
    item.data[0] = cn as u32;
    add_spell(map, items, characters, co, in_) != 0
}

/// Active hostile AoE: Soul Reflection. Terrifies nearby NPCs, causing them to
/// stop fighting and flee from the caster for [`SOUL_REFLECTION_FEAR_TICKS`].
/// Being hit does not break the fear. Has no effect on player characters.
///
/// # Arguments
///
/// * `gs` - Active game state used for endurance costs, nearby target lookup, and NPC fear state.
/// * `cn` - Caster character index.
pub fn skill_soul_reflection(gs: &mut GameState, cn: usize) {
    if skill_on_cooldown(
        &gs.items,
        &gs.characters,
        &mut gs.outbox,
        cn,
        SK_SOUL_REFLECTION as u16,
    ) {
        return;
    }
    if gs.characters[cn].a_end < 150 * 1000 {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Red,
            "You're too exhausted!\n",
        );
        return;
    }
    gs.characters[cn].a_end -= 150 * 1000;

    let power = i32::from(gs.characters[cn].skill[SK_SOUL_REFLECTION][5]);

    let caster_x = i32::from(gs.characters[cn].x);
    let caster_y = i32::from(gs.characters[cn].y);
    let xf = std::cmp::max(1, caster_x - 8);
    let yf = std::cmp::max(1, caster_y - 8);
    let xt = std::cmp::min(core::constants::SERVER_MAPX - 1, caster_x + 8);
    let yt = std::cmp::min(core::constants::SERVER_MAPY - 1, caster_y + 8);

    let mut routed = 0;
    // Inclusive bounds so the radius is 8 tiles in every direction.
    for x in xf..=xt {
        for y in yf..=yt {
            let m = (x + y * core::constants::SERVER_MAPX) as usize;
            let co = gs.map[m].ch as usize;
            if co == 0 || co == cn {
                continue;
            }
            // NPCs only; players are unaffected by this fear effect.
            if (gs.characters[co].flags & CharacterFlags::Player.bits()) != 0 {
                continue;
            }
            if (gs.characters[co].flags & CharacterFlags::Immortal.bits()) != 0 {
                continue;
            }
            if !may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, cn, co) {
                continue;
            }
            if power
                < effective_resist(
                    &gs.talent_runtime,
                    cn,
                    i32::from(gs.characters[co].skill[SK_RESIST][5]),
                )
            {
                continue;
            }
            if !attach_fear(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                cn,
                co,
                power,
            ) {
                continue;
            }

            // Keep the NPC awake for the whole fear window and discard any
            // pre-existing destination (patrol, help call) before fleeing.
            gs.characters[co].data[92] = gs.characters[co].data[92].max(TICKS * 60);
            gs.characters[co].goto_x = 0;
            gs.characters[co].goto_y = 0;
            crate::driver::npc_flee_from(&gs.map, &gs.items, &mut gs.characters, co, cn);
            routed += 1;
        }
    }

    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        cn,
        FontColor::Green,
        &format!(
            "Your presence unravels the courage of {} nearby foe(s).\n",
            routed
        ),
    );
    chlog!(cn, "Cast Soul Reflection ({} routed)", routed);

    EffectManager::fx_add_effect(&mut gs.effects, 7, 0, caster_x, caster_y, 0);

    add_skill_cooldown(
        &gs.map,
        &mut gs.items,
        &gs.item_templates,
        &mut gs.characters,
        cn,
        TICKS * 30,
        SK_SOUL_REFLECTION as u16,
        b"Soul Reflection Cooldown",
    );
}

/// Toggles the Curse Aura on or off.
///
/// When active, the caster periodically curses nearby enemies.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `aura_states` - Active aura state per character.
/// * `cn` - Character index toggling the aura.
pub fn skill_curse_aura(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    aura_states: &mut std::collections::HashMap<usize, crate::aura::AuraState>,
    cn: usize,
) {
    aura::logic::toggle_aura(
        characters,
        globals,
        outbox,
        aura_states,
        cn,
        AuraId::CurseAura,
        "You surround yourself with an aura of curses.\n",
        "You dismiss your aura of curses.\n",
    );
}

/// Toggles the War Banner aura on or off.
///
/// When active, the caster periodically improves the armor and weapon values
/// of nearby allies.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `aura_states` - Active aura state per character.
/// * `cn` - Character index toggling the aura.
pub fn skill_war_banner_aura(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    aura_states: &mut std::collections::HashMap<usize, crate::aura::AuraState>,
    cn: usize,
) {
    aura::logic::toggle_aura(
        characters,
        globals,
        outbox,
        aura_states,
        cn,
        AuraId::WarBannerAura,
        "You raise a war banner.\n",
        "You lower your war banner.\n",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aura::logic::has_aura;
    use crate::driver::skill::tests::{active_spell_item, place_attacker};
    use crate::driver::{npc_driver_high, npc_fear_source, npc_msg};
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{CharacterFlags as CF, NT_GOTHIT, NT_SEE, USE_ACTIVE, USE_EMPTY};

    /// Chebyshev distance between two characters.
    fn chebyshev(gs: &GameState, a: usize, b: usize) -> i32 {
        let (ca, cb) = (&gs.characters[a], &gs.characters[b]);
        i32::from((ca.x - cb.x).abs().max((ca.y - cb.y).abs()))
    }

    /// Asserts that `co` is terrified of `cn`, no longer attacking, and running
    /// toward a tile farther from `cn` than it currently stands.
    fn assert_fleeing(gs: &GameState, cn: usize, co: usize) {
        assert_eq!(npc_fear_source(&gs.characters[co], &gs.items), Some(cn));
        assert_eq!(gs.characters[co].attack_cn, 0);
        let (gx, gy) = (
            i32::from(gs.characters[co].goto_x),
            i32::from(gs.characters[co].goto_y),
        );
        assert_ne!(gx, 0, "terrified NPC should have a flee destination");
        let (sx, sy) = (
            i32::from(gs.characters[cn].x),
            i32::from(gs.characters[cn].y),
        );
        assert!((gx - sx).abs().max((gy - sy).abs()) > chebyshev(gs, cn, co));
    }

    #[test]
    fn skill_soul_reflection_routs_npc_but_spares_player() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            let other_player = 3;
            place_attacker(gs, cn, other_player, -1, 0);
            gs.characters[other_player].flags = CF::Player.bits();

            skill_soul_reflection(gs, cn);

            assert_fleeing(gs, cn, npc);
            assert!(active_spell_item(gs, npc, SK_SOUL_REFLECTION2).is_some());
            let fear = active_spell_item(gs, npc, SK_SOUL_REFLECTION2).unwrap();
            assert_eq!(gs.items[fear].active, SOUL_REFLECTION_FEAR_TICKS as u32);
            assert!(active_spell_item(gs, other_player, SK_SOUL_REFLECTION2).is_none());
            assert_eq!(gs.characters[other_player].attack_cn, cn as u16);
        });
    }

    /// Player with Soul Reflection 50 and an NPC attacker (index 2) next to them.
    fn reflector_with_npc(gs: &mut GameState) -> (usize, usize) {
        let (cn, _nr) = add_test_player(gs);
        gs.item_templates[1].used = USE_ACTIVE;
        gs.characters[cn].skill[SK_SOUL_REFLECTION][0] = 1;
        gs.characters[cn].skill[SK_SOUL_REFLECTION][5] = 50;
        gs.characters[cn].a_end = 400_000;
        gs.characters[cn].x = 50;
        gs.characters[cn].y = 50;
        gs.globals.ticker = 1000;
        place_attacker(gs, cn, 2, 1, 0);
        (cn, 2)
    }

    /// Regression: with fightback on, the caster's next swing used to make
    /// the NPC re-target immediately, ending the fear in under a second.
    #[test]
    fn terrified_npc_does_not_fight_back_when_hit() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            skill_soul_reflection(gs, cn);

            assert!(npc_msg(gs, npc, i32::from(NT_GOTHIT), cn as i32, 50, 0, 0));
            npc_driver_high(gs, npc);

            assert_fleeing(gs, cn, npc);
        });
    }

    /// Regression: with fightback off, seeing the caster (still on the NPC's
    /// enemy list) used to re-target it on the very next tick.
    #[test]
    fn terrified_npc_ignores_known_enemy_in_sight() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            gs.characters[npc].data[80] =
                cn as i32 | (crate::helpers::char_id(&gs.characters[cn]) << 16);
            skill_soul_reflection(gs, cn);

            assert!(npc_msg(gs, npc, i32::from(NT_SEE), cn as i32, 0, 0, 0));
            npc_driver_high(gs, npc);

            assert_fleeing(gs, cn, npc);
        });
    }

    #[test]
    fn terrified_npc_picks_a_new_flee_point_after_arriving() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            skill_soul_reflection(gs, cn);
            // Simulate arrival: drv_moveto clears goto_x once the NPC gets there.
            gs.characters[npc].goto_x = 0;
            gs.characters[npc].attack_cn = cn as u16;

            npc_driver_high(gs, npc);

            assert_fleeing(gs, cn, npc);
        });
    }

    #[test]
    fn npc_resumes_combat_once_fear_expires() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            skill_soul_reflection(gs, cn);
            let fear = active_spell_item(gs, npc, SK_SOUL_REFLECTION2).unwrap();
            let slot = gs.characters[npc]
                .spell
                .iter()
                .position(|&s| s as usize == fear)
                .unwrap();
            gs.characters[npc].spell[slot] = 0;
            gs.items[fear].used = USE_EMPTY;

            assert_eq!(npc_fear_source(&gs.characters[npc], &gs.items), None);
            gs.characters[npc].attack_cn = cn as u16;
            npc_driver_high(gs, npc);
            assert_eq!(gs.characters[npc].attack_cn, cn as u16);
        });
    }

    #[test]
    fn soul_reflection_requires_endurance() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            gs.characters[cn].a_end = 149_999;

            skill_soul_reflection(gs, cn);

            assert_eq!(gs.characters[cn].a_end, 149_999);
            assert_eq!(gs.characters[npc].attack_cn, cn as u16);
            assert!(active_spell_item(gs, cn, SK_SOUL_REFLECTION).is_none());
        });
    }

    #[test]
    fn soul_reflection_spends_endurance_and_blocks_recast() {
        with_test_gs(|gs| {
            let (cn, _npc) = reflector_with_npc(gs);

            skill_soul_reflection(gs, cn);
            assert_eq!(gs.characters[cn].a_end, 250_000);
            let cooldown =
                active_spell_item(gs, cn, SK_SOUL_REFLECTION).expect("cooldown should be added");
            assert_eq!(gs.items[cooldown].active, (TICKS * 30) as u32);

            skill_soul_reflection(gs, cn);
            assert_eq!(gs.characters[cn].a_end, 250_000);
        });
    }

    #[test]
    fn soul_reflection_spares_immortal_and_resistant_npcs() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            gs.characters[npc].flags |= CharacterFlags::Immortal.bits();
            let resistant = 3;
            place_attacker(gs, cn, resistant, 0, 1);
            gs.characters[resistant].skill[SK_RESIST][5] = 51;

            skill_soul_reflection(gs, cn);

            assert_eq!(npc_fear_source(&gs.characters[npc], &gs.items), None);
            assert_eq!(gs.characters[npc].attack_cn, cn as u16);
            assert_eq!(npc_fear_source(&gs.characters[resistant], &gs.items), None);
            assert_eq!(gs.characters[resistant].attack_cn, cn as u16);
        });
    }

    #[test]
    fn soul_reflection_routs_npcs_with_resist_equal_to_power() {
        with_test_gs(|gs| {
            let (cn, npc) = reflector_with_npc(gs);
            gs.characters[npc].skill[SK_RESIST][5] = 50;
            // A pre-existing destination toward the caster must be discarded.
            gs.characters[npc].goto_x = 45;
            gs.characters[npc].goto_y = 50;

            skill_soul_reflection(gs, cn);

            assert_fleeing(gs, cn, npc);
            assert_ne!(gs.characters[npc].goto_x, 45);
        });
    }

    #[test]
    fn curse_aura_toggles_on_and_off() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);

            skill_curse_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );
            assert!(has_aura(&gs.aura_states, cn, AuraId::CurseAura));

            skill_curse_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );
            assert!(!has_aura(&gs.aura_states, cn, AuraId::CurseAura));
        });
    }

    #[test]
    fn war_banner_aura_toggles_on_and_off() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);

            skill_war_banner_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );
            assert!(has_aura(&gs.aura_states, cn, AuraId::WarBannerAura));

            skill_war_banner_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );
            assert!(!has_aura(&gs.aura_states, cn, AuraId::WarBannerAura));
        });
    }

    #[test]
    fn switching_auras_replaces_the_active_one() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);

            skill_curse_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );
            skill_war_banner_aura(
                &gs.characters,
                &gs.globals,
                &mut gs.outbox,
                &mut gs.aura_states,
                cn,
            );

            assert!(has_aura(&gs.aura_states, cn, AuraId::WarBannerAura));
            assert!(!has_aura(&gs.aura_states, cn, AuraId::CurseAura));
        });
    }

    #[test]
    fn soul_reflection_reaches_eight_tiles_in_every_direction() {
        with_test_gs(|gs| {
            let (cn, _npc) = reflector_with_npc(gs);
            gs.characters[cn].x = 50;
            gs.characters[cn].y = 50;
            let edges = [(3, 8, 0), (4, 0, 8), (5, -8, 0), (6, 0, -8)];
            for (co, dx, dy) in edges {
                place_attacker(gs, cn, co, dx, dy);
            }
            let (outside_east, outside_south) = (7, 8);
            place_attacker(gs, cn, outside_east, 9, 0);
            place_attacker(gs, cn, outside_south, 0, 9);

            skill_soul_reflection(gs, cn);

            for (co, dx, dy) in edges {
                assert_eq!(gs.characters[co].attack_cn, 0, "offset ({dx}, {dy})");
            }
            assert_eq!(gs.characters[outside_east].attack_cn, cn as u16);
            assert_eq!(gs.characters[outside_south].attack_cn, cn as u16);
        });
    }
}
