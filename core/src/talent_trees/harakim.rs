//! Harakim class talent tree metadata and effects.

use super::{
    TalentEffect, TalentNode, TalentRef, TalentSkillProfile, TalentTree, is_talent_slot_spent,
};
use crate::skills::{Attribute, Skill};
use crate::traits::Class;

const LAVA_BLAST: TalentRef = TalentRef {
    layer: 1,
    mask: 0b0000_0001,
};
const REVENANT_CONDUIT: TalentRef = TalentRef {
    layer: 1,
    mask: 0b0000_0010,
};
const CORPORAL_INTUITION: TalentRef = TalentRef {
    layer: 2,
    mask: 0b0000_0001,
};
const STAFF_SERGEANT_INTUITION: TalentRef = TalentRef {
    layer: 3,
    mask: 0b0000_0001,
};
const FIRST_SERGEANT_WILLPOWER: TalentRef = TalentRef {
    layer: 4,
    mask: 0b0000_0001,
};
const ICE_STUN: TalentRef = TalentRef {
    layer: 5,
    mask: 0b0000_0001,
};
const KINDRED_SPIRIT: TalentRef = TalentRef {
    layer: 5,
    mask: 0b0000_0010,
};
const CAPTAIN_RESERVES: TalentRef = TalentRef {
    layer: 6,
    mask: 0b0000_0001,
};
const ELEMENT_SWITCHING: TalentRef = TalentRef {
    layer: 7,
    mask: 0b0000_0001,
};
const SPELLCASTER_KINDRED_SPIRIT: TalentRef = TalentRef {
    layer: 7,
    mask: 0b0000_0010,
};
const BRIGADIER_GENERAL_INTUITION: TalentRef = TalentRef {
    layer: 8,
    mask: 0b0000_0001,
};
const ELEMENTAL_ANGUISH: TalentRef = TalentRef {
    layer: 9,
    mask: 0b0000_0001,
};
const SPECTRAL_PACT: TalentRef = TalentRef {
    layer: 9,
    mask: 0b0000_0010,
};
const FIELD_MARSHAL_INTUITION: TalentRef = TalentRef {
    layer: 10,
    mask: 0b0000_0001,
};
const BARON_WILLPOWER: TalentRef = TalentRef {
    layer: 11,
    mask: 0b0000_0001,
};
const WARLORD_ASCENDANCY: TalentRef = TalentRef {
    layer: 12,
    mask: 0b0000_0001,
};

const CORPORAL_INTUITION_R: TalentRef = TalentRef {
    layer: 2,
    mask: 0b0000_0010,
};
const STAFF_SERGEANT_INTUITION_R: TalentRef = TalentRef {
    layer: 3,
    mask: 0b0000_0010,
};
const FIRST_SERGEANT_WILLPOWER_R: TalentRef = TalentRef {
    layer: 4,
    mask: 0b0000_0010,
};
const CAPTAIN_RESERVES_R: TalentRef = TalentRef {
    layer: 6,
    mask: 0b0000_0010,
};
const BRIGADIER_GENERAL_INTUITION_R: TalentRef = TalentRef {
    layer: 8,
    mask: 0b0000_0010,
};
const FIELD_MARSHAL_INTUITION_R: TalentRef = TalentRef {
    layer: 10,
    mask: 0b0000_0010,
};
const BARON_WILLPOWER_R: TalentRef = TalentRef {
    layer: 11,
    mask: 0b0000_0010,
};
const WARLORD_ASCENDANCY_R: TalentRef = TalentRef {
    layer: 12,
    mask: 0b0000_0010,
};

const CAPTAIN_RESERVE_EFFECTS: &[TalentEffect] = &[TalentEffect::HpManaEndFlat {
    hp: 25,
    mana: 100,
    end: 25,
}];

const WARLORD_EFFECTS: &[TalentEffect] = &[
    TalentEffect::AttributesPercent {
        attrs: &[Attribute::Intuition, Attribute::Willpower],
        percents: &[10, 10],
    },
    TalentEffect::HpManaEndFlat {
        hp: 50,
        mana: 100,
        end: 50,
    },
];

