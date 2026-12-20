//! Shared quest rules, Journal objectives, and compass targets.
//!
//! Each [`QuestChain`] is an ordered list of [`QuestStep`]s from first contact
//! to completion. Only the chain's *current* step is shown: the step after the
//! last one whose server fact (from `SetCompletionData`) is set. Facts are
//! monotonic, so a later fact implies every earlier step is done (e.g. a
//! character that turned in the quest before "started" bits existed still
//! counts as finished). A step may list [`SubTask`]s (e.g. ingredients) that
//! the helper window can expand and track individually.
//!
//! [`REPEATABLE_QUESTS`] never complete; they are listed in their own section.

use crate::{constants, ranks::Rank, server_commands::TUTORIAL_STEP_LEFT, skills};

/// Quest-giver and untracked NPC dialogue; parsed and validated by the server at startup.
pub const QUEST_DIALOGUE_YAML: &str = include_str!("quests/dialogue.yaml");

/// Zoetje's starting-area tutorial script; parsed and validated by the server at startup.
pub const ZOETJE_DIALOGUE_YAML: &str = include_str!("quests/zoetje.yaml");

/// Greetings, combat cries and stop phrases of NPCs that give no quest; parsed and
/// validated by the server at startup.
pub const NPC_SPEECH_YAML: &str = include_str!("quests/npc_speech.yaml");

/// Latest server snapshot of Journal completion-tracking state.
///
/// Mirrors the fields of `ServerCommandData::SetCompletionData` verbatim; see
/// `crate::server_commands::ServerCommandType::SetCompletionData` for the wire
/// layout and field semantics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompletionSnapshot {
    /// Highest labyrinth stage solved (`Character.data[20]` server-side).
    pub labyrinth_progress: u8,
    /// Number of times this character has personally solved the pentagram quest.
    pub pentagram_solves: u32,
    /// First-kill bits for monster classes 0-127, one bit per class id.
    pub first_kill_bits: [u32; 4],
    /// Explorer-point ("poles") visited bits.
    pub explorer_point_bits: [u32; 4],
    /// Hand-authored quest-completion bitset (bit index = `QuestDef::id`).
    pub quest_completion_bits: u32,
    /// Quests whose NPC has given the player the quest request.
    pub quest_started_bits: u32,
    /// Quests whose required item the player has picked up (sticky).
    pub quest_item_obtained_bits: u32,
    /// Zoetje tutorial step, or `TUTORIAL_STEP_LEFT` once the starting area
    /// has been left.
    pub tutorial_step: u8,
    /// Quest ingredients picked up while their quest was started (bit index
    /// = `QuestSubItem::bit`).
    pub quest_subitem_bits: u32,
}

