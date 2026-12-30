use std::ops::RangeInclusive;

use crate::area;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::populate;
use core::constants::{
    CharacterFlags, DX_RIGHT, IT_DRIVER_PENTAGRAM, ITEM_ACTIVE_PERMANENT, LEGACY_TICKS, MAXCHARS,
    MAXITEM, SERVER_MAPX, TICKS, USE_ACTIVE, USE_EMPTY,
};
use core::string_operations::write_ascii_into_fixed;
use core::types::FontColor;

/// Item `data` indices storing the three guard characters spawned by a pentagram.
const GUARD_SLOTS: RangeInclusive<usize> = 1..=3;

/// Maximum number of active pentagrams that contribute to a player's bonus pool.
const TOP_PENTAGRAM_COUNT: usize = 5;

/// Computes the per-pentagram experience reward for a pentagram value.
fn pentagram_exp(value: u32) -> u32 {
    value.saturating_mul(value) / 7 + 1
}

/// Computes the extra solve bonus awarded to the character who finishes the quest.
fn solved_pentagram_bonus(value: u32) -> u32 {
    value.saturating_mul(value).saturating_mul(3) / 7 + 1
}

/// Returns the maximum rank index allowed to activate a pentagram with `enemy_level` (`data[9]`).
fn max_rank_for_pentagram(enemy_level: u32) -> u32 {
    let offset = match enemy_level {
        0..=4 => 5,
        5..=6 => 6,
        7..=8 => 7,
        9..=10 => 8,
        _ => 9,
    };
    enemy_level.saturating_add(offset)
}

/// Selects a guard character template ID for a pentagram's `enemy_level` (`data[9]`).
fn enemy_template_for_level(enemy_level: u32) -> usize {
    let tmp = match enemy_level {
        10 => helpers::random_mod(2) + 9,
        11 => helpers::random_mod(2) + 11,
        17 => helpers::random_mod(2) + 17,
        18 => helpers::random_mod(2) + 18,
        21..=23 => enemy_level + 1,
        // [enemy_level - 1, enemy_level + 1]: e.g. 7 -> Master, First and Sergeant Major Grolm.
        _ => enemy_level
            .saturating_add(helpers::random_mod(3))
            .saturating_sub(1),
    };

    if tmp >= 22 {
        1094 + (tmp - 22).min(3) as usize
    } else if tmp > 17 {
        538 + (tmp - 17).min(4) as usize
    } else {
        364 + tmp as usize
    }
}

/// Returns whether guard `slot` on pentagram `item_idx` is empty, invalid, unlinked, or dead.
fn guard_slot_needs_spawn(gs: &GameState, item_idx: usize, slot: usize) -> bool {
    let co = gs.items[item_idx].data[slot] as usize;
    co == 0
        || co >= gs.characters.len()
        || gs.characters[co].used == USE_EMPTY
        || gs.characters[co].data[0] != item_idx as i32
        || (gs.characters[co].flags & CharacterFlags::Body.bits()) != 0
}

/// Respawns up to `max_spawns` missing or dead guards for pentagram `item_idx`.
fn respawn_missing_guards(gs: &mut GameState, item_idx: usize, max_spawns: usize) {
    let mut attempts = 0;
    for slot in GUARD_SLOTS {
        if guard_slot_needs_spawn(gs, item_idx, slot) {
            gs.items[item_idx].data[slot] = spawn_penta_enemy(gs, item_idx).unwrap_or(0) as u32;
            attempts += 1;
            if attempts >= max_spawns {
                break;
            }
        }
    }
}

