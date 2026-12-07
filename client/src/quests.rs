//! Hand-authored quest chains that drive the helper window's objectives list
//! and the compass target.
//!
//! Each [`QuestChain`] is an ordered list of [`QuestStep`]s from first contact
//! to turn-in. Only the chain's *current* step is shown: the step after the
//! last one whose server fact (from `SetCompletionData`) is set. Facts are
//! monotonic, so a later fact implies every earlier step is done (e.g. a
//! character that turned in the quest before "started" bits existed still
//! counts as finished). A step may list [`SubTask`]s (e.g. ingredients) that
//! the helper window can expand and track individually.
//!
//! [`REPEATABLE_QUESTS`] never complete; they are listed in their own section.

use mag_core::ranks::{Rank, points2rank};
use mag_core::server_commands::TUTORIAL_STEP_LEFT;

use crate::player_state::CompletionSnapshot;

/// Server fact that marks a step as done. For the quest variants the `u8` is
/// the server's `QuestDef::id` (bit index in the matching completion bitset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepDone {
    /// The Zoetje tutorial step has reached at least this value (see
    /// `server::driver::special` `ZOETJE_*_STEP`); [`TUTORIAL_STEP_LEFT`]
    /// means the player has left the starting area.
    Tutorial(u8),
    /// The quest NPC greeted the player with the quest request.
    Started(u8),
    /// The player has picked up the quest item at least once (sticky).
    ItemObtained(u8),
    /// The quest NPC accepted the quest item.
    Completed(u8),
    /// An ingredient was picked up while its quest was started; the `u8` is
    /// the server's `QuestSubItem::bit`.
    SubItemObtained(u8),
    /// The player has solved at least this many Labyrinth parts. Labs are
    /// solved strictly in order (`Character.data[20]` server-side).
    LabComplete(u8),
}

impl StepDone {
    /// Returns whether this fact is set in `completion`.
    ///
    /// # Arguments
    ///
    /// * `completion` - Latest server completion snapshot.
    ///
    /// # Returns
    ///
    /// * `true` when the matching quest bit is set or the tutorial has
    ///   progressed far enough.
    fn is_set(self, completion: &CompletionSnapshot) -> bool {
        let (bits, id) = match self {
            StepDone::Tutorial(step) => return completion.tutorial_step >= step,
            StepDone::LabComplete(lab) => return completion.labyrinth_progress >= lab,
            StepDone::Started(id) => (completion.quest_started_bits, id),
            StepDone::ItemObtained(id) => (completion.quest_item_obtained_bits, id),
            StepDone::Completed(id) => (completion.quest_completion_bits, id),
            StepDone::SubItemObtained(bit) => (completion.quest_subitem_bits, bit),
        };
        id < 32 && (bits >> id) & 1 != 0
    }
}

/// A trackable part of a [`QuestStep`], e.g. one ingredient to collect.
#[derive(Debug, PartialEq, Eq)]
pub struct SubTask {
    /// Player-facing subtask text; also identifies the tracked subtask.
    pub description: &'static str,
    /// World tile X the compass points at while this subtask is tracked.
    pub x: u16,
    /// World tile Y the compass points at while this subtask is tracked.
    pub y: u16,
    /// Server fact that completes (and hides) this subtask.
    pub done_when: StepDone,
}

/// One objective in a quest chain.
#[derive(Debug)]
pub struct QuestStep {
    /// Player-facing objective text.
    pub description: &'static str,
    /// World tile X the compass points at while this step is current;
    /// `(0, 0)` means the step has no location.
    pub x: u16,
    /// World tile Y the compass points at while this step is current.
    pub y: u16,
    /// Server fact that completes this step.
    pub done_when: StepDone,
    /// Optional parts the helper window can expand under this step.
    pub subtasks: &'static [SubTask],
}

/// An ordered quest from first contact to turn-in.
#[derive(Debug)]
pub struct QuestChain {
    /// Internal/debug name of the chain.
    pub name: &'static str,
    /// Minimum player rank before the chain is suggested.
    pub min_rank: Rank,
    /// Steps in completion order.
    pub steps: &'static [QuestStep],
}

