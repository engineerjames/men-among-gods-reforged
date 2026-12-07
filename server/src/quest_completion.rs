//! Hand-authored table of quests that count toward the Journal's "Quests
//! Completable" checklist.
//!
//! Deliberately **not** an auto-scanning catalog (see
//! `docs/server/DESIGN.md` history / repo memory `quest-catalog.md` for why
//! the old dynamic quest-catalog system was removed). Each entry is matched
//! against the *giving* NPC's template number (`Character.temp`) at the
//! generic "quest-requested item" turn-in acceptance point in
//! `server::driver::npc::npc_give`. When a match is found, the corresponding
//! bit is set in the completing player's `Character::future3[1]` bitset (bit
//! index = `QuestDef::id`, up to 32 quests).
//!
//! Two more per-quest bitsets (same bit index) let the client's helper window
//! walk each quest chain step by step:
//!
//! * [`QUEST_STARTED_IDX`] - the quest NPC greeted the player with its request
//!   ([`record_quest_started`]).
//! * [`QUEST_ITEM_OBTAINED_IDX`] - the player has held the NPC's required item
//!   at least once; sticky, never cleared ([`record_quest_items_obtained`]).
//! * [`QUEST_SUBITEM_OBTAINED_IDX`] - sticky bits for ingredients of a started
//!   quest (bit index = [`QuestSubItem::bit`], see [`QUEST_SUBITEMS`]).
//!
//! All of these are sent to the client in `SetCompletionData`.

use core::constants::CharacterFlags;
use core::ranks::{Rank, points2rank};

use crate::game_state::GameState;

/// `Character::future3` index of the "quest started" bitset.
pub const QUEST_STARTED_IDX: usize = 7;
/// `Character::future3` index of the sticky "quest item obtained" bitset.
pub const QUEST_ITEM_OBTAINED_IDX: usize = 8;
/// `Character::future3` index of the sticky "quest sub-item obtained" bitset.
pub const QUEST_SUBITEM_OBTAINED_IDX: usize = 9;

/// An ingredient tracked for a quest's helper-window subtasks.
pub struct QuestSubItem {
    /// Bit index (0..32) in `future3[QUEST_SUBITEM_OBTAINED_IDX]`. Must be
    /// unique and stable: the client's `quests.rs` references it by hand.
    pub bit: u8,
    /// `QuestDef::id` that must be started before a pickup counts, so
    /// ingredients gathered long before the quest aren't shown as collected.
    pub quest_id: u8,
    /// Item template that sets the bit when it enters the player's slots.
    pub item_temp: u16,
}

/// Quest ingredients tracked as subtasks. Leave existing `bit`s untouched.
pub const QUEST_SUBITEMS: &[QuestSubItem] = &[
    // Curse (Gordon): the three flowers brewed into a Potion of Life.
    QuestSubItem {
        bit: 0,
        quest_id: 10,
        item_temp: core::constants::IT_YELLOW_FLOWER as u16,
    },
    QuestSubItem {
        bit: 1,
        quest_id: 10,
        item_temp: core::constants::IT_GREEN_FLOWER as u16,
    },
    QuestSubItem {
        bit: 2,
        quest_id: 10,
        item_temp: core::constants::IT_BLUE_FLOWER as u16,
    },
    // Sense Magic (Manfred): pick-axe -> mined silver + small ruby -> silver
    // ring -> Silver Small Ruby Ring.
    QuestSubItem {
        bit: 3,
        quest_id: 11,
        item_temp: 458, // Pick-Axe
    },
    QuestSubItem {
        bit: 4,
        quest_id: 11,
        item_temp: 361, // Piece of Silver
    },
    QuestSubItem {
        bit: 5,
        quest_id: 11,
        item_temp: 339, // Small Ruby
    },
    QuestSubItem {
        bit: 6,
        quest_id: 11,
        item_temp: 338, // Silver Ring
    },
    // Bless (Cirrus): a lock pick for the door guarding the Ruby Amulet.
    QuestSubItem {
        bit: 7,
        quest_id: 7,
        item_temp: 93, // Lock pick
    },
];

/// A single hand-authored quest definition.
pub struct QuestDef {
    /// Bit index (0..32) set in `Character::future3[1]` when this quest is
    /// completed. Must be unique and stable (the client's Journal markdown
    /// checklist references these ids by hand, so don't renumber existing
    /// entries).
    pub id: u8,
    /// Template number (`Character.temp`) of the NPC that accepts the
    /// quest-completing item turn-in, or `None` for quests completed by a
    /// player action instead (see [`record_self_buffed`],
    /// [`record_points_spent`], [`record_location_visited`]).
    pub npc_temp: Option<u16>,
    /// Human-readable label shown on the client's Journal quest checklist.
    #[allow(dead_code)]
    pub label: &'static str,
}