/// Strengthens a newly spawned pentagram guard ("Strong ...") and grants it a soulstone.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index of the spawned guard to boost.
/// * `divi` - Divisor controlling the maximum random stat boost (`base / divi`).
fn boost_char(gs: &mut GameState, cn: usize, divi: usize) {
    let divi = divi as u32;
    if divi == 0 {
        return;
    }

    let ch = &mut gs.characters[cn];
    for stat in ch.attrib.iter_mut().chain(ch.skill.iter_mut()) {
        let base = u32::from(stat[0]);
        if base > divi {
            let boost = helpers::random_mod(base / divi) as u16;
            stat[0] = stat[0].saturating_add(boost);
        }
    }

    let new_name = format!("Strong {}", ch.get_name());
    write_ascii_into_fixed(&mut ch.name, &new_name);
    ch.reference = ch.name;

    let points_tot = ch.points_tot.max(0) as u32;
    let exp = points_tot / 10 + helpers::random_mod(points_tot / 20 + 1);
    gs.do_make_soulstone(cn, exp as i32);
}

/// Spawns and places a guard enemy for pentagram `item_idx`.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `item_idx` - Item index of the pentagram spawning a guard.
///
/// # Returns
///
/// * `Some(cn)` when a guard was created and placed near the pentagram, otherwise `None`.
fn spawn_penta_enemy(gs: &mut GameState, item_idx: usize) -> Option<usize> {
    let template_id = enemy_template_for_level(gs.items[item_idx].data[9]);
    let cn = populate::pop_create_char(gs, template_id, false)?;

    let (x, y) = (gs.items[item_idx].x, gs.items[item_idx].y);

    let ch = &mut gs.characters[cn];
    ch.flags &= !CharacterFlags::Respawn.bits();
    ch.data[0] = item_idx as i32;
    ch.data[29] = i32::from(x) + i32::from(y) * SERVER_MAPX;
    ch.data[60] = TICKS * 60 * 2;
    ch.data[73] = 8;
    ch.dir = DX_RIGHT;

    // Randomly boost character (1 in 25 chance)
    if helpers::random_mod(25) == 0 {
        boost_char(gs, cn, 5);
    }

    if !God::drop_char_fuzzy(gs, cn, x as usize, y as usize) {
        God::destroy_items(gs, cn);
        gs.characters[cn].used = USE_EMPTY;
        return None;
    }

    Some(cn)
}

/// Completes the pentagram quest, pays out pending experience, puts all pentagrams on cooldown,
/// and computes the target count for the next solve.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index of the player who activated the solving pentagram.
/// * `item_idx` - Item index of the solving pentagram.
fn solved_pentagram(gs: &mut GameState, cn: usize, item_idx: usize) {
    let bonus = solved_pentagram_bonus(gs.items[item_idx].data[0]);

    gs.characters[cn].data[18] += bonus as i32;
    gs.characters[cn].future3[0] = gs.characters[cn].future3[0].saturating_add(1);

    crate::player::commands::resend_completion_data_for_character(gs, cn);

    gs.do_character_log(
        cn,
        FontColor::Red,
        &format!(
            "You solved the pentagram quest. Congratulations! You will get {} bonus experience points.\n",
            bonus
        ),
    );

    log::info!("Character {} solved pentagram quest", cn);

    let cn_name = gs.characters[cn].get_name().to_owned();
    let mut characters_in_pents: usize = 0;
    let char_limit = gs.characters.len().min(MAXCHARS);

    // Notify all players and award pending exp
    for n in 1..char_limit {
        let used = gs.characters[n].used;
        if used == USE_EMPTY {
            continue;
        }
        let flags = gs.characters[n].flags;
        if (flags & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits())) == 0 {
            continue;
        }

        if used == USE_ACTIVE && n != cn {
            gs.do_character_log(
                n,
                FontColor::Red,
                &format!("{} solved the pentagram quest!\n", cn_name),
            );
        }

        let pending_bonus = gs.characters[n].data[18];
        if pending_bonus != 0 {
            gs.do_give_exp(n, pending_bonus, 0, -1);
            gs.characters[n].data[18] = 0;
        }

        if area::is_in_pentagram_quest(gs, n) {
            characters_in_pents += 1;
        }
    }

    // Put all pentagrams on a finite post-solve cooldown matching legacy
    // `TICKS * (10 + RANDOM(20))` (item_tick_expire decays at LEGACY_TICKS/sec).
    let item_limit = gs.items.len().min(MAXITEM);
    for n in 1..item_limit {
        if gs.items[n].used == USE_EMPTY || gs.items[n].driver != IT_DRIVER_PENTAGRAM {
            continue;
        }
        if gs.items[n].active == 0
            && gs.items[n].light[0] != gs.items[n].light[1]
            && gs.items[n].x > 0
        {
            gs.do_add_light(
                i32::from(gs.items[n].x),
                i32::from(gs.items[n].y),
                i32::from(gs.items[n].light[1]) - i32::from(gs.items[n].light[0]),
            );
        }
        let cooldown = LEGACY_TICKS as u32 * (10 + helpers::random_mod(20));
        gs.items[n].duration = cooldown;
        gs.items[n].active = cooldown;
    }

    gs.penta_needed = (characters_in_pents * 5 + helpers::random_mod_usize(6)).max(5);

    log::info!(
        "Pentagram quest solved. Characters in pents: {}, new penta_needed: {}",
        characters_in_pents,
        gs.penta_needed
    );
}