impl QuestChain {
    /// Returns whether this chain is the starting-area tutorial.
    ///
    /// # Returns
    ///
    /// * `true` when any step is completed by a [`StepDone::Tutorial`] fact.
    fn is_tutorial(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s.done_when, StepDone::Tutorial(_)))
    }

    /// Returns whether the player can start this chain yet.
    ///
    /// Labyrinth parts are solved one at a time, so a lab chain is only
    /// unlocked once the previous lab is solved.
    ///
    /// # Arguments
    ///
    /// * `completion` - Latest server completion snapshot.
    ///
    /// # Returns
    ///
    /// * `false` for a lab chain whose previous lab is unsolved, else `true`.
    fn is_unlocked(&self, completion: &CompletionSnapshot) -> bool {
        match self.steps.first().map(|s| s.done_when) {
            Some(StepDone::LabComplete(lab)) => {
                completion.labyrinth_progress >= lab.saturating_sub(1)
            }
            _ => true,
        }
    }

    /// Returns the step the player should do next.
    ///
    /// # Arguments
    ///
    /// * `completion` - Latest server completion snapshot.
    ///
    /// # Returns
    ///
    /// * The step after the last completed one, or `None` when the chain is
    ///   finished.
    pub fn current_step(&self, completion: &CompletionSnapshot) -> Option<&QuestStep> {
        let next = self
            .steps
            .iter()
            .rposition(|s| s.done_when.is_set(completion))
            .map_or(0, |i| i + 1);
        self.steps.get(next)
    }
}