/// Returns whether the packed Harakim talent state includes Ice Stun.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state from `Character::future1`.
///
/// # Returns
///
/// * `true` when the Ice Stun talent is learned.
pub fn has_ice_stun(talents: &[u8; 25]) -> bool {
    is_talent_slot_spent(talents, ICE_STUN)
}

/// Returns whether the packed Harakim talent state includes Element Switching.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state from `Character::future1`.
///
/// # Returns
///
/// * `true` when the Element Switching talent is learned.
pub fn has_element_switching(talents: &[u8; 25]) -> bool {
    is_talent_slot_spent(talents, ELEMENT_SWITCHING)
}

const INTUITION_BOOST_I: TalentNode = TalentNode {
    slot: CORPORAL_INTUITION,
    name: "Intuition Boost I",
    description: "Increase Intuition by 5%.",
    cost: 1,
    prereqs: &[LAVA_BLAST],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Intuition],
        percents: &[5],
    },
};

const INTUITION_BOOST_II: TalentNode = TalentNode {
    slot: STAFF_SERGEANT_INTUITION,
    name: "Intuition Boost II",
    description: "Increase Intuition by an additional 5%.",
    cost: 1,
    prereqs: &[CORPORAL_INTUITION],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Intuition],
        percents: &[5],
    },
};

const WILLPOWER_BOOST_I: TalentNode = TalentNode {
    slot: FIRST_SERGEANT_WILLPOWER,
    name: "Willpower Boost I",
    description: "Increase Willpower by 5%.",
    cost: 1,
    prereqs: &[STAFF_SERGEANT_INTUITION],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Willpower],
        percents: &[5],
    },
};

const RESERVES: TalentNode = TalentNode {
    slot: CAPTAIN_RESERVES,
    name: "Captain Reserves",
    description: "Increase maximum mana by 100, HP by 25, and endurance by 25.",
    cost: 1,
    prereqs: &[ICE_STUN],
    effect: TalentEffect::Composite {
        effects: CAPTAIN_RESERVE_EFFECTS,
    },
};

const INTUITION_BOOST_III: TalentNode = TalentNode {
    slot: BRIGADIER_GENERAL_INTUITION,
    name: "Intuition Boost III",
    description: "Increase Intuition by 5%.",
    cost: 1,
    prereqs: &[ELEMENT_SWITCHING],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Intuition],
        percents: &[5],
    },
};

const INTUITION_BOOST_IV: TalentNode = TalentNode {
    slot: FIELD_MARSHAL_INTUITION,
    name: "Intuition Boost IV",
    description: "Increase Intuition by 5%.",
    cost: 1,
    prereqs: &[ELEMENTAL_ANGUISH],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Intuition],
        percents: &[5],
    },
};

const WILLPOWER_BOOST_II: TalentNode = TalentNode {
    slot: BARON_WILLPOWER,
    name: "Willpower Boost II",
    description: "Increase Willpower by 5%.",
    cost: 1,
    prereqs: &[FIELD_MARSHAL_INTUITION],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Willpower],
        percents: &[5],
    },
};

const WARLORD: TalentNode = TalentNode {
    slot: WARLORD_ASCENDANCY,
    name: "Warlord Ascendancy",
    description: "Increase Intuition and Willpower by 10%, maximum mana by 100, HP by 50, and endurance by 50.",
    cost: 1,
    prereqs: &[BARON_WILLPOWER],
    effect: TalentEffect::Composite {
        effects: WARLORD_EFFECTS,
    },
};