/// Handles the legacy `use_pentagram` item-use hook (driver 33).
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index using the pentagram, or `0` when called by `item_tick_expire` on cooldown expiry.
/// * `item_idx` - Item index of the pentagram.
///
/// # Returns
///
/// * `true` when the pentagram should be activated by `use_driver` (`active = duration`), otherwise `false`.
///
/// # Panics
///
/// * Panics if `cn` or `item_idx` is outside the corresponding game-state collection.
pub fn use_pentagram(gs: &mut GameState, cn: usize, item_idx: usize) -> bool {
    if gs.items[item_idx].active != 0 {
        if cn != 0 {
            gs.do_character_log(cn, FontColor::Red, "This pentagram is already active.\n");
        } else {
            respawn_missing_guards(gs, item_idx, 3);
        }
        return false;
    }

    if cn == 0 {
        return false;
    }

    let char_rank = core::ranks::points2rank(gs.characters[cn].points_tot.max(0) as u32);
    let max_rank = max_rank_for_pentagram(gs.items[item_idx].data[9]);
    if char_rank > max_rank {
        gs.do_character_log(
            cn,
            FontColor::Red,
            &format!(
                "You cannot use this pentagram. It is reserved for rank '{}' and below.\n",
                core::ranks::rank_name_by_index(max_rank as usize)
            ),
        );
        return false;
    }

    // Mark as owned by `cn` and permanently active (until `solved_pentagram` resets it).
    let activated_value = gs.items[item_idx].data[0];
    gs.items[item_idx].data[8] = cn as u32;
    gs.items[item_idx].duration = ITEM_ACTIVE_PERMANENT;

    let exp_points = pentagram_exp(activated_value);
    gs.do_character_log(
        cn,
        FontColor::Yellow,
        &format!(
            "You activated the pentagram with the value {}. It is worth {} experience point{}.\n",
            activated_value,
            exp_points,
            if exp_points == 1 { "" } else { "s" }
        ),
    );

    // Count total and player-activated pentagrams, tracking this player's top 5 values.
    // Pentagrams with `0 < active < ITEM_ACTIVE_PERMANENT` are in post-solve cooldown and excluded.
    let mut tot = 0usize;
    let mut act = 0usize;
    let mut top_values = [0u32; TOP_PENTAGRAM_COUNT];
    let item_limit = gs.items.len().min(MAXITEM);

    for n in 1..item_limit {
        let item = &gs.items[n];
        if item.used == USE_EMPTY || item.driver != IT_DRIVER_PENTAGRAM {
            continue;
        }
        tot += 1;
        if n != item_idx && item.active != ITEM_ACTIVE_PERMANENT {
            continue;
        }
        act += 1;
        if item.data[8] as usize != cn {
            continue;
        }

        let val = item.data[0];
        if let Some(pos) = top_values.iter().position(|&cur| val > cur) {
            top_values.copy_within(pos..(TOP_PENTAGRAM_COUNT - 1), pos + 1);
            top_values[pos] = val;
        }
    }

    if top_values[0] != 0 {
        gs.do_character_log(cn, FontColor::Yellow, "You're holding:\n");
    }

    let mut exp = 0u32;
    for &val in &top_values {
        if val != 0 {
            let points = pentagram_exp(val);
            gs.do_character_log(
                cn,
                FontColor::Yellow,
                &format!(
                    "Pentagram {:3}, worth {:5} point{}.\n",
                    val,
                    points,
                    if points == 1 { "" } else { "s" }
                ),
            );
            exp = exp.saturating_add(points);
        }
    }

    gs.characters[cn].data[18] = exp as i32;

    gs.do_character_log(
        cn,
        FontColor::Yellow,
        &format!(
            "Your pentagrammas are worth a total of {} experience points. Note that only the highest 5 pentagrammas count towards your experience bonus.\n",
            exp
        ),
    );
    gs.do_character_log(
        cn,
        FontColor::Yellow,
        &format!(
            "There are {} pentagrammas total, of which {} are active.\n",
            tot, act
        ),
    );

    log::info!(
        "Character {} activated pentagram {} ({} of {} needed)",
        cn,
        activated_value,
        act,
        gs.penta_needed
    );

    if act >= gs.penta_needed {
        solved_pentagram(gs, cn, item_idx);
        return false;
    }

    respawn_missing_guards(gs, item_idx, 3);
    true
}

