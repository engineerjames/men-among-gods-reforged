//! Mercenary class talent tree metadata and effects.

use super::{TalentEffect, TalentNode, TalentRef, TalentSkillProfile, TalentTree};
use crate::constants::ItemFlags;
use crate::skills::{Attribute, Skill};
use crate::traits::Class;

// ---- TalentRefs (used both as "this node's slot" and as prereqs) ----

// Layer 1 — root (no-prerequisites)
// This is the more warrior-oriented starting talent.
pub const GUNPOWDER_FLASH: TalentRef = TalentRef {
    layer: 1,
    mask: 0b0000_0010,
};

// This is the more sorcerer-oriented starting talent.
pub const PARASITE: TalentRef = TalentRef {
    layer: 1,
    mask: 0b0000_0001,
};

// Layer 2
/// Packed talent slot for the first mercenary dodge chance bonus.
pub const DODGE_BOOST_1: TalentRef = TalentRef {
    layer: 2,
    mask: 0b0000_0010,
};

const SPELL_BOOST_1: TalentRef = TalentRef {
    layer: 2,
    mask: 0b0000_0001,
};

// Layer 3
/// Packed talent slot for the second mercenary dodge chance bonus.
pub const DODGE_BOOST_2: TalentRef = TalentRef {
    layer: 3,
    mask: 0b0000_0010,
};

const SPELL_BOOST_2: TalentRef = TalentRef {
    layer: 3,
    mask: 0b0000_0001,
};

// Layer 4
const ATTACK_SPEED_BOOST_1: TalentRef = TalentRef {
    layer: 4,
    mask: 0b0000_0010,
};

const DAMAGE_BOOST_1: TalentRef = TalentRef {
    layer: 4,
    mask: 0b0000_0001,
};

// Layer 5
const BLADE_DANCE: TalentRef = TalentRef {
    layer: 5,
    mask: 0b0000_0010,
};

const DELIVER_DEATH: TalentRef = TalentRef {
    layer: 5,
    mask: 0b0000_0001,
};

// Layer 6
const ATTACK_SPEED_BOOST_2: TalentRef = TalentRef {
    layer: 6,
    mask: 0b0000_0010,
};

const DAMAGE_BOOST_2: TalentRef = TalentRef {
    layer: 6,
    mask: 0b0000_0001,
};

// Layer 7
const PROTECTIVE_SPELLS_BOOST_1: TalentRef = TalentRef {
    layer: 7,
    mask: 0b0000_0010,
};

const IMMUN_RESIST_BOOST_1: TalentRef = TalentRef {
    layer: 7,
    mask: 0b0000_0001,
};

// Layer 8
const PROTECTIVE_SPELLS_BOOST_2: TalentRef = TalentRef {
    layer: 8,
    mask: 0b0000_0010,
};

const IMMUN_RESIST_BOOST_2: TalentRef = TalentRef {
    layer: 8,
    mask: 0b0000_0001,
};

// Layer 9
const CRITICAL_STRIKES: TalentRef = TalentRef {
    layer: 9,
    mask: 0b0000_0010,
};

const CONTAGION: TalentRef = TalentRef {
    layer: 9,
    mask: 0b0000_0001,
};

// Layer 10
const STRENGTH_BOOST_1: TalentRef = TalentRef {
    layer: 10,
    mask: 0b0000_0010,
};

const INTELLIGENCE_BOOST_1: TalentRef = TalentRef {
    layer: 10,
    mask: 0b0000_0001,
};

// Layer 11
const STRENGTH_BOOST_2: TalentRef = TalentRef {
    layer: 11,
    mask: 0b0000_0010,
};

const INTELLIGENCE_BOOST_2: TalentRef = TalentRef {
    layer: 11,
    mask: 0b0000_0001,
};

// Layer 12 — capstone, one copy per path
const ALL_SKILLS_BOOST_1: TalentRef = TalentRef {
    layer: 12,
    mask: 0b0000_0010,
};

const ALL_SKILLS_BOOST_1_L: TalentRef = TalentRef {
    layer: 12,
    mask: 0b0000_0001,
};

const CAPSTONE: TalentNode = TalentNode {
    slot: ALL_SKILLS_BOOST_1,
    name: "All Skills Boost I",
    description: "Capstone: increase all of your attributes by 5%.",
    cost: 1,
    prereqs: &[STRENGTH_BOOST_2],
    effect: TalentEffect::AttributesPercent {
        attrs: &[Attribute::Braveness],
        percents: &[25],
    },
};