/// Hand-authored quest catalog. Add new entries as more quests are wired up;
/// leave existing `id`s untouched since the client markdown references them.
pub const QUEST_DEFS: &[QuestDef] = &[
    QuestDef {
        id: 0,
        npc_temp: Some(518),
        label: "Black Candle (Cityguard)",
    },
    // Skill turn-in quests (NPC `data[49]` is the required item, `data[50]`
    // is the taught skill). Identified by scanning `world_seed.wsnap` for
    // character templates with `data[49] != 0` and `data[50] != 0`.
    QuestDef {
        id: 1,
        npc_temp: Some(25),
        label: "Barter (Jamil)",
    },
    QuestDef {
        id: 2,
        npc_temp: Some(28),
        label: "Enhance Weapon (Sirjan)",
    },
    QuestDef {
        id: 3,
        npc_temp: Some(50),
        label: "Recall (Inga)",
    },
    QuestDef {
        id: 4,
        npc_temp: Some(64),
        label: "Repair (Jefferson)",
    },
    QuestDef {
        id: 5,
        npc_temp: Some(90),
        label: "Stun (Ingrid)",
    },
    QuestDef {
        id: 6,
        npc_temp: Some(91),
        label: "Lock (Steven)",
    },
    QuestDef {
        id: 7,
        npc_temp: Some(107),
        label: "Bless (Cirrus)",
    },
    QuestDef {
        id: 8,
        npc_temp: Some(108),
        label: "Identify (Nasir)",
    },
    QuestDef {
        id: 9,
        npc_temp: Some(109),
        label: "Resist (Serena)",
    },
    QuestDef {
        id: 10,
        npc_temp: Some(111),
        label: "Curse (Gordon)",
    },
    QuestDef {
        id: 11,
        npc_temp: Some(342),
        label: "Sense (Manfred)",
    },
    QuestDef {
        id: 12,
        npc_temp: Some(343),
        label: "Rest (Leopold)",
    },
    QuestDef {
        id: 13,
        npc_temp: Some(363),
        label: "Heal (Gunther)",
    },
    QuestDef {
        id: 14,
        npc_temp: None,
        label: "Light and Protect",
    },
    QuestDef {
        id: 15,
        npc_temp: None,
        label: "Spend Experience",
    },
    // Exploration quests, completed by walking near a spot (see
    // [`EXPLORE_QUESTS`]).
    QuestDef {
        id: 16,
        npc_temp: None,
        label: "Strange Forest",
    },
    QuestDef {
        id: 17,
        npc_temp: None,
        label: "Clan House (Gorn)",
    },
    QuestDef {
        id: 18,
        npc_temp: None,
        label: "Clan House (Kwai)",
    },
];

/// A quest completed by walking near a location rather than an NPC turn-in.
pub struct ExploreQuest {
    /// `QuestDef::id` set in `future3[1]` on completion.
    pub id: u8,
    /// Target world tile X; mirrors the client `quests.rs` step coordinate.
    pub x: i16,
    /// Target world tile Y; mirrors the client `quests.rs` step coordinate.
    pub y: i16,
    /// Mirrors the client chain's `min_rank`: the player has the quest once
    /// their rank is at most one below it.
    pub min_rank: Rank,
    /// Experience granted once on completion.
    pub exp: i32,
}

/// Max tile distance (per axis) from an [`ExploreQuest`] target that counts.
pub const EXPLORE_RADIUS: i16 = 3;

/// Exploration quests checked on every player step.
pub const EXPLORE_QUESTS: &[ExploreQuest] = &[
    ExploreQuest {
        id: 16,
        x: 485,
        y: 401,
        min_rank: Rank::Sergeant,
        exp: 3000,
    },
    ExploreQuest {
        id: 17,
        x: 500,
        y: 572,
        min_rank: Rank::Corporal,
        exp: 1500,
    },
    ExploreQuest {
        id: 18,
        x: 507,
        y: 423,
        min_rank: Rank::Sergeant,
        exp: 3000,
    },
];