/// Builds the standard talk -> fetch item -> return chain for a quest.
///
/// # Arguments
///
/// * `id` - Server `QuestDef::id` (bit index in the completion bitsets).
/// * `talk` - `(text, x, y)` for "talk to the quest NPC".
/// * `find` - `(text, x, y)` for "find the requested item".
/// * `turn_in` - `(text, x, y)` for "bring the item back".
///
/// # Returns
///
/// * The three steps, completed by the started / item-obtained / completed
///   facts respectively.
const fn fetch_quest(
    id: u8,
    talk: (&'static str, u16, u16),
    find: (&'static str, u16, u16),
    turn_in: (&'static str, u16, u16),
) -> [QuestStep; 3] {
    [
        QuestStep {
            description: talk.0,
            x: talk.1,
            y: talk.2,
            done_when: StepDone::Started(id),
            subtasks: &[],
        },
        QuestStep {
            description: find.0,
            x: find.1,
            y: find.2,
            done_when: StepDone::ItemObtained(id),
            subtasks: &[],
        },
        QuestStep {
            description: turn_in.0,
            x: turn_in.1,
            y: turn_in.2,
            done_when: StepDone::Completed(id),
            subtasks: &[],
        },
    ]
}

/// Builds the single step of a Labyrinth chain.
///
/// Every lab is entered through the same Magic Portal, which sends the player
/// to the next unsolved lab.
///
/// # Arguments
///
/// * `lab` - Labyrinth part number (1-based).
/// * `description` - Player-facing objective text.
///
/// # Returns
///
/// * A step pointing at the Labyrinth portal, completed once `lab` is solved.
const fn lab_step(lab: u8, description: &'static str) -> [QuestStep; 1] {
    [QuestStep {
        description,
        x: 607,
        y: 500,
        done_when: StepDone::LabComplete(lab),
        subtasks: &[],
    }]
}

/// All quest chains, in suggested play order.
///
/// Ids match `server::quest_completion::QUEST_DEFS`.
///
/// TODO: replace the placeholder `(0, 0)` coordinates with real locations and
/// set each chain's real `min_rank`.
pub static QUEST_CHAINS: &[QuestChain] = &[
    // Step thresholds mirror the server's Zoetje dialogue: each gate is
    // cleared once the line after it has been delivered.
    QuestChain {
        name: "Temple of Rebirth (Zoetje)",
        min_rank: Rank::Private,
        steps: &[
            QuestStep {
                description: "Look at Zoetje (hold Ctrl + right-click her)",
                x: 484,
                y: 128,
                done_when: StepDone::Tutorial(3),
                subtasks: &[],
            },
            QuestStep {
                description: "Equip the armor and weapon from Zoetje (press I)",
                x: 484,
                y: 128,
                done_when: StepDone::Tutorial(5),
                subtasks: &[],
            },
            QuestStep {
                description: "Gather flowers in the garden and brew a potion",
                x: 491,
                y: 125,
                done_when: StepDone::Tutorial(7),
                subtasks: &[],
            },
            QuestStep {
                description: "Defeat the practice enemy",
                x: 498,
                y: 125,
                done_when: StepDone::Tutorial(8),
                subtasks: &[],
            },
            QuestStep {
                description: "Step through the Magic Portal",
                x: 484,
                y: 122,
                done_when: StepDone::Tutorial(TUTORIAL_STEP_LEFT),
                subtasks: &[],
            },
        ],
    },
    QuestChain {
        name: "Black Candle (Cityguard)",
        min_rank: Rank::General,
        steps: &fetch_quest(
            0,
            ("Talk to the Cityguard", 0, 0),
            ("Find a Black Candle", 0, 0),
            ("Return the Black Candle to the Cityguard", 0, 0),
        ),
    },
    QuestChain {
        name: "Bartering (Jamil)",
        min_rank: Rank::Private,
        steps: &fetch_quest(
            1,
            ("Talk to Jamil", 542, 529),
            ("Find Jamil's amulet in the Thieves House", 529, 543),
            ("Return the amulet to Jamil", 542, 529), // TODO: Simplify to just providing two coordinates?
        ),
    },
    // Completed by player actions, not an NPC turn-in.
    QuestChain {
        name: "Light and Protect",
        min_rank: Rank::Private,
        steps: &[QuestStep {
            description: "Cast Light and Protect on yourself",
            x: 0,
            y: 0,
            done_when: StepDone::Completed(14),
            subtasks: &[],
        }],
    },
    QuestChain {
        name: "Spend Experience",
        min_rank: Rank::Private,
        steps: &[QuestStep {
            description: "Spend your experience points (press S)",
            x: 0,
            y: 0,
            done_when: StepDone::Completed(15),
            subtasks: &[],
        }],
    },
    QuestChain {
        name: "Enhance Weapon (Sirjan)",
        min_rank: Rank::PrivateFirstClass,
        steps: &fetch_quest(
            2,
            ("Talk to Sirjan", 559, 500),
            ("Find the Belt in the Haunted Castle", 599, 542),
            ("Return the Belt to Sirjan", 559, 500),
        ),
    },
    QuestChain {
        name: "Recall (Inga)",
        min_rank: Rank::Corporal,
        steps: &fetch_quest(
            3,
            ("Talk to Inga", 568, 528),
            ("Find the Ruby in the Cursed Tomb", 543, 561),
            ("Return the Ruby to Inga", 568, 528),
        ),
    },
    QuestChain {
        name: "Repair (Jefferson)",
        min_rank: Rank::Sergeant,
        steps: &fetch_quest(
            4,
            ("Talk to Jefferson", 583, 523),
            ("Take the Bronze Armor from Joe", 569, 512),
            ("Return the Bronze Armor to Jefferson", 583, 523),
        ),
    },
    QuestChain {
        name: "Stun (Ingrid)",
        min_rank: Rank::Sergeant,
        steps: &fetch_quest(
            5,
            ("Talk to Ingrid", 595, 499),
            (
                "Find the Greater Healing Potion from the Skeletonn Lord",
                600,
                488,
            ),
            ("Return the Greater Healing Potion to Ingrid", 595, 499),
        ),
    },
    QuestChain {
        name: "Lockpicking (Steven)",
        min_rank: Rank::StaffSergeant,
        steps: &fetch_quest(
            6,
            ("Talk to Steven", 527, 470),
            (
                "Find the Barbarian Sword from the Templar Outlaws",
                604,
                452,
            ),
            ("Return the Barbarian Sword to Steven", 527, 470),
        ),
    },
    QuestChain {
        name: "Bless (Cirrus)",
        min_rank: Rank::StaffSergeant,
        steps: &{
            let mut steps = fetch_quest(
                7,
                ("Talk to Cirrus", 541, 450),
                ("Find the Ruby Amulet Cirrus wants", 511, 540),
                ("Return the Ruby Amulet to Cirrus", 541, 450),
            );
            // Bits match `server::quest_completion::QUEST_SUBITEMS`.
            steps[1].subtasks = &[
                SubTask {
                    description: "Buy a Lock pick from Gina",
                    x: 487,
                    y: 499,
                    done_when: StepDone::SubItemObtained(7),
                },
                SubTask {
                    description: "Pick the lock guarding the Ruby Amulet",
                    x: 511,
                    y: 540,
                    done_when: StepDone::ItemObtained(7),
                },
            ];
            steps
        },
    },
    QuestChain {
        name: "Identify (Nasir)",
        min_rank: Rank::StaffSergeant,
        steps: &fetch_quest(
            8,
            ("Talk to Nasir", 572, 443),
            ("Find the Greater Mana Potion in the Magic Maze", 540, 473),
            ("Return the Greater Mana Potion to Nasir", 572, 443),
        ),
    },
    QuestChain {
        name: "Resist (Serena)",
        min_rank: Rank::FirstSergeant,
        steps: &fetch_quest(
            9,
            ("Talk to Serena", 527, 452),
            ("Find the Sword of Stealth Serena wants", 527, 452),
            ("Return the Sword of Stealth to Serena", 527, 452),
        ),
    },
    QuestChain {
        name: "Curse (Gordon)",
        min_rank: Rank::StaffSergeant,
        steps: &{
            let mut steps = fetch_quest(
                10,
                ("Talk to Gordon", 564, 443),
                ("Brew the Potion of Life Gordon wants", 564, 443),
                ("Return the Potion of Life to Gordon", 564, 443),
            );
            // Bits match `server::quest_completion::QUEST_SUBITEMS`.
            steps[1].subtasks = &[
                SubTask {
                    description: "Collect a Yellow Flower",
                    x: 517,
                    y: 531,
                    done_when: StepDone::SubItemObtained(0),
                },
                SubTask {
                    description: "Collect a Green Flower",
                    x: 632,
                    y: 550,
                    done_when: StepDone::SubItemObtained(1),
                },
                SubTask {
                    description: "Collect a Blue Flower",
                    x: 598,
                    y: 451,
                    done_when: StepDone::SubItemObtained(2),
                },
            ];
            steps
        },
    },
    QuestChain {
        name: "Sense Magic (Manfred)",
        min_rank: Rank::Sergeant,
        steps: &{
            let mut steps = fetch_quest(
                11,
                ("Talk to Manfred", 543, 429),
                ("Forge a Silver Small Ruby Ring", 456, 491),
                ("Return the Silver Small Ruby Ring to Manfred", 543, 429),
            );
            // Bits match `server::quest_completion::QUEST_SUBITEMS`.
            steps[1].subtasks = &[
                SubTask {
                    description: "Buy a Pick-Axe from Gina",
                    x: 487,
                    y: 499,
                    done_when: StepDone::SubItemObtained(3),
                },
                SubTask {
                    description: "Mine for a Piece of Silver",
                    x: 456,
                    y: 491,
                    done_when: StepDone::SubItemObtained(4),
                },
                SubTask {
                    description: "Mine for a Small Ruby",
                    x: 456,
                    y: 491,
                    done_when: StepDone::SubItemObtained(5),
                },
                SubTask {
                    description: "Polish the Piece of Silver into a Silver Ring",
                    x: 0,
                    y: 0,
                    done_when: StepDone::SubItemObtained(6),
                },
                SubTask {
                    description: "Combine the Small Ruby with the Silver Ring",
                    x: 0,
                    y: 0,
                    done_when: StepDone::ItemObtained(11),
                },
            ];
            steps
        },
    },
    QuestChain {
        name: "Rest (Leopold)",
        min_rank: Rank::Sergeant,
        steps: &fetch_quest(
            12,
            ("Talk to Leopold", 554, 429),
            ("Find the Ratling Fighter's Eye Leopold wants", 481, 442),
            ("Return the Ratling Fighter's Eye to Leopold", 554, 429),
        ),
    },
    QuestChain {
        name: "Strange Forest (Near)",
        min_rank: Rank::Sergeant,
        steps: &[QuestStep {
            description: "Explore the Strange Forest",
            x: 485,
            y: 401,
            done_when: StepDone::Completed(16),
            subtasks: &[],
        }],
    },
    QuestChain {
        name: "Clan House (Gorn)",
        min_rank: Rank::Corporal,
        steps: &[QuestStep {
            description: "Explore the Gorn Clan House",
            x: 500,
            y: 572,
            done_when: StepDone::Completed(17),
            subtasks: &[],
        }],
    },
    QuestChain {
        name: "Clan House (Kwai)",
        min_rank: Rank::Sergeant,
        steps: &[QuestStep {
            description: "Explore the Kwai Clan House",
            x: 507,
            y: 423,
            done_when: StepDone::Completed(18),
            subtasks: &[],
        }],
    },
    QuestChain {
        name: "Heal (Gunther)",
        min_rank: Rank::StaffSergeant,
        steps: &fetch_quest(
            13,
            ("Talk to Gunther", 623, 443),
            (
                "Find the Amulet of Resistance in the Dungeon of Doors",
                562,
                430,
            ),
            ("Return the Amulet of Resistance to Gunther", 623, 443),
        ),
    },
    // Only the next unsolved lab is suggested (see `QuestChain::is_unlocked`).
    QuestChain {
        name: "Labyrinth I",
        min_rank: Rank::StaffSergeant,
        steps: &lab_step(1, "Solve Labyrinth I (Grolm Gorge)"),
    },
    QuestChain {
        name: "Labyrinth II",
        min_rank: Rank::FirstSergeant,
        steps: &lab_step(2, "Solve Labyrinth II (Lizard Gorge)"),
    },
    QuestChain {
        name: "Labyrinth III",
        min_rank: Rank::FirstSergeant,
        steps: &lab_step(3, "Solve Labyrinth III (Spellcaster Gorge)"),
    },
    QuestChain {
        name: "Labyrinth IV",
        min_rank: Rank::FirstSergeant,
        steps: &lab_step(4, "Solve Labyrinth IV (Knight Gorge)"),
    },
    QuestChain {
        name: "Labyrinth V",
        min_rank: Rank::SergeantMajor,
        steps: &lab_step(5, "Solve Labyrinth V (Undead Gorge)"),
    },
    QuestChain {
        name: "Labyrinth VI",
        min_rank: Rank::FirstLieutenant,
        steps: &lab_step(6, "Solve Labyrinth VI (Light & Dark Gorge)"),
    },
    QuestChain {
        name: "Labyrinth VII",
        min_rank: Rank::Captain,
        steps: &lab_step(7, "Solve Labyrinth VII (Water Gorge)"),
    },
    QuestChain {
        name: "Labyrinth VIII",
        min_rank: Rank::Major,
        steps: &lab_step(8, "Solve Labyrinth VIII (Forest Gorge)"),
    },
    QuestChain {
        name: "Labyrinth IX",
        min_rank: Rank::Major,
        steps: &lab_step(9, "Solve Labyrinth IX (Riddle Gorge)"),
    },
];

/// A quest that can be done any number of times; never completes.
#[derive(Debug)]
pub struct RepeatableQuest {
    /// Player-facing name; also identifies the tracked objective.
    pub name: &'static str,
    /// Minimum player rank before the quest is suggested.
    pub min_rank: Rank,
    /// World tile X the compass points at while this quest is tracked.
    pub x: u16,
    /// World tile Y the compass points at while this quest is tracked.
    pub y: u16,
    /// Optional progress suffix built from the completion snapshot.
    pub progress: Option<fn(&CompletionSnapshot) -> String>,
}

/// Explorer-pole bits inside Underground I (ratlings), from `world_seed.wsnap`.
const UNDERGROUND_I_POLES: &[u16] = &[45, 46, 47, 48, 49, 51, 52, 53];
/// Explorer-pole bits inside Underground II (greenlings), from `world_seed.wsnap`.
const UNDERGROUND_II_POLES: &[u16] = &[55, 56, 57, 58, 59, 60];

/// Formats an underground area's exploration progress.
///
/// # Arguments
///
/// * `completion` - Latest server completion snapshot.
/// * `poles` - Explorer-pole bit indices inside the area.
/// * `kills` - First-kill class ids of the area's monsters (see
///   `assets/journal/first_kill.md`).
/// * `monster` - Plural monster name for the kill count.
///
/// # Returns
///
/// * e.g. `"3/8 poles, 4/9 ratlings"`.
fn area_progress(
    completion: &CompletionSnapshot,
    poles: &[u16],
    kills: std::ops::RangeInclusive<u16>,
    monster: &str,
) -> String {
    let set = |bits: &[u32; 4], i: u16| (bits[usize::from(i / 32)] >> (i % 32)) & 1 != 0;
    let poles_found = poles
        .iter()
        .filter(|&&i| set(&completion.explorer_point_bits, i))
        .count();
    let kinds = kills.clone().count();
    let killed = kills
        .filter(|&i| set(&completion.first_kill_bits, i))
        .count();
    format!(
        "{poles_found}/{} poles, {killed}/{kinds} {monster}",
        poles.len()
    )
}

/// Repeatable quests shown in the helper window's collapsible section.
pub static REPEATABLE_QUESTS: &[RepeatableQuest] = &[
    RepeatableQuest {
        name: "Pentagram Quest",
        min_rank: Rank::Corporal,
        x: 409,
        y: 460,
        progress: Some(|c| format!("solved {} times", c.pentagram_solves)),
    },
    RepeatableQuest {
        name: "Underground I",
        min_rank: Rank::FirstSergeant,
        x: 481,
        y: 442,
        progress: Some(|c| area_progress(c, UNDERGROUND_I_POLES, 17..=25, "ratlings")),
    },
    RepeatableQuest {
        name: "Underground II",
        min_rank: Rank::Major,
        x: 563,
        y: 542,
        progress: Some(|c| area_progress(c, UNDERGROUND_II_POLES, 66..=74, "greenlings")),
    },
];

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
    /// Builds the objectives for a player from [`QUEST_CHAINS`].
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
    ///   unfinished chains at most one rank above the player, lowest
    ///   `min_rank` first.
    pub fn build(completion: &CompletionSnapshot, points_total: u32) -> Self {
        let mut log = Self::build_from(QUEST_CHAINS, completion, points_total);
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
    ///   unlocked, unfinished chains whose `min_rank` is at most one above the
    ///   player's, sorted by `min_rank` (catalog order within a rank).
    fn build_from(
        chains: &[QuestChain],
        completion: &CompletionSnapshot,
        points_total: u32,
    ) -> Self {
        let in_tutorial = completion.tutorial_step != TUTORIAL_STEP_LEFT;
        let max_rank = points2rank(points_total) as usize + 1;
        let mut eligible: Vec<&QuestChain> = chains
            .iter()
            .filter(|chain| chain.min_rank.index() <= max_rank)
            .filter(|chain| !in_tutorial || chain.is_tutorial())
            .filter(|chain| chain.is_unlocked(completion))
            .collect();
        // Stable: chains of equal rank keep catalog order.
        eligible.sort_by_key(|chain| chain.min_rank.index());
        let entries = eligible
            .into_iter()
            .filter_map(|chain| {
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
        QuestLog::build(completion, 0)
            .entries
            .into_iter()
            .find(|e| e.description.contains("Jamil"))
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
    fn gordon_flowers_hide_once_collected_and_compass_follows_the_next() {
        let gordon_chain = QUEST_CHAINS
            .iter()
            .position(|c| c.name == "Curse (Gordon)")
            .unwrap();
        let gordon = |subitems| {
            let completion = CompletionSnapshot {
                quest_started_bits: 1 << 10,
                quest_subitem_bits: subitems,
                tutorial_step: TUTORIAL_STEP_LEFT,
                ..CompletionSnapshot::default()
            };
            QuestLog::build_from(
                &QUEST_CHAINS[gordon_chain..=gordon_chain],
                &completion,
                u32::MAX,
            )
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
    fn every_chain_ends_with_a_distinct_in_range_turn_in() {
        let quest_chains: Vec<&QuestChain> = QUEST_CHAINS
            .iter()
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
            "every chain ends with a turn-in or leaving the starting area"
        );
        assert!(ids.iter().all(|&id| id < 32));
        let unique: std::collections::HashSet<u8> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "chains must not share quest ids");
    }

    #[test]
    fn only_the_next_unsolved_lab_is_suggested() {
        let first_lab = QUEST_CHAINS
            .iter()
            .position(|c| c.name == "Labyrinth I")
            .unwrap();
        let labs = |progress| -> Vec<&str> {
            let completion = CompletionSnapshot {
                labyrinth_progress: progress,
                tutorial_step: TUTORIAL_STEP_LEFT,
                ..CompletionSnapshot::default()
            };
            QuestLog::build_from(&QUEST_CHAINS[first_lab..], &completion, u32::MAX)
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