/// The full mercenary talent tree.
///
/// Two strictly linear paths: the right column (mask bit 1) starts at
/// Gunpowder Flash and the left column (mask bit 0) starts at Parasite. Every
/// node's only prerequisite is the node above it in the same column, so the
/// first pick locks the player into that path.
pub static MERCENARY_TREE: TalentTree = TalentTree {
    class: Class::Mercenary,
    nodes: &[
        // Starting talents shape the character's archetype; extra perks for a
        // path are bundled into its root node via `TalentEffect::Composite`.
        TalentNode {
            slot: GUNPOWDER_FLASH,
            name: "Gunpowder Flash",
            description: "Blind and mildly curse nearby foes with a flash of powder, slowing their attacks and quickening your own attacks and movement; the blast widens as the skill rises. Also teaches Surround Hit and Parry, and lets you wield a dagger in your off-hand.",
            cost: 1,
            prereqs: &[],
            effect: TalentEffect::Composite {
                effects: &[
                    TalentEffect::GrantSkill {
                        skill: Skill::GunpowderFlash,
                        profile: TalentSkillProfile::GUNPOWDER_FLASH,
                    },
                    // Matches the Warrior template's native Surround Hit row
                    // (max 105, difficulty 5) so arching costs nothing extra.
                    TalentEffect::GrantSkill {
                        skill: Skill::SurroundHit,
                        profile: TalentSkillProfile::MERC_SURROUND_HIT,
                    },
                    TalentEffect::GrantSkill {
                        skill: Skill::Parry,
                        profile: TalentSkillProfile::PARRY,
                    },
                    TalentEffect::OffHandWeapons {
                        weapons: ItemFlags::IF_WP_DAGGER,
                    },
                ],
            },
        },
        TalentNode {
            slot: PARASITE,
            name: "Parasite",
            description: "Infest the enemy and any foes beside you with parasites that deal damage over time, heal you for part of it, and spread when a host dies.",
            cost: 1,
            prereqs: &[],
            effect: TalentEffect::GrantSkill {
                skill: Skill::Parasite,
                profile: TalentSkillProfile::PARASITE,
            },
        },
        TalentNode {
            slot: DODGE_BOOST_1,
            name: "Dodge Boost I",
            description: "Increase your dodge chance by 5%.",
            cost: 1,
            prereqs: &[GUNPOWDER_FLASH],
            effect: TalentEffect::DodgeChancePercent { percent: 5 },
        },
        TalentNode {
            slot: SPELL_BOOST_1,
            name: "Spell Boost I",
            description: "Increase the potency of your offensive spells by 5%.",
            cost: 1,
            prereqs: &[PARASITE],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Willpower],
                percents: &[10],
            },
        },
        TalentNode {
            slot: DODGE_BOOST_2,
            name: "Dodge Boost II",
            description: "Increase your dodge chance by an additional 5%.",
            cost: 1,
            prereqs: &[DODGE_BOOST_1],
            effect: TalentEffect::DodgeChancePercent { percent: 5 },
        },
        TalentNode {
            slot: SPELL_BOOST_2,
            name: "Spell Boost II",
            description: "Further increase the potency of your offensive spells by 5%.",
            cost: 1,
            prereqs: &[SPELL_BOOST_1],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Willpower],
                percents: &[15],
            },
        },
        TalentNode {
            slot: ATTACK_SPEED_BOOST_1,
            name: "Attack Speed Boost I",
            description: "Increase your attack speed by 5%.",
            cost: 1,
            prereqs: &[DODGE_BOOST_2],
            effect: TalentEffect::AttackSpeedPercent { percent: 10 },
        },
        TalentNode {
            slot: DAMAGE_BOOST_1,
            name: "Damage Boost I",
            description: "Increase your melee damage by 5%.",
            cost: 1,
            prereqs: &[SPELL_BOOST_2],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength],
                percents: &[10],
            },
        },
        TalentNode {
            slot: BLADE_DANCE,
            name: "Blade Dance",
            description: "Surround Hit secondary strikes deal amplified damage.",
            cost: 1,
            prereqs: &[ATTACK_SPEED_BOOST_1],
            effect: TalentEffect::GrantSkill {
                skill: Skill::BladeDance,
                profile: TalentSkillProfile::BLADE_DANCE,
            },
        },
        TalentNode {
            slot: DELIVER_DEATH,
            name: "Deliver Death",
            description: "A devastating finishing blow against low-health enemies.",
            cost: 1,
            prereqs: &[DAMAGE_BOOST_1],
            effect: TalentEffect::GrantSkill {
                skill: Skill::DeliverDeath,
                profile: TalentSkillProfile::DELIVER_DEATH,
            },
        },
        TalentNode {
            slot: ATTACK_SPEED_BOOST_2,
            name: "Attack Speed Boost II",
            description: "Further increase your attack speed by 5%.",
            cost: 1,
            prereqs: &[BLADE_DANCE],
            effect: TalentEffect::AttackSpeedPercent { percent: 15 },
        },
        TalentNode {
            slot: DAMAGE_BOOST_2,
            name: "Damage Boost II",
            description: "Further increase your melee damage by 5%.",
            cost: 1,
            prereqs: &[DELIVER_DEATH],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength],
                percents: &[15],
            },
        },
        TalentNode {
            slot: PROTECTIVE_SPELLS_BOOST_1,
            name: "Protective Spells Boost I",
            description: "Increase the potency of your protective spells by 5%.",
            cost: 1,
            prereqs: &[ATTACK_SPEED_BOOST_2],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Willpower],
                percents: &[10],
            },
        },
        TalentNode {
            slot: IMMUN_RESIST_BOOST_1,
            name: "Immunity & Resistance Boost I",
            description: "Increase your immunity and resistance by 5%.",
            cost: 1,
            prereqs: &[DAMAGE_BOOST_2],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Braveness],
                percents: &[10],
            },
        },
        TalentNode {
            slot: PROTECTIVE_SPELLS_BOOST_2,
            name: "Protective Spells Boost II",
            description: "Further increase the potency of your protective spells by 5%.",
            cost: 1,
            prereqs: &[PROTECTIVE_SPELLS_BOOST_1],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Willpower],
                percents: &[15],
            },
        },
        TalentNode {
            slot: IMMUN_RESIST_BOOST_2,
            name: "Immunity & Resistance Boost II",
            description: "Further increase your immunity and resistance by 5%.",
            cost: 1,
            prereqs: &[IMMUN_RESIST_BOOST_1],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Braveness],
                percents: &[15],
            },
        },
        TalentNode {
            slot: CRITICAL_STRIKES,
            name: "Critical Strikes",
            description: "Unlock a chance for physical attacks to land a critical strike.",
            cost: 1,
            prereqs: &[PROTECTIVE_SPELLS_BOOST_2],
            effect: TalentEffect::CriticalStrike {
                chance_percent: 5,
                damage_percent: 250,
            },
        },
        TalentNode {
            slot: CONTAGION,
            name: "Contagion",
            description: "Replaces Curse, applying both Curse and a virulent infection.",
            cost: 1,
            prereqs: &[IMMUN_RESIST_BOOST_2],
            effect: TalentEffect::ReplaceSkill {
                from: Skill::Curse,
                to: Skill::Contagion,
                profile: TalentSkillProfile::CONTAGION,
            },
        },
        TalentNode {
            slot: STRENGTH_BOOST_1,
            name: "Strength Boost I",
            description: "Increase your Strength attribute by 10%.",
            cost: 1,
            prereqs: &[CRITICAL_STRIKES],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength],
                percents: &[10],
            },
        },
        TalentNode {
            slot: INTELLIGENCE_BOOST_1,
            name: "Intuition Boost I",
            description: "Increase your Intuition attribute by 10%.",
            cost: 1,
            prereqs: &[CONTAGION],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Intuition],
                percents: &[10],
            },
        },
        TalentNode {
            slot: STRENGTH_BOOST_2,
            name: "Strength Boost II",
            description: "Further increase your Strength attribute by 10%.",
            cost: 1,
            prereqs: &[STRENGTH_BOOST_1],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength],
                percents: &[10],
            },
        },
        TalentNode {
            slot: INTELLIGENCE_BOOST_2,
            name: "Intuition Boost II",
            description: "Further increase your Intuition attribute by 10%.",
            cost: 1,
            prereqs: &[INTELLIGENCE_BOOST_1],
            effect: TalentEffect::AttributesPercent {
                attrs: &[Attribute::Intuition],
                percents: &[10],
            },
        },
        CAPSTONE,
        CAPSTONE.at(ALL_SKILLS_BOOST_1_L, &[INTELLIGENCE_BOOST_2]),
    ],
};