/// Handles the legacy `pentagram` periodic tick hook (driver 33).
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `item_idx` - Item index of the pentagram being ticked.
///
/// # Panics
///
/// * Panics if `item_idx` is outside `gs.items`.
pub fn pentagram(gs: &mut GameState, item_idx: usize) {
    if gs.items[item_idx].active != 0 {
        return;
    }

    if helpers::random_mod_i32(18) != 0 {
        return;
    }

    respawn_missing_guards(gs, item_idx, 1);
}

// =============================================================================
// Blood Pentagram (driver 49)
// =============================================================================

/// Handles the legacy `use_blook_penta` item-use hook (driver 49).
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index using the blood pentagram.
/// * `item_idx` - Item index of the blood pentagram.
///
/// # Returns
///
/// * `true` when handled by a player character, otherwise `false`.
///
/// # Panics
///
/// * Panics if `item_idx` is outside `gs.items`.
pub fn use_blood_pentagram(gs: &mut GameState, cn: usize, item_idx: usize) -> bool {
    if cn == 0 {
        return false;
    }

    gs.do_character_log(
        cn,
        FontColor::Yellow,
        "You try to wipe off the blood, but it seems to be coming back slowly.\n",
    );

    let item = &mut gs.items[item_idx];
    item.data[0] = 1;
    item.sprite[0] = (item.data[1] as i16).wrapping_add(item.data[0] as i16);

    true
}

