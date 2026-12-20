//! Helper-window projection of the shared quest catalog.

use crate::player_state::CompletionSnapshot;
pub use mag_core::quests::SubTask;
use mag_core::quests::{QuestChain, REPEATABLE_QUESTS, RepeatableQuest, quest_chains};
#[cfg(test)]
pub use mag_core::quests::{QuestStep, StepDone};
use mag_core::ranks::{Rank, points2rank};
use mag_core::server_commands::TUTORIAL_STEP_LEFT;

/// One suggested objective with a single world coordinate of interest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestLogEntry {
    /// Name of the chain this objective comes from; stable as the chain
    /// advances, so it identifies the player's tracked objective.
    pub chain: &'static str,
    /// Short player-facing description of the objective.
    pub description: String,
    /// World tile X of the objective's point of interest.
    pub x: u16,
    /// World tile Y of the objective's point of interest.
    pub y: u16,
    /// Minimum rank of the chain this objective belongs to.
    pub min_rank: Rank,
    /// Unfinished subtasks of the current step, in catalog order.
    pub subtasks: Vec<&'static SubTask>,
}

/// Maximum number of objectives suggested at once.
pub const MAX_QUEST_LOG_ENTRIES: usize = 3;

/// Ordered list of suggested objectives, most relevant first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestLog {
    /// Objectives in display order.
    pub entries: Vec<QuestLogEntry>,
    /// Repeatable quests the player's rank allows, lowest `min_rank` first.
    pub repeatable: Vec<QuestLogEntry>,
}

impl QuestLog {
    /// Builds the objectives for a player from [`quest_chains`].
    ///
    /// # Arguments
    ///
    /// * `completion` - Latest server completion snapshot.
    /// * `points_total` - The player's total experience points (for rank).
    ///
    /// # Returns
    ///
    /// * Only the tutorial objective while the player is in the starting
    ///   area; otherwise up to [`MAX_QUEST_LOG_ENTRIES`] current steps of
    ///   unfinished chains, started chains first (whatever their rank), then
    ///   chains at most one rank above the player, lowest `min_rank` first.
    pub fn build(completion: &CompletionSnapshot, points_total: u32) -> Self {
        let mut log = Self::build_from(quest_chains(), completion, points_total);
        if completion.tutorial_step == TUTORIAL_STEP_LEFT {
            log.repeatable = repeatable_entries(REPEATABLE_QUESTS, completion, points_total);
        }
        log
    }

    /// Builds the objectives from an explicit chain list.
    ///
    /// # Arguments
    ///
    /// * `chains` - Quest chains in suggested play order.
    /// * `completion` - Latest server completion snapshot.
    /// * `points_total` - The player's total experience points (for rank).
    ///
    /// # Returns
    ///
    /// * Only the tutorial chain while the player is still in the starting
    ///   area; otherwise up to [`MAX_QUEST_LOG_ENTRIES`] current steps of
    ///   unlocked, unfinished chains. Chains with any step done (e.g. the
    ///   NPC already gave the quest) come first and ignore the rank limit;
    ///   the rest need a `min_rank` at most one above the player's. Each
    ///   group is sorted by `min_rank` (catalog order within a rank).
    fn build_from<'a>(
        chains: impl IntoIterator<Item = &'a QuestChain>,
        completion: &CompletionSnapshot,
        points_total: u32,
    ) -> Self {
        let in_tutorial = completion.tutorial_step != TUTORIAL_STEP_LEFT;
        let max_rank = points2rank(points_total) as usize + 1;
        let mut eligible: Vec<(bool, &QuestChain)> = chains
            .into_iter()
            .filter(|chain| !in_tutorial || chain.is_tutorial())
            .filter(|chain| chain.is_unlocked(completion))
            .map(|chain| {
                let started = chain.steps.iter().any(|s| s.done_when.is_set(completion));
                (started, chain)
            })
            .filter(|&(started, chain)| started || chain.min_rank.index() <= max_rank)
            .collect();
        // Stable: chains of equal rank keep catalog order.
        eligible.sort_by_key(|&(started, chain)| (!started, chain.min_rank.index()));
        let entries = eligible
            .into_iter()
            .filter_map(|(_, chain)| {
                chain.current_step(completion).map(|step| {
                    let subtasks: Vec<&'static SubTask> = step
                        .subtasks
                        .iter()
                        .filter(|t| !t.done_when.is_set(completion))
                        .collect();
                    // Point at the next unfinished part when there is one.
                    let (x, y) = subtasks.first().map_or((step.x, step.y), |t| (t.x, t.y));
                    QuestLogEntry {
                        chain: chain.name,
                        description: step.description.to_owned(),
                        x,
                        y,
                        min_rank: chain.min_rank,
                        subtasks,
                    }
                })
            })
            .take(MAX_QUEST_LOG_ENTRIES)
            .collect();
        Self {
            entries,
            repeatable: Vec::new(),
        }
    }
}