/// Server fact that marks a step as done. For the quest variants the `u8` is
/// `QuestDef::id` (bit index in the matching completion bitset).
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
    /// The quest's completion event occurred (turn-in, action or exploration).
    Completed(u8),
    /// An ingredient was picked up while its quest was started; the `u8` is
    /// `QuestSubItem::bit`.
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
    pub fn is_set(self, completion: &CompletionSnapshot) -> bool {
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
    pub fn is_tutorial(&self) -> bool {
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
    pub fn is_unlocked(&self, completion: &CompletionSnapshot) -> bool {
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

/// An ingredient tracked for a quest's helper-window subtasks.
pub struct QuestSubItem {
    /// Bit index (0..32) in `future3[QUEST_SUBITEM_OBTAINED_IDX]`. Must be
    /// unique and stable across saved characters.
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
        item_temp: constants::IT_YELLOW_FLOWER as u16,
    },
    QuestSubItem {
        bit: 1,
        quest_id: 10,
        item_temp: constants::IT_GREEN_FLOWER as u16,
    },
    QuestSubItem {
        bit: 2,
        quest_id: 10,
        item_temp: constants::IT_BLUE_FLOWER as u16,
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

/// Stable completion bit for casting both Light and Protect on oneself.
pub const LIGHT_AND_PROTECT: u8 = 14;
/// Stable completion bit for spending experience.
pub const SPEND_EXPERIENCE: u8 = 15;

/// Item requirement and base reward before class-specific substitutions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnIn {
    /// Required item template.
    pub item: u16,
    /// Base skill taught, or zero when no skill is taught.
    pub skill: usize,
    /// Experience reward.
    pub exp: i32,
    /// Whether the NPC accepts further items after completion.
    pub repeatable: bool,
}

/// A quest with a stable bit in the server's saved completion masks.
#[derive(Debug)]
pub struct QuestDef {
    /// Bit index in `Character.future3[1]`; never renumber existing quests.
    pub id: u8,
    /// Template of the NPC accepting this quest, if any.
    pub npc_temp: Option<u16>,
    /// Required item and reward for an NPC quest.
    pub turn_in: Option<TurnIn>,
    /// Experience for reaching the chain's target tile, only for exploration.
    pub explore_exp: Option<i32>,
    /// Ordered Journal objectives and eligibility.
    pub chain: QuestChain,
}

/// Zoetje's thresholds correspond to delivery of the line after each gate.
const TUTORIAL: QuestChain = QuestChain {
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
};

/// Look up a journal quest by its speaker, independently of legacy template data.
///
/// # Arguments
/// * `npc_temp` - NPC template number.
///
/// # Returns
/// * The associated journal definition, if any.
pub fn find_by_npc_temp(npc_temp: u16) -> Option<&'static QuestDef> {
    QUEST_DEFS.iter().find(|q| q.npc_temp == Some(npc_temp))
}

/// Resolve journal requirements first, preserving template-only trades and riddles.
///
/// # Arguments
/// * `npc_temp` - NPC template number.
/// * `legacy_item` - Template or instance `data[49]`.
///
/// # Returns
/// * Required item template, or zero if the NPC does not take an item.
pub fn wanted_item(npc_temp: u16, legacy_item: i32) -> i32 {
    find_by_npc_temp(npc_temp).map_or(legacy_item, |q| q.turn_in.map_or(0, |t| i32::from(t.item)))
}

/// Bit-tracked quests in suggested play order. NPC rewards were transcribed
/// from `world_seed.wsnap` slots 49–51; live NPC data is not consulted.
pub const QUEST_DEFS: &[QuestDef] = &[
    QuestDef {
        id: 0,
        npc_temp: Some(518),
        turn_in: Some(TurnIn {
            item: constants::IT_BLACK_CANDLE as u16,
            skill: 0,
            exp: 0,
            repeatable: true,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Black Candle (Cityguard)",
            min_rank: Rank::General,
            steps: &fetch_quest(
                0,
                ("Talk to the Cityguard", 0, 0),
                ("Find a Black Candle", 0, 0),
                ("Return the Black Candle to the Cityguard", 0, 0),
            ),
        },
    },
    QuestDef {
        id: 1,
        npc_temp: Some(25),
        turn_in: Some(TurnIn {
            item: constants::IT_AMULET as u16,
            skill: skills::SK_BARTER,
            exp: 68,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Bartering (Jamil)",
            min_rank: Rank::Private,
            steps: &fetch_quest(
                1,
                ("Talk to Jamil", 542, 529),
                ("Find Jamil's amulet in the Thieves House", 529, 543),
                ("Return the amulet to Jamil", 542, 529), // TODO: Simplify to just providing two coordinates?
            ),
        },
    },
    QuestDef {
        id: LIGHT_AND_PROTECT,
        npc_temp: None,
        turn_in: None,
        explore_exp: None,
        chain: QuestChain {
            name: "Light and Protect",
            min_rank: Rank::Private,
            steps: &[QuestStep {
                description: "Cast Light and Protect on yourself",
                x: 0,
                y: 0,
                done_when: StepDone::Completed(LIGHT_AND_PROTECT),
                subtasks: &[],
            }],
        },
    },
    QuestDef {
        id: SPEND_EXPERIENCE,
        npc_temp: None,
        turn_in: None,
        explore_exp: None,
        chain: QuestChain {
            name: "Spend Experience",
            min_rank: Rank::Private,
            steps: &[QuestStep {
                description: "Spend your experience points (press S)",
                x: 0,
                y: 0,
                done_when: StepDone::Completed(SPEND_EXPERIENCE),
                subtasks: &[],
            }],
        },
    },
    QuestDef {
        id: 2,
        npc_temp: Some(28),
        turn_in: Some(TurnIn {
            item: constants::IT_BELT as u16,
            skill: skills::SK_ENHANCE,
            exp: 328,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Enhance Weapon (Sirjan)",
            min_rank: Rank::PrivateFirstClass,
            steps: &fetch_quest(
                2,
                ("Talk to Sirjan", 559, 500),
                ("Find the Belt in the Haunted Castle", 599, 542),
                ("Return the Belt to Sirjan", 559, 500),
            ),
        },
    },
    QuestDef {
        id: 3,
        npc_temp: Some(50),
        turn_in: Some(TurnIn {
            item: constants::IT_RUBY as u16,
            skill: skills::SK_RECALL,
            exp: 548,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Recall (Inga)",
            min_rank: Rank::Corporal,
            steps: &fetch_quest(
                3,
                ("Talk to Inga", 568, 528),
                ("Find the Ruby in the Cursed Tomb", 543, 561),
                ("Return the Ruby to Inga", 568, 528),
            ),
        },
    },
    QuestDef {
        id: 4,
        npc_temp: Some(64),
        turn_in: Some(TurnIn {
            item: constants::IT_BRONZE_ARMOR_MAGIC as u16,
            skill: skills::SK_REPAIR,
            exp: 458,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Repair (Jefferson)",
            min_rank: Rank::Sergeant,
            steps: &fetch_quest(
                4,
                ("Talk to Jefferson", 583, 523),
                ("Take the Bronze Armor from Joe", 569, 512),
                ("Return the Bronze Armor to Jefferson", 583, 523),
            ),
        },
    },
    QuestDef {
        id: 5,
        npc_temp: Some(90),
        turn_in: Some(TurnIn {
            item: constants::IT_GREATER_HEALING_POTION as u16,
            skill: skills::SK_STUN,
            exp: 618,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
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
    },
    QuestDef {
        id: 6,
        npc_temp: Some(91),
        turn_in: Some(TurnIn {
            item: constants::IT_BARBARIAN_SWORD as u16,
            skill: skills::SK_LOCK,
            exp: 898,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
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
    },
    QuestDef {
        id: 7,
        npc_temp: Some(107),
        turn_in: Some(TurnIn {
            item: constants::IT_RUBY_AMULET as u16,
            skill: skills::SK_BLESS,
            exp: 1268,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Bless (Cirrus)",
            min_rank: Rank::StaffSergeant,
            steps: &{
                let mut steps = fetch_quest(
                    7,
                    ("Talk to Cirrus", 541, 450),
                    ("Find the Ruby Amulet Cirrus wants", 511, 540),
                    ("Return the Ruby Amulet to Cirrus", 541, 450),
                );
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
    },
    QuestDef {
        id: 8,
        npc_temp: Some(108),
        turn_in: Some(TurnIn {
            item: constants::IT_GREATER_MANA_POTION as u16,
            skill: skills::SK_IDENT,
            exp: 968,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Identify (Nasir)",
            min_rank: Rank::StaffSergeant,
            steps: &fetch_quest(
                8,
                ("Talk to Nasir", 572, 443),
                ("Find the Greater Mana Potion in the Magic Maze", 540, 473),
                ("Return the Greater Mana Potion to Nasir", 572, 443),
            ),
        },
    },
    QuestDef {
        id: 9,
        npc_temp: Some(109),
        turn_in: Some(TurnIn {
            item: constants::IT_SWORD_OF_STEALTH as u16,
            skill: skills::SK_RESIST,
            exp: 418,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Resist (Serena)",
            min_rank: Rank::StaffSergeant,
            steps: &fetch_quest(
                9,
                ("Talk to Serena", 527, 452),
                ("Find the Sword of Stealth Serena wants", 527, 452),
                ("Return the Sword of Stealth to Serena", 527, 452),
            ),
        },
    },
    QuestDef {
        id: 10,
        npc_temp: Some(111),
        turn_in: Some(TurnIn {
            item: constants::IT_POTION_OF_LIFE as u16,
            skill: skills::SK_CURSE,
            exp: 768,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Curse (Gordon)",
            min_rank: Rank::StaffSergeant,
            steps: &{
                let mut steps = fetch_quest(
                    10,
                    ("Talk to Gordon", 564, 443),
                    ("Brew the Potion of Life Gordon wants", 564, 443),
                    ("Return the Potion of Life to Gordon", 564, 443),
                );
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
    },
    QuestDef {
        id: 11,
        npc_temp: Some(342),
        turn_in: Some(TurnIn {
            item: constants::IT_SILVER_SMALL_RUBY_RING as u16,
            skill: skills::SK_SENSE,
            exp: 618,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Sense Magic (Manfred)",
            min_rank: Rank::Sergeant,
            steps: &{
                let mut steps = fetch_quest(
                    11,
                    ("Talk to Manfred", 543, 429),
                    ("Forge a Silver Small Ruby Ring", 456, 491),
                    ("Return the Silver Small Ruby Ring to Manfred", 543, 429),
                );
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
    },
    QuestDef {
        id: 12,
        npc_temp: Some(343),
        turn_in: Some(TurnIn {
            item: constants::IT_RATLING_FIGHTER_EYE as u16,
            skill: skills::SK_REST,
            exp: 988,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
            name: "Rest (Leopold)",
            min_rank: Rank::Sergeant,
            steps: &fetch_quest(
                12,
                ("Talk to Leopold", 554, 429),
                ("Find the Ratling Fighter's Eye Leopold wants", 481, 442),
                ("Return the Ratling Fighter's Eye to Leopold", 554, 429),
            ),
        },
    },
    QuestDef {
        id: 16,
        npc_temp: None,
        turn_in: None,
        explore_exp: Some(3000),
        chain: QuestChain {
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
    },
    QuestDef {
        id: 17,
        npc_temp: None,
        turn_in: None,
        explore_exp: Some(1500),
        chain: QuestChain {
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
    },
    QuestDef {
        id: 18,
        npc_temp: None,
        turn_in: None,
        explore_exp: Some(3000),
        chain: QuestChain {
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
    },
    QuestDef {
        id: 13,
        npc_temp: Some(363),
        turn_in: Some(TurnIn {
            item: constants::IT_AMULET_OF_RESISTANCE as u16,
            skill: skills::SK_HEAL,
            exp: 1388,
            repeatable: false,
        }),
        explore_exp: None,
        chain: QuestChain {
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
    },
];

/// Iterates Journal chains, including progression not stored in quest bits.
///
/// # Returns
///
/// * Tutorial, bit-tracked quests and ordered labs in suggested play order.
pub fn quest_chains() -> impl Iterator<Item = &'static QuestChain> {
    std::iter::once(&TUTORIAL)
        .chain(QUEST_DEFS.iter().map(|quest| &quest.chain))
        .chain(LABS)
}

const LABS: &[QuestChain] = &[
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn compass_targets_are_on_the_map() {
        let on_map = |x: u16, y: u16| {
            i32::from(x) < constants::SERVER_MAPX && i32::from(y) < constants::SERVER_MAPY
        };
        for step in quest_chains().flat_map(|chain| chain.steps) {
            assert!(on_map(step.x, step.y), "{}", step.description);
            for task in step.subtasks {
                assert!(on_map(task.x, task.y), "{}", task.description);
            }
        }
        for quest in REPEATABLE_QUESTS {
            assert!(on_map(quest.x, quest.y), "{}", quest.name);
        }
    }

    #[test]
    fn catalog_matches_journal_steps() {
        let mut speakers = std::collections::HashSet::new();
        for quest in QUEST_DEFS {
            let steps = quest.chain.steps;
            assert_eq!(
                steps.last().unwrap().done_when,
                StepDone::Completed(quest.id)
            );
            assert_eq!(quest.npc_temp.is_some(), quest.turn_in.is_some());
            if let Some(npc) = quest.npc_temp {
                assert!(speakers.insert(npc));
                assert_eq!(steps[0].done_when, StepDone::Started(quest.id));
                assert_eq!(steps[1].done_when, StepDone::ItemObtained(quest.id));
            }
            if quest.explore_exp.is_some() {
                assert!(quest.npc_temp.is_none());
                assert_eq!(steps.len(), 1);
                assert_ne!((steps[0].x, steps[0].y), (0, 0));
            }
            for task in steps.iter().flat_map(|step| step.subtasks) {
                if let StepDone::SubItemObtained(bit) = task.done_when {
                    assert!(
                        QUEST_SUBITEMS
                            .iter()
                            .any(|sub| sub.bit == bit && sub.quest_id == quest.id)
                    );
                }
            }
        }
    }
}