/// Handles the legacy `expire_blood_penta` expire hook (driver 49).
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `item_idx` - Item index of the blood pentagram.
///
/// # Panics
///
/// * Panics if `item_idx` is outside `gs.items`.
pub fn expire_blood_penta(gs: &mut GameState, item_idx: usize) {
    let item = &mut gs.items[item_idx];
    if item.data[0] != 0 {
        item.data[0] += 1;
        if item.data[0] > 7 {
            item.data[0] = 0;
        }
        item.sprite[0] = (item.data[1] as i16).wrapping_add(item.data[0] as i16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::{
        constants::{IT_DRIVER_SOULSTONE, IT_GENERIC_SOULSTONE},
        ranks::RANK_THRESHOLDS,
        string_operations::c_string_to_str,
    };

    /// Seed the item template slot needed by `God::create_item`.
    fn seed_item_template(gs: &mut GameState, template_id: usize) {
        gs.item_templates[template_id] = core::types::Item::default();
        gs.item_templates[template_id].used = USE_ACTIVE;
        write_ascii_into_fixed(
            &mut gs.item_templates[template_id].name,
            &format!("template {template_id}"),
        );
        write_ascii_into_fixed(
            &mut gs.item_templates[template_id].reference,
            &format!("template {template_id}"),
        );
    }

    /// Seed a character template slot so `pop_create_char` succeeds.
    fn seed_char_template(gs: &mut GameState, template_id: usize) {
        gs.character_templates[template_id] = core::types::Character::default();
        gs.character_templates[template_id].used = USE_ACTIVE;
        gs.character_templates[template_id].flags = CharacterFlags::Respawn.bits();
        write_ascii_into_fixed(
            &mut gs.character_templates[template_id].name,
            &format!("Guard {template_id}"),
        );
        write_ascii_into_fixed(
            &mut gs.character_templates[template_id].reference,
            &format!("Guard {template_id}"),
        );
    }

    /// Mark a runtime item as a pentagram driver item.
    fn seed_pentagram(gs: &mut GameState, item_idx: usize, value: u32) {
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].driver = IT_DRIVER_PENTAGRAM;
        gs.items[item_idx].data[0] = value;
        gs.items[item_idx].x = 20 + item_idx as u16;
        gs.items[item_idx].y = 20;
    }

    #[test]
    fn boost_char_prefixes_name_saturates_stats_and_creates_soulstone() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_item_template(gs, IT_GENERIC_SOULSTONE);
            gs.characters[cn].points_tot = 0;
            for attr in &mut gs.characters[cn].attrib {
                attr[0] = u16::MAX;
            }
            for skill in &mut gs.characters[cn].skill {
                skill[0] = u16::MAX;
            }

            boost_char(gs, cn, 1);

            assert_eq!(c_string_to_str(&gs.characters[cn].name), "Strong Tester");
            assert!(
                gs.characters[cn]
                    .attrib
                    .iter()
                    .all(|attr| attr[0] == u16::MAX)
            );
            assert!(
                gs.characters[cn]
                    .skill
                    .iter()
                    .all(|skill| skill[0] == u16::MAX)
            );
            let soulstone = gs.characters[cn].item[0] as usize;
            assert_ne!(soulstone, 0);
            assert_eq!(gs.items[soulstone].used, USE_ACTIVE);
            assert_eq!(gs.items[soulstone].driver, IT_DRIVER_SOULSTONE);
            assert_eq!(gs.items[soulstone].data[0], 0);
            assert_eq!(gs.items[soulstone].data[1], 0);
        });
    }

    #[test]
    fn boost_char_ignores_zero_divisor_and_does_not_leak_soulstone_when_full() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_item_template(gs, IT_GENERIC_SOULSTONE);
            gs.characters[cn].attrib[0][0] = 20;

            // Zero divisor returns safely without panicking or mutating name.
            boost_char(gs, cn, 0);
            assert_eq!(c_string_to_str(&gs.characters[cn].name), "Tester");

            // Fill all 40 backpack slots so give_character_item fails.
            gs.characters[cn].item = [1; 40];
            gs.characters[cn].points_tot = -500;
            boost_char(gs, cn, 5);

            // No item slot should have been leaked as USE_ACTIVE.
            assert!(gs.items.iter().skip(1).all(|it| it.used == USE_EMPTY));
        });
    }

    #[test]
    fn solved_pentagram_awards_bonus_sets_legacy_cooldown_and_clamps_penta_needed() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_pentagram(gs, 1, 7);
            seed_pentagram(gs, 2, 3);
            gs.items[2].light = [0, 3];

            solved_pentagram(gs, cn, 1);

            assert_eq!(gs.characters[cn].points_tot, 22);
            assert_eq!(gs.characters[cn].points, 22);
            assert_eq!(gs.characters[cn].data[18], 0);
            assert_eq!(gs.characters[cn].future3[0], 1);

            let min_cooldown = LEGACY_TICKS as u32 * 10;
            let max_cooldown = LEGACY_TICKS as u32 * 29;
            for idx in [1, 2] {
                assert!((min_cooldown..=max_cooldown).contains(&gs.items[idx].active));
                assert_eq!(gs.items[idx].duration, gs.items[idx].active);
            }

            // Repeated solves with 0 players in pentagram areas must always clamp penta_needed >= 5.
            for _ in 0..32 {
                solved_pentagram(gs, cn, 1);
                assert!(
                    gs.penta_needed >= 5,
                    "penta_needed should be clamped to at least 5, got {}",
                    gs.penta_needed
                );
            }
        });
    }

    #[test]
    fn use_pentagram_active_item_returns_false_without_changing_owner() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_pentagram(gs, 1, 5);
            gs.items[1].active = 1;
            gs.items[1].data[8] = 0;

            assert!(!use_pentagram(gs, cn, 1));

            assert_eq!(gs.items[1].data[8], 0);
            assert_eq!(gs.characters[cn].data[18], 0);
        });
    }

    #[test]
    fn use_pentagram_enforces_rank_restriction() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_pentagram(gs, 1, 10);
            gs.items[1].data[9] = 0; // max rank = 5
            gs.penta_needed = 10;

            // Rank 6 exceeds cap of 5 -> rejected.
            gs.characters[cn].points_tot = RANK_THRESHOLDS[6] as i32;
            assert!(!use_pentagram(gs, cn, 1));
            assert_eq!(gs.items[1].duration, 0);
            assert_eq!(gs.items[1].data[8], 0);

            // Rank 5 is allowed.
            gs.characters[cn].points_tot = RANK_THRESHOLDS[5] as i32;
            assert!(use_pentagram(gs, cn, 1));
            assert_eq!(gs.items[1].duration, ITEM_ACTIVE_PERMANENT);
            assert_eq!(gs.items[1].data[8], cn as u32);
        });
    }

    #[test]
    fn use_pentagram_counts_only_permanent_active_and_keeps_top_five_values() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.penta_needed = 20;

            // 5 already permanently-active pentagrams owned by `cn` with values 10, 20, 30, 40, 50.
            for (idx, value) in [(1, 10), (2, 20), (3, 30), (4, 40), (5, 50)] {
                seed_pentagram(gs, idx, value);
                gs.items[idx].active = ITEM_ACTIVE_PERMANENT;
                gs.items[idx].data[8] = cn as u32;
            }

            // A cooling-down pentagram (finite active) with a huge value must be ignored.
            seed_pentagram(gs, 6, 999);
            gs.items[6].active = 100;
            gs.items[6].data[8] = cn as u32;

            // Activate a 6th pentagram with value 35 -> replaces 10 in top 5: {50, 40, 35, 30, 20}.
            seed_pentagram(gs, 7, 35);
            assert!(use_pentagram(gs, cn, 7));

            let expected_exp = [50, 40, 35, 30, 20]
                .into_iter()
                .map(pentagram_exp)
                .sum::<u32>() as i32;
            assert_eq!(gs.characters[cn].data[18], expected_exp);
            assert_eq!(gs.items[7].duration, ITEM_ACTIVE_PERMANENT);
        });
    }

    #[test]
    fn use_pentagram_triggers_solve_when_threshold_reached() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.penta_needed = 2;

            seed_pentagram(gs, 1, 7);
            gs.items[1].active = ITEM_ACTIVE_PERMANENT;
            gs.items[1].data[8] = cn as u32;

            seed_pentagram(gs, 2, 14);
            // Activation hits act == 2 == penta_needed -> solved_pentagram runs and returns false.
            assert!(!use_pentagram(gs, cn, 2));

            let expected_total = pentagram_exp(7) + pentagram_exp(14) + solved_pentagram_bonus(14);
            assert_eq!(gs.characters[cn].points_tot, expected_total as i32);
            assert_eq!(gs.characters[cn].data[18], 0);
            assert_eq!(gs.characters[cn].future3[0], 1);
            assert_ne!(gs.items[1].active, ITEM_ACTIVE_PERMANENT);
            assert_ne!(gs.items[2].active, ITEM_ACTIVE_PERMANENT);
        });
    }

    #[test]
    fn use_pentagram_cooldown_expiry_respawns_all_missing_guards() {
        with_test_gs(|gs| {
            seed_char_template(gs, 1094);
            seed_pentagram(gs, 1, 5);
            gs.items[1].active = 1;
            gs.items[1].data[9] = 21; // deterministic template 1094
            gs.items[1].data[1] = 999_999; // out-of-bounds stale slot

            assert!(!use_pentagram(gs, 0, 1));

            for slot in GUARD_SLOTS {
                let guard_cn = gs.items[1].data[slot] as usize;
                assert_ne!(guard_cn, 0);
                assert_eq!(gs.characters[guard_cn].used, USE_ACTIVE);
                assert_eq!(gs.characters[guard_cn].data[0], 1);
                assert_eq!(
                    gs.characters[guard_cn].flags & CharacterFlags::Respawn.bits(),
                    0
                );
            }
        });
    }

    #[test]
    fn enemy_template_for_level_matches_legacy_ranges() {
        for _ in 0..32 {
            assert!((364..=365).contains(&enemy_template_for_level(0)));
            assert!((373..=374).contains(&enemy_template_for_level(10)));
            assert!((375..=376).contains(&enemy_template_for_level(11)));
            assert!([381, 539].contains(&enemy_template_for_level(17)));
            assert!((539..=540).contains(&enemy_template_for_level(18)));
            assert_eq!(enemy_template_for_level(21), 1094);
            assert_eq!(enemy_template_for_level(22), 1095);
            assert_eq!(enemy_template_for_level(23), 1096);
            assert_eq!(enemy_template_for_level(99), 1097);
        }
    }

    #[test]
    fn pentagram_active_item_does_not_spawn_enemies() {
        with_test_gs(|gs| {
            seed_pentagram(gs, 1, 5);
            gs.items[1].active = 1;

            pentagram(gs, 1);

            assert_eq!(&gs.items[1].data[1..4], &[0, 0, 0]);
            assert!(gs.characters.iter().all(|ch| ch.used == USE_EMPTY));
        });
    }

    #[test]
    fn respawn_missing_guards_respects_max_spawns_and_clears_stale_oob_slot() {
        with_test_gs(|gs| {
            seed_char_template(gs, 1094);
            seed_pentagram(gs, 1, 5);
            gs.items[1].data[9] = 21; // template 1094
            gs.items[1].data[1] = 999_999; // OOB slot

            respawn_missing_guards(gs, 1, 1);

            assert_ne!(gs.items[1].data[1], 0);
            assert_ne!(gs.items[1].data[1], 999_999);
            assert_eq!(gs.items[1].data[2], 0);
            assert_eq!(gs.items[1].data[3], 0);
        });
    }

    #[test]
    fn blood_pentagram_use_sets_blood_state_and_sprite() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.items[1] = core::types::Item::default();
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].data[1] = 40;
            gs.items[1].sprite[0] = 40;

            assert!(use_blood_pentagram(gs, cn, 1));

            assert_eq!(gs.items[1].data[0], 1);
            assert_eq!(gs.items[1].sprite[0], 41);
        });
    }

    #[test]
    fn expire_blood_penta_advances_and_wraps_sprite_offset() {
        with_test_gs(|gs| {
            gs.items[1] = core::types::Item::default();
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].data[0] = 6;
            gs.items[1].data[1] = 100;

            expire_blood_penta(gs, 1);
            assert_eq!(gs.items[1].data[0], 7);
            assert_eq!(gs.items[1].sprite[0], 107);

            expire_blood_penta(gs, 1);
            assert_eq!(gs.items[1].data[0], 0);
            assert_eq!(gs.items[1].sprite[0], 100);
        });
    }

    #[test]
    fn expire_blood_penta_ignores_clean_pentagram() {
        with_test_gs(|gs| {
            gs.items[1] = core::types::Item::default();
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].data[0] = 0;
            gs.items[1].data[1] = 100;
            gs.items[1].sprite[0] = 77;

            expire_blood_penta(gs, 1);

            assert_eq!(gs.items[1].data[0], 0);
            assert_eq!(gs.items[1].sprite[0], 77);
        });
    }
}
