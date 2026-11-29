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
    /// [`record_points_spent`]).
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

/// Records that quest NPC `npc` greeted player `co` with its request.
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
