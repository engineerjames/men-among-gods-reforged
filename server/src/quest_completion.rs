//! Record Journal progress using the shared catalog. Completion lives in
//! `Character.future3[1]`; three sticky masks track intermediate objectives.
//! All four masks are sent to the client in `SetCompletionData`.

use crate::state::logging::do_character_log;
use core::constants::CharacterFlags;
pub use core::quests::find_by_npc_temp;
use core::quests::{LIGHT_AND_PROTECT, QUEST_DEFS, QUEST_SUBITEMS, SPEND_EXPERIENCE};
use core::ranks::points2rank;

use crate::game_state::GameState;

/// `Character::future3` index of the "quest started" bitset.
pub const QUEST_STARTED_IDX: usize = 7;
/// `Character::future3` index of the sticky "quest item obtained" bitset.
pub const QUEST_ITEM_OBTAINED_IDX: usize = 8;
/// `Character::future3` index of the sticky "quest sub-item obtained" bitset.
pub const QUEST_SUBITEM_OBTAINED_IDX: usize = 9;

/// Maximum tile distance per axis that counts as visiting an exploration target.
pub const EXPLORE_RADIUS: i16 = 3;

/// Sets quest bit `id` in `future3[slot]` of character `cn` and resends the
/// completion snapshot when the bit was newly set.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Player character index.
/// * `slot` - `future3` index of the bitset to update.
/// * `id` - Quest bit index (`QuestDef::id`).
pub(crate) fn set_quest_bit(gs: &mut GameState, cn: usize, slot: usize, id: u8) {
    let bit = 1i32 << id;
    if gs.characters[cn].future3[slot] & bit == 0 {
        gs.characters[cn].future3[slot] |= bit;
        gs.characters[cn].set_do_update_flags();
        crate::player::commands::resend_completion_data_for_character(gs, cn);
    }
}

/// Records that quest NPC `npc` greeted player `co` with its request, then
/// counts the items `co` already holds (e.g. a pick-axe bought earlier) as
/// obtained, since they will never newly enter their slots.
///
/// No-op unless `co` is a player and `npc`'s template is a known quest giver.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `npc` - NPC character index that spoke the greeting.
/// * `co` - Character index that was greeted.
pub fn record_quest_started(gs: &mut GameState, npc: usize, co: usize) {
    if gs.characters[co].flags & CharacterFlags::Player.bits() == 0 {
        return;
    }
    if let Some(quest) = find_by_npc_temp(gs.characters[npc].temp) {
        set_quest_bit(gs, co, QUEST_STARTED_IDX, quest.id);
        let ch = &gs.characters[co];
        let held: Vec<u16> = ch
            .item
            .iter()
            .chain(&ch.worn)
            .chain(std::iter::once(&ch.citem))
            .filter(|&&it| it != 0 && it & 0x8000_0000 == 0)
            .filter_map(|&it| gs.items.get(it as usize).map(|item| item.temp))
            .collect();
        record_quest_items_obtained(gs, co, &held);
    }
}

/// Records that player `cn` now holds items with the given templates, setting
/// the sticky "item obtained" bit of every quest whose giving NPC wants one,
/// and the sub-item bit of every [`QUEST_SUBITEMS`] ingredient whose quest
/// has been started.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Player character index.
/// * `item_temps` - Templates of items that just entered the player's slots.
pub fn record_quest_items_obtained(gs: &mut GameState, cn: usize, item_temps: &[u16]) {
    if gs.characters[cn].flags & CharacterFlags::Player.bits() == 0 {
        return;
    }
    for quest in QUEST_DEFS {
        if quest
            .turn_in
            .is_some_and(|turn| item_temps.contains(&turn.item))
        {
            set_quest_bit(gs, cn, QUEST_ITEM_OBTAINED_IDX, quest.id);
        }
    }
    let started = gs.characters[cn].future3[QUEST_STARTED_IDX];
    for sub in QUEST_SUBITEMS {
        if started & (1 << sub.quest_id) != 0 && item_temps.contains(&sub.item_temp) {
            set_quest_bit(gs, cn, QUEST_SUBITEM_OBTAINED_IDX, sub.bit);
        }
    }
}