/// The full Harakim talent tree.
///
/// Two strictly linear paths: the left column (mask bit 0) starts at Lava
/// Blast and the right column (mask bit 1) starts at Revenant Conduit. Every
/// node's only prerequisite is the node above it in the same column, so the
/// first pick locks the player into that path. Stat nodes shared by both
/// paths are duplicated into each column via [`TalentNode::at`].
pub static HARAKIM_TREE: TalentTree = TalentTree {
    class: Class::Harakim,
    nodes: &[
        TalentNode {
            slot: LAVA_BLAST,
            name: "Lava Blast",
            description: "Replaces Blast with Lava Blast, which also burns the target over time.",
            cost: 1,
            prereqs: &[],
            effect: TalentEffect::ReplaceSkill {
                from: Skill::Blast,
                to: Skill::LavaBlast,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        TalentNode {
            slot: REVENANT_CONDUIT,
            name: "Revenant Conduit",
            description: "Learn a toggled self-buff that raises your Ghost Companion skill and makes companion damage heal you for 10-50%, at the cost of mana and a steady endurance drain.",
            cost: 1,
            prereqs: &[],
            effect: TalentEffect::GrantSkill {
                skill: Skill::RevenantConduit,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        INTUITION_BOOST_I,
        INTUITION_BOOST_I.at(CORPORAL_INTUITION_R, &[REVENANT_CONDUIT]),
        INTUITION_BOOST_II,
        INTUITION_BOOST_II.at(STAFF_SERGEANT_INTUITION_R, &[CORPORAL_INTUITION_R]),
        WILLPOWER_BOOST_I,
        WILLPOWER_BOOST_I.at(FIRST_SERGEANT_WILLPOWER_R, &[STAFF_SERGEANT_INTUITION_R]),
        TalentNode {
            slot: ICE_STUN,
            name: "Ice Stun",
            description: "Replaces Stun with Ice Stun, which marks targets to burst with ice when they die.",
            cost: 1,
            prereqs: &[FIRST_SERGEANT_WILLPOWER],
            effect: TalentEffect::ReplaceSkill {
                from: Skill::Stun,
                to: Skill::IceStun,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        TalentNode {
            slot: KINDRED_SPIRIT,
            name: "Kindred Spirit",
            description: "Lets you keep a second ghost companion summoned at the same time.",
            cost: 1,
            prereqs: &[FIRST_SERGEANT_WILLPOWER_R],
            effect: TalentEffect::GrantSkill {
                skill: Skill::KindredSpirit,
                // Purely a gate checked by skill_ghost; not meant to be trained further.
                profile: TalentSkillProfile::DEFAULT_NON_MERC
                    .with_max(0)
                    .with_difficulty(0),
            },
        },
        RESERVES,
        RESERVES.at(CAPTAIN_RESERVES_R, &[KINDRED_SPIRIT]),
        TalentNode {
            slot: ELEMENT_SWITCHING,
            name: "Element Switching",
            description: "Alternating elemental spell types can increase damage.",
            cost: 1,
            prereqs: &[CAPTAIN_RESERVES],
            effect: TalentEffect::Passive,
        },
        TalentNode {
            slot: SPELLCASTER_KINDRED_SPIRIT,
            name: "Spellcaster Kindred Spirit",
            description: "Teaches your ghost companions to cast Blast at your enemies.",
            cost: 1,
            prereqs: &[CAPTAIN_RESERVES_R],
            effect: TalentEffect::GrantSkill {
                skill: Skill::SpellcasterKindredSpirit,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        INTUITION_BOOST_III,
        INTUITION_BOOST_III.at(BRIGADIER_GENERAL_INTUITION_R, &[SPELLCASTER_KINDRED_SPIRIT]),
        TalentNode {
            slot: ELEMENTAL_ANGUISH,
            name: "Elemental Anguish",
            description: "Learn Anguish (Earth), an area curse that roots every nearby enemy in place for a few seconds.",
            cost: 1,
            prereqs: &[BRIGADIER_GENERAL_INTUITION],
            effect: TalentEffect::GrantSkill {
                skill: Skill::AnguishEarth,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        TalentNode {
            slot: SPECTRAL_PACT,
            name: "Spectral Pact",
            description: "Learn a self-buff that redirects part of the damage you take to your ghost companions.",
            cost: 1,
            prereqs: &[BRIGADIER_GENERAL_INTUITION_R],
            effect: TalentEffect::GrantSkill {
                skill: Skill::SpectralPact,
                profile: TalentSkillProfile::DEFAULT_NON_MERC,
            },
        },
        INTUITION_BOOST_IV,
        INTUITION_BOOST_IV.at(FIELD_MARSHAL_INTUITION_R, &[SPECTRAL_PACT]),
        WILLPOWER_BOOST_II,
        WILLPOWER_BOOST_II.at(BARON_WILLPOWER_R, &[FIELD_MARSHAL_INTUITION_R]),
        WARLORD,
        WARLORD.at(WARLORD_ASCENDANCY_R, &[BARON_WILLPOWER_R]),
    ],
};