/// Looks up the quest definition (if any) whose giving NPC template matches
/// `npc_temp`.
///
/// # Arguments
/// * `npc_temp` - Template number of the NPC that just accepted a
///   quest-completing item turn-in.
///
/// # Returns
/// * `Some(&QuestDef)` when `npc_temp` matches a known quest, otherwise
///   `None`.
pub fn find_by_npc_temp(npc_temp: u16) -> Option<&'static QuestDef> {
    QUEST_DEFS.iter().find(|q| q.npc_temp == Some(npc_temp))
}

/// Sets quest bit `id` in `future3[slot]` of character `cn` and resends the
/// completion snapshot when the bit was newly set.
///
/// # Arguments
///
/// * `gs` - Active game state.
/// * `cn` - Player character index.
/// * `slot` - `future3` index of the bitset to update.
/// * `id` - Quest bit index (`QuestDef::id`).
fn set_quest_bit(gs: &mut GameState, cn: usize, slot: usize, id: u8) {
    let bit = 1i32 << id;
    if gs.characters[cn].future3[slot] & bit == 0 {
        gs.characters[cn].future3[slot] |= bit;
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
/// The required item is read from the giving NPC's template (`data[49]`), so
/// it is not duplicated in [`QUEST_DEFS`].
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
        let Some(giver) = quest
            .npc_temp
            .and_then(|temp| gs.character_templates.get(usize::from(temp)))
        else {
            continue;
        };
        let wanted = giver.data[49];
        if wanted > 0 && item_temps.iter().any(|&t| i32::from(t) == wanted) {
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
        set_quest_bit(gs, cn, 1, 14);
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
        set_quest_bit(gs, cn, 1, 15);
    }
}

/// Completes every [`EXPLORE_QUESTS`] entry player `cn` has (tutorial left,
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
    for quest in EXPLORE_QUESTS {
        if done & (1 << quest.id) != 0
            || quest.min_rank.index() > max_rank
            || (x - quest.x).abs() > EXPLORE_RADIUS
            || (y - quest.y).abs() > EXPLORE_RADIUS
        {
            continue;
        }
        set_quest_bit(gs, cn, 1, quest.id);
        if let Some(def) = QUEST_DEFS.iter().find(|d| d.id == quest.id) {
            gs.do_character_log(
                cn,
                core::types::FontColor::Green,
                &format!("Quest complete: {}.\n", def.label),
            );
        }
        gs.do_give_exp(cn, quest.exp, 0, -1);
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
        gs.character_templates[usize::from(JAMIL_TEMP)].data[49] = i32::from(AMULET_TEMP);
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
    fn subitem_bits_are_unique_and_reference_known_quests() {
        let mut bits: Vec<u8> = QUEST_SUBITEMS.iter().map(|s| s.bit).collect();
        bits.sort_unstable();
        bits.dedup();
        assert_eq!(bits.len(), QUEST_SUBITEMS.len());
        assert!(bits.iter().all(|&b| b < 32));
        assert!(
            QUEST_SUBITEMS
                .iter()
                .all(|s| QUEST_DEFS.iter().any(|q| q.id == s.quest_id))
        );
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
    fn ids_are_unique() {
        let mut ids: Vec<u8> = QUEST_DEFS.iter().map(|q| q.id).collect();
        ids.sort_unstable();
        let mut deduped = ids.clone();
        deduped.dedup();
        assert_eq!(ids, deduped, "duplicate quest ids found in QUEST_DEFS");
    }

    #[test]
    fn ids_fit_in_32_bit_bitset() {
        assert!(QUEST_DEFS.iter().all(|q| q.id < 32));
    }

    #[test]
    fn exploring_near_a_spot_completes_once_with_exp_when_rank_allows() {
        with_test_gs(|gs| {
            let player = 2;
            let forest = &EXPLORE_QUESTS[0];
            gs.characters[player].flags = CharacterFlags::Player.bits();
            gs.characters[player].x = forest.x + EXPLORE_RADIUS + 1;
            gs.characters[player].y = forest.y;
            let done = |gs: &GameState| gs.characters[player].future3[1] & (1 << forest.id) != 0;

            // Too far away.
            gs.characters[player].points_tot = 4900; // Corporal
            record_location_visited(gs, player);
            assert!(!done(gs));

            // Close enough, but Private is more than one rank below Sergeant.
            gs.characters[player].x = forest.x + EXPLORE_RADIUS;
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
    fn explore_quests_reference_action_quest_defs() {
        assert!(EXPLORE_QUESTS.iter().all(|e| {
            QUEST_DEFS
                .iter()
                .any(|q| q.id == e.id && q.npc_temp.is_none())
        }));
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