/// Completes the "Light and Protect" quest (id 14) for player `cn` once Light
/// and Protect are both among their active spells. Call after `cn` buffs
/// themselves.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index that just cast Light or Protect on themselves.
pub fn record_self_buffed(gs: &mut GameState, cn: usize) {
    let ch = &gs.characters[cn];
    if ch.flags & CharacterFlags::Player.bits() == 0 {
        return;
    }
    let has_spell = |skill: usize| {
        ch.spell
            .iter()
            .any(|&item| item != 0 && gs.items[item as usize].temp == skill as u16)
    };
    if has_spell(core::skills::SK_LIGHT) && has_spell(core::skills::SK_PROTECT) {
        set_quest_bit(gs, cn, 1, LIGHT_AND_PROTECT);
    }
}

/// Completes the "Spend Experience" quest (id 15) for player `cn`.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index that just spent experience points.
pub fn record_points_spent(gs: &mut GameState, cn: usize) {
    if gs.characters[cn].flags & CharacterFlags::Player.bits() != 0 {
        set_quest_bit(gs, cn, 1, SPEND_EXPERIENCE);
    }
}

/// Completes every exploration quest player `cn` has (tutorial left,
/// rank at most one below `min_rank`) and is within [`EXPLORE_RADIUS`] of,
/// granting its experience once. Call after `cn` arrives on a tile.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Character index that just moved.
pub fn record_location_visited(gs: &mut GameState, cn: usize) {
    let ch = &gs.characters[cn];
    if ch.flags & CharacterFlags::Player.bits() == 0
        || crate::driver::special::zoetje_tutorial_step_for_client(ch)
            != core::server_commands::TUTORIAL_STEP_LEFT
    {
        return;
    }
    let max_rank = points2rank(ch.points_tot.max(0) as u32) as usize + 1;
    let (x, y, done) = (ch.x, ch.y, ch.future3[1]);
    for quest in QUEST_DEFS {
        let Some(exp) = quest.explore_exp else {
            continue;
        };
        let target = &quest.chain.steps[0];
        if done & (1 << quest.id) != 0
            || quest.chain.min_rank.index() > max_rank
            || (x - target.x as i16).abs() > EXPLORE_RADIUS
            || (y - target.y as i16).abs() > EXPLORE_RADIUS
        {
            continue;
        }
        set_quest_bit(gs, cn, 1, quest.id);
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Quest complete: {}.\n", quest.chain.name),
        );
        gs.do_give_exp(cn, exp, 0, -1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::with_test_gs;

    const JAMIL_TEMP: u16 = 25;
    const AMULET_TEMP: u16 = 105;
    const JAMIL_QUEST_ID: u8 = 1;

    fn setup(gs: &mut GameState) -> (usize, usize) {
        let (npc, player) = (1, 2);
        gs.characters[npc].temp = JAMIL_TEMP;
        gs.characters[player].flags = CharacterFlags::Player.bits();
        (npc, player)
    }

    #[test]
    fn greeting_from_quest_npc_marks_quest_started_for_players_only() {
        with_test_gs(|gs| {
            let (npc, player) = setup(gs);
            record_quest_started(gs, npc, player);
            assert_eq!(
                gs.characters[player].future3[QUEST_STARTED_IDX],
                1 << JAMIL_QUEST_ID
            );

            // NPC listeners and non-quest NPCs record nothing.
            let other_npc = 3;
            record_quest_started(gs, npc, other_npc);
            assert_eq!(gs.characters[other_npc].future3[QUEST_STARTED_IDX], 0);
            gs.characters[npc].temp = 0xFFFF;
            gs.characters[player].future3[QUEST_STARTED_IDX] = 0;
            record_quest_started(gs, npc, player);
            assert_eq!(gs.characters[player].future3[QUEST_STARTED_IDX], 0);
        });
    }

    #[test]
    fn holding_required_item_marks_item_obtained() {
        with_test_gs(|gs| {
            let (_, player) = setup(gs);
            record_quest_items_obtained(gs, player, &[7, 8]);
            assert_eq!(gs.characters[player].future3[QUEST_ITEM_OBTAINED_IDX], 0);

            record_quest_items_obtained(gs, player, &[7, AMULET_TEMP]);
            assert_eq!(
                gs.characters[player].future3[QUEST_ITEM_OBTAINED_IDX],
                1 << JAMIL_QUEST_ID
            );
        });
    }

    #[test]
    fn quest_ingredient_counts_only_after_its_quest_started() {
        with_test_gs(|gs| {
            let player = 2;
            gs.characters[player].flags = CharacterFlags::Player.bits();
            let yellow = core::constants::IT_YELLOW_FLOWER as u16;

            record_quest_items_obtained(gs, player, &[yellow]);
            assert_eq!(gs.characters[player].future3[QUEST_SUBITEM_OBTAINED_IDX], 0);

            gs.characters[player].future3[QUEST_STARTED_IDX] = 1 << 10;
            record_quest_items_obtained(gs, player, &[yellow]);
            assert_eq!(gs.characters[player].future3[QUEST_SUBITEM_OBTAINED_IDX], 1);
        });
    }

    #[test]
    fn greeting_counts_items_already_held_toward_the_quest() {
        with_test_gs(|gs| {
            let (npc, player) = setup(gs);
            gs.items[10].temp = AMULET_TEMP;
            gs.characters[player].worn[core::constants::WN_NECK] = 10;
            gs.characters[player].citem = 0x8000_0000 | 50; // money, not an item

            record_quest_started(gs, npc, player);
            assert_eq!(
                gs.characters[player].future3[QUEST_ITEM_OBTAINED_IDX],
                1 << JAMIL_QUEST_ID
            );
        });
    }

    #[test]
    fn finds_known_npc_temp() {
        let quest = find_by_npc_temp(518).expect("expected a quest for temp 518");
        assert_eq!(quest.id, 0);

        let quest = find_by_npc_temp(107).expect("expected a quest for temp 107");
        assert_eq!(quest.id, 7);
    }

    #[test]
    fn unknown_npc_temp_returns_none() {
        assert!(find_by_npc_temp(0xFFFF).is_none());
    }

    #[test]
    fn exploring_near_a_spot_completes_once_with_exp_when_rank_allows() {
        with_test_gs(|gs| {
            let player = 2;
            let forest = QUEST_DEFS.iter().find(|quest| quest.id == 16).unwrap();
            let target = &forest.chain.steps[0];
            gs.characters[player].flags = CharacterFlags::Player.bits();
            gs.characters[player].x = target.x as i16 + EXPLORE_RADIUS + 1;
            gs.characters[player].y = target.y as i16;
            let done = |gs: &GameState| gs.characters[player].future3[1] & (1 << forest.id) != 0;

            // Too far away.
            gs.characters[player].points_tot = 4900; // Corporal
            record_location_visited(gs, player);
            assert!(!done(gs));

            // Close enough, but Private is more than one rank below Sergeant.
            gs.characters[player].x = target.x as i16 + EXPLORE_RADIUS;
            gs.characters[player].points_tot = 0;
            record_location_visited(gs, player);
            assert!(!done(gs));

            gs.characters[player].points_tot = 4900;
            record_location_visited(gs, player);
            assert!(done(gs));
            let rewarded = gs.characters[player].points_tot;
            assert!(rewarded > 4900);

            // Revisiting doesn't pay again.
            record_location_visited(gs, player);
            assert_eq!(gs.characters[player].points_tot, rewarded);
        });
    }

    #[test]
    fn self_buff_quest_needs_both_light_and_protect_active() {
        with_test_gs(|gs| {
            let player = 2;
            gs.characters[player].flags = CharacterFlags::Player.bits();
            let done = |gs: &GameState| gs.characters[player].future3[1] & (1 << 14) != 0;

            gs.items[10].temp = core::skills::SK_LIGHT as u16;
            gs.characters[player].spell[0] = 10;
            record_self_buffed(gs, player);
            assert!(!done(gs));

            gs.items[11].temp = core::skills::SK_PROTECT as u16;
            gs.characters[player].spell[3] = 11;
            record_self_buffed(gs, player);
            assert!(done(gs));
        });
    }
}