/// Builds the repeatable-quest entries a player's rank allows.
///
/// # Arguments
///
/// * `quests` - Repeatable quest catalog.
/// * `completion` - Latest server completion snapshot (for progress text).
/// * `points_total` - The player's total experience points (for rank).
///
/// # Returns
///
/// * Quests whose `min_rank` is at most one above the player's, sorted by
///   `min_rank` (catalog order within a rank).
fn repeatable_entries(
    quests: &'static [RepeatableQuest],
    completion: &CompletionSnapshot,
    points_total: u32,
) -> Vec<QuestLogEntry> {
    let max_rank = points2rank(points_total) as usize + 1;
    let mut entries: Vec<QuestLogEntry> = quests
        .iter()
        .filter(|q| q.min_rank.index() <= max_rank)
        .map(|q| QuestLogEntry {
            chain: q.name,
            description: match q.progress {
                Some(progress) => format!("{} ({})", q.name, progress(completion)),
                None => q.name.to_owned(),
            },
            x: q.x,
            y: q.y,
            min_rank: q.min_rank,
            subtasks: Vec::new(),
        })
        .collect();
    entries.sort_by_key(|e| e.min_rank.index());
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completion(started: u32, obtained: u32, completed: u32) -> CompletionSnapshot {
        CompletionSnapshot {
            quest_started_bits: started,
            quest_item_obtained_bits: obtained,
            quest_completion_bits: completed,
            tutorial_step: TUTORIAL_STEP_LEFT,
            ..CompletionSnapshot::default()
        }
    }

    fn jamil(completion: &CompletionSnapshot) -> Option<String> {
        let chain = quest_chains().filter(|c| c.name == "Bartering (Jamil)");
        QuestLog::build_from(chain, completion, 0)
            .entries
            .pop()
            .map(|e| e.description)
    }

    #[test]
    fn jamil_chain_advances_with_server_facts() {
        let bit = 1 << 1;
        assert_eq!(
            jamil(&completion(0, 0, 0)).as_deref(),
            Some("Talk to Jamil")
        );
        assert_eq!(
            jamil(&completion(bit, 0, 0)).as_deref(),
            Some("Find Jamil's amulet in the Thieves House")
        );
        assert_eq!(
            jamil(&completion(bit, bit, 0)).as_deref(),
            Some("Return the amulet to Jamil")
        );
        assert_eq!(jamil(&completion(bit, bit, bit)), None);
    }

    #[test]
    fn later_facts_imply_earlier_steps() {
        let bit = 1 << 1;
        // Found the amulet without talking to Jamil first.
        assert_eq!(
            jamil(&completion(0, bit, 0)).as_deref(),
            Some("Return the amulet to Jamil")
        );
        // Turned in before started/obtained bits existed.
        assert_eq!(jamil(&completion(0, 0, bit)), None);
        // Other quests' bits don't advance this chain.
        assert_eq!(
            jamil(&completion(!bit, !bit, !bit)).as_deref(),
            Some("Talk to Jamil")
        );
    }

    #[test]
    fn tutorial_chain_advances_and_ends_when_starting_area_is_left() {
        let tutorial = |step| {
            let completion = CompletionSnapshot {
                tutorial_step: step,
                ..CompletionSnapshot::default()
            };
            let entries = QuestLog::build(&completion, 0).entries;
            // Nothing but the tutorial is suggested inside the starting area.
            assert!(
                step == TUTORIAL_STEP_LEFT || entries.len() <= 1,
                "{entries:?}"
            );
            entries
                .into_iter()
                .find(|e| e.chain == "Temple of Rebirth (Zoetje)")
                .map(|e| e.description)
        };
        assert!(tutorial(0).unwrap().starts_with("Look at Zoetje"));
        assert!(tutorial(3).unwrap().starts_with("Equip"));
        assert_eq!(
            tutorial(8).as_deref(),
            Some("Step through the Magic Portal")
        );
        // Portal used early, or a character from before the tutorial.
        assert_eq!(tutorial(TUTORIAL_STEP_LEFT), None);
        let left = CompletionSnapshot {
            tutorial_step: TUTORIAL_STEP_LEFT,
            ..CompletionSnapshot::default()
        };
        assert!(!QuestLog::build(&left, 0).entries.is_empty());
    }

    #[test]
    fn starter_habits_show_after_the_tutorial_until_their_bits_are_set() {
        let chains = |step, completed| -> Vec<&str> {
            let completion = CompletionSnapshot {
                quest_completion_bits: completed,
                tutorial_step: step,
                ..CompletionSnapshot::default()
            };
            QuestLog::build(&completion, 0)
                .entries
                .iter()
                .map(|e| e.chain)
                .collect()
        };
        assert!(!chains(7, 0).contains(&"Light and Protect"));
        assert_eq!(
            chains(TUTORIAL_STEP_LEFT, 0),
            ["Bartering (Jamil)", "Light and Protect", "Spend Experience"]
        );
        let left = chains(TUTORIAL_STEP_LEFT, (1 << 14) | (1 << 15));
        assert!(!left.contains(&"Light and Protect") && !left.contains(&"Spend Experience"));
    }

    #[test]
    fn started_quests_lead_the_log_even_above_the_player_rank() {
        let serena = 1 << 9;
        let names = |started, obtained| -> Vec<String> {
            QuestLog::build(&completion(started, obtained, 0), 0)
                .entries
                .into_iter()
                .map(|e| e.description)
                .collect()
        };
        // A Private isn't offered Serena's quest until she gives it.
        assert!(!names(0, 0).iter().any(|d| d.contains("Serena")));
        assert_eq!(
            names(serena, 0)[0],
            "Find the Sword of Stealth Serena wants"
        );
        assert_eq!(
            names(serena, serena)[0],
            "Return the Sword of Stealth to Serena"
        );
        // Lower-rank suggestions still fill the remaining slots.
        assert_eq!(names(serena, 0).len(), MAX_QUEST_LOG_ENTRIES);
        let turned_in = QuestLog::build(&completion(serena, serena, serena), 0);
        assert!(
            !turned_in
                .entries
                .iter()
                .any(|e| e.chain == "Resist (Serena)")
        );
    }

    #[test]
    fn gordon_flowers_hide_once_collected_and_compass_follows_the_next() {
        let gordon_chain = quest_chains().find(|c| c.name == "Curse (Gordon)").unwrap();
        let gordon = |subitems| {
            let completion = CompletionSnapshot {
                quest_started_bits: 1 << 10,
                quest_subitem_bits: subitems,
                tutorial_step: TUTORIAL_STEP_LEFT,
                ..CompletionSnapshot::default()
            };
            QuestLog::build_from([gordon_chain], &completion, u32::MAX)
                .entries
                .pop()
                .unwrap()
        };
        let all = gordon(0);
        assert_eq!(all.subtasks.len(), 3);
        assert_eq!((all.x, all.y), (517, 531));

        let yellow_done = gordon(1);
        let names: Vec<&str> = yellow_done.subtasks.iter().map(|t| t.description).collect();
        assert_eq!(names, ["Collect a Green Flower", "Collect a Blue Flower"]);
        assert_eq!((yellow_done.x, yellow_done.y), (632, 550));

        let none_left = gordon(0b111);
        assert!(none_left.subtasks.is_empty());
        assert_eq!((none_left.x, none_left.y), (564, 443));
    }

    #[test]
    fn repeatable_quests_follow_rank_rule_and_show_progress() {
        let completion = CompletionSnapshot {
            pentagram_solves: 4,
            ..CompletionSnapshot::default()
        };
        let names = |points| -> Vec<String> {
            repeatable_entries(REPEATABLE_QUESTS, &completion, points)
                .into_iter()
                .map(|e| e.description)
                .collect()
        };
        // Private: Corporal is two ranks above, so nothing yet.
        assert!(names(0).is_empty());
        // Lance Corporal (one below Corporal) sees the pentagram quest.
        assert_eq!(names(850), ["Pentagram Quest (solved 4 times)"]);

        // Underground I: poles 45 and 46, ratling classes 17 and 25 killed.
        let underground = CompletionSnapshot {
            explorer_point_bits: [0, (1 << 13) | (1 << 14), 0, 0],
            first_kill_bits: [(1 << 17) | (1 << 25), 0, 0, 0],
            ..CompletionSnapshot::default()
        };
        let first_sergeant = repeatable_entries(REPEATABLE_QUESTS, &underground, 233_800);
        assert_eq!(
            first_sergeant[1].description,
            "Underground I (2/8 poles, 2/9 ratlings)"
        );

        // Repeatables stay hidden while still in the tutorial.
        assert!(QuestLog::build(&completion, u32::MAX).repeatable.is_empty());
    }

    #[test]
    fn bit_tracked_chains_end_with_distinct_in_range_completion_ids() {
        let quest_chains: Vec<&QuestChain> = quest_chains()
            .filter(|chain| {
                !matches!(
                    chain.steps.last().map(|s| s.done_when),
                    Some(StepDone::Tutorial(TUTORIAL_STEP_LEFT) | StepDone::LabComplete(_))
                )
            })
            .collect();
        let ids: Vec<u8> = quest_chains
            .iter()
            .filter_map(|chain| match chain.steps.last()?.done_when {
                StepDone::Completed(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids.len(),
            quest_chains.len(),
            "every bit-tracked chain ends with a completion fact"
        );
        assert!(ids.iter().all(|&id| id < 32));
        let unique: std::collections::HashSet<u8> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "chains must not share quest ids");
    }

    #[test]
    fn only_the_next_unsolved_lab_is_suggested() {
        let labs = |progress| -> Vec<&str> {
            let completion = CompletionSnapshot {
                labyrinth_progress: progress,
                tutorial_step: TUTORIAL_STEP_LEFT,
                ..CompletionSnapshot::default()
            };
            QuestLog::build_from(
                quest_chains().filter(|chain| chain.name.starts_with("Labyrinth ")),
                &completion,
                u32::MAX,
            )
            .entries
            .iter()
            .map(|e| e.chain)
            .collect()
        };
        assert_eq!(labs(0), ["Labyrinth I"]);
        // Labs 2-4 share a rank; only lab 3 shows after solving lab 2.
        assert_eq!(labs(2), ["Labyrinth III"]);
        assert_eq!(labs(8), ["Labyrinth IX"]);
        assert!(labs(9).is_empty());
        assert!(labs(u8::MAX).is_empty());
    }

    #[test]
    fn log_is_rank_limited_sorted_and_capped() {
        static STEPS: &[QuestStep] = &[QuestStep {
            description: "Step",
            x: 7,
            y: 9,
            done_when: StepDone::Completed(5),
            subtasks: &[],
        }];
        let chain = |name, min_rank| QuestChain {
            name,
            min_rank,
            steps: STEPS,
        };
        let chains = [
            chain("corporal", Rank::Corporal),
            chain("pfc", Rank::PrivateFirstClass),
            chain("lance", Rank::LanceCorporal),
            chain("private-a", Rank::Private),
            chain("private-b", Rank::Private),
        ];
        let none = CompletionSnapshot {
            tutorial_step: TUTORIAL_STEP_LEFT,
            ..CompletionSnapshot::default()
        };
        let names = |points| -> Vec<&str> {
            QuestLog::build_from(&chains, &none, points)
                .entries
                .iter()
                .map(|e| e.chain)
                .collect()
        };

        // Private: one rank above (PFC) is shown, two above (Lance) is not.
        assert_eq!(names(0), vec!["private-a", "private-b", "pfc"]);
        // 4900 points = Corporal: all eligible, sorted, capped at 3.
        assert_eq!(names(4900), vec!["private-a", "private-b", "pfc"]);
        // Finishing the low chains surfaces the next ranks in order.
        let done_low = QuestLog::build_from(&chains[..3], &none, 4900);
        let ranks: Vec<Rank> = done_low.entries.iter().map(|e| e.min_rank).collect();
        assert_eq!(
            ranks,
            vec![Rank::PrivateFirstClass, Rank::LanceCorporal, Rank::Corporal]
        );
    }
}
