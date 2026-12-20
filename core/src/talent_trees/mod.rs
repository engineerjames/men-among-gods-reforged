//! Shared talent-tree metadata used by both the server and the client.
//!
//! The persistence layout (packed into `Character::future1`) and the
//! per-class node tables live here so the client can render a tree
//! without depending on server-only effect dispatch.  The server crate
//! layers on top of these definitions an effect table that is invoked
//! whenever a node is learned.
//!
//! Persistence layout (`future1: [u8; 25]`):
//!
//! * `future1[0]` — unspent talent points (0..=255).
//! * `future1[1..24]` — one byte per talent layer; each of the 8 bits
//!   in a byte represents a single node in that layer.

use crate::constants::ItemFlags;
use crate::skills::{Attribute, MAX_SKILLS, Skill, SkillIndex};

use crate::traits::Class;

pub mod harakim;
pub mod mercenary;
pub mod seyan_du;
pub mod templar;

/// Index of the unspent-points byte in the packed talent-tree array.
pub const TALENT_POINTS_INDEX: usize = 0;

/// First byte index that represents a talent layer (inclusive).
pub const TALENT_LAYER_START: usize = 1;

/// One past the last valid talent-layer byte index (exclusive).
pub const TALENT_LAYER_END: usize = 24;

/// Maximum number of layer bytes available for talent storage
/// (`TALENT_LAYER_END - TALENT_LAYER_START`).
pub const TALENT_LAYER_COUNT: usize = TALENT_LAYER_END - TALENT_LAYER_START;

/// A reference to a node by its packed `(layer, mask)` slot.
///
/// Used in the `prereqs` slice on [`TalentNode`] to identify the nodes that
/// gate a node. Talent progression allows one pick per layer, and a node is
/// only reachable from one of its listed prerequisites, which locks a player
/// into the vertical path they chose.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TalentRef {
    /// Layer index in `future1`, in `TALENT_LAYER_START..TALENT_LAYER_END`.
    pub layer: u8,
    /// Single-bit mask within the layer byte.
    pub mask: u8,
}

impl TalentRef {
    /// Creates a talent slot reference from wire payload bytes.
    ///
    /// # Arguments
    ///
    /// * `layer` - Talent layer byte index.
    /// * `mask` - Single-bit node mask within the layer.
    ///
    /// # Returns
    ///
    /// * `Ok(slot)` when `layer` is in range and `mask` has one bit set.
    /// * `Err(reason)` when either byte is invalid.
    pub fn from_wire(layer: u8, mask: u8) -> Result<Self, String> {
        let slot = Self { layer, mask };
        if !slot.has_valid_layer() {
            return Err("Invalid talent layer".to_owned());
        }
        if !slot.has_valid_mask() {
            return Err("Talent mask must have exactly one bit set".to_owned());
        }
        Ok(slot)
    }

    /// Returns whether this slot's layer is valid for talent storage.
    ///
    /// # Returns
    ///
    /// * `true` if `layer` is in `TALENT_LAYER_START..TALENT_LAYER_END`.
    /// * `false` otherwise.
    pub fn has_valid_layer(self) -> bool {
        (TALENT_LAYER_START..TALENT_LAYER_END).contains(&(self.layer as usize))
    }

    /// Returns whether this slot's mask identifies exactly one bit.
    ///
    /// # Returns
    ///
    /// * `true` if `mask` has exactly one bit set.
    /// * `false` otherwise.
    pub fn has_valid_mask(self) -> bool {
        self.mask.count_ones() == 1
    }
}

/// Per-talent tuning for a skill row that a talent grants or replaces into.
///
/// Talent-owned skills occupy reserved slots that no character template
/// declares, so their `BaseValue`, `MaxValue` and `RaiseDifficulty` have to be
/// authored alongside the talent node itself. Each grant/replace node carries
/// one of these so individual abilities can be tuned independently instead of
/// sharing a single hard-coded default.
///
/// Start from [`TalentSkillProfile::DEFAULT_NON_MERC`] (or
/// [`TalentSkillProfile::DEFAULT_MERC`]) and refine it with the
/// `const fn` builders so tree tables stay `static`:
///
/// ```ignore
/// use core::talent_trees::TalentSkillProfile;
///
/// const PROFILE: TalentSkillProfile =
///     TalentSkillProfile::DEFAULT_NON_MERC.with_max(60).with_difficulty(8);
/// assert_eq!(PROFILE.max_value, 60);
/// assert_eq!(PROFILE.raise_difficulty, 8);
/// assert_eq!(PROFILE.base, TalentSkillProfile::DEFAULT_NON_MERC.base);
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TalentSkillProfile {
    /// Minimum base value the skill row holds once the talent is learned.
    ///
    /// Existing higher investment is always preserved; this is a floor, not
    /// an assignment.
    pub base: u16,
    /// `MaxValue` written to the skill row, capping how far it can be raised.
    ///
    /// A `MaxValue` of `0` caps progression at the granted base value.
    pub max_value: u16,
    /// `RaiseDifficulty` written to the skill row.
    ///
    /// `0` means "not raisable", `1` is easy and `10` is hard, matching
    /// [`crate::skills::SkillIndex::RaiseDifficulty`]. This must never be left
    /// at zero for a skill the player is expected to train.
    pub raise_difficulty: u16,
}

impl TalentSkillProfile {
    pub const DEFAULT_NON_MERC: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 5,
    };

    pub const DEFAULT_MERC: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 3,
    };

    ///
    /// Templar
    ///

    pub const TEMPLAR_MEDITATE: Self = Self {
        base: 5,
        max_value: 60,
        raise_difficulty: 8,
    };

    pub const THUNDEROUS_FURY: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const INNER_STRENGTH: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const SUNS_BLESSING: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const SEEING_RED: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const GASH: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const RAINS_OF_RENEWAL: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    ///
    /// Harakim
    ///

    pub const LAVA_BLAST: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const ELEMENTAL_ANGUISH: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const KINDRED_SPIRIT: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const SPECTRAL_PACT: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const ICE_STUN: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    pub const REVENANT_CONDUIT: Self = Self {
        base: 1,
        max_value: 120,
        raise_difficulty: 3,
    };

    ///
    /// Mercenary
    ///

    pub const GUNPOWDER_FLASH: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    /// Parry passive granted with Gunpowder Flash; trains to 105 like the
    /// other Mercenary talent skills.
    pub const PARRY: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    pub const MERC_SURROUND_HIT: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    pub const PARASITE: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    pub const BLADE_DANCE: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    pub const DELIVER_DEATH: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    pub const CONTAGION: Self = Self {
        base: 1,
        max_value: 105,
        raise_difficulty: 5,
    };

    /// Returns a copy of this profile with a different granted base value.
    ///
    /// # Arguments
    ///
    /// * `base` - Minimum base value after the talent is learned.
    ///
    /// # Returns
    ///
    /// * The same profile with [`Self::base`] replaced.
    pub const fn with_base(self, base: u16) -> Self {
        Self { base, ..self }
    }

    /// Returns a copy of this profile with a different max value.
    ///
    /// # Arguments
    ///
    /// * `max_value` - Cap the skill can be raised to.
    ///
    /// # Returns
    ///
    /// * The same profile with [`Self::max_value`] replaced.
    pub const fn with_max(self, max_value: u16) -> Self {
        Self { max_value, ..self }
    }

    /// Returns a copy of this profile with a different raise difficulty.
    ///
    /// # Arguments
    ///
    /// * `raise_difficulty` - Per-level cost multiplier, `1` easy … `10` hard.
    ///
    /// # Returns
    ///
    /// * The same profile with [`Self::raise_difficulty`] replaced.
    pub const fn with_difficulty(self, raise_difficulty: u16) -> Self {
        Self {
            raise_difficulty,
            ..self
        }
    }
}

impl Default for TalentSkillProfile {
    fn default() -> Self {
        Self::DEFAULT_NON_MERC
    }
}

/// The set of mutations a learned talent can apply.
///
/// List-form variants (`SkillsFlat`, `SkillsPercent`, `AttributesFlat`,
/// `AttributesPercent`) take parallel slices of equal length: the first slice
/// is the targets to bonus, and the second slice is the per-target bonus
/// amount or percent. A single-element list is the natural way to express a
/// bonus to one stat. Length mismatches are rejected by both structural tests
/// and a runtime assertion in [`accumulate_stat_bonus`].
#[derive(Copy, Clone, Debug)]
pub enum TalentEffect {
    /// Learned talent has runtime behavior checked directly by server systems.
    Passive,
    /// Add a flat amount to one or more skills' base values.
    SkillsFlat {
        /// Target skills.
        skills: &'static [Skill],
        /// Per-skill flat bonus amount; same length as `skills`.
        amounts: &'static [u8],
    },
    /// Add a percent of the current base to one or more skills' base values.
    SkillsPercent {
        /// Target skills.
        skills: &'static [Skill],
        /// Per-skill percent bonus; same length as `skills`.
        percents: &'static [i32],
    },
    /// Add a flat amount to one or more attributes' base values.
    AttributesFlat {
        /// Target attributes.
        attrs: &'static [Attribute],
        /// Per-attribute flat bonus amount; same length as `attrs`.
        amounts: &'static [u8],
    },
    /// Add a percent of the current base to one or more attributes' base values.
    AttributesPercent {
        /// Target attributes.
        attrs: &'static [Attribute],
        /// Per-attribute percent bonus; same length as `attrs`.
        percents: &'static [i32],
    },
    /// Add `percent`% dodge chance to the character's total.
    DodgeChancePercent { percent: i32 },
    /// Add `percent`% to the aggregated armor value.
    ArmorPercent { percent: i32 },
    /// Add `percent`% to the aggregated weapon value.
    WeaponPercent { percent: i32 },
    /// Add a flat amount to HP, mana, and/or endurance maxima.
    ///
    /// Each component is independent; any may be `0` to leave that pool
    /// unchanged. Negative values reduce the pool and are naturally
    /// bounded by the existing per-pool clamps in `really_update_char`.
    HpManaEndFlat {
        /// Flat HP bonus added to the character's max HP pool.
        hp: i32,
        /// Flat mana bonus added to the character's max mana pool.
        mana: i32,
        /// Flat endurance bonus added to the character's max endurance pool.
        end: i32,
    },
    /// Grant a previously-unknown skill, or raise it to the profile's base.
    GrantSkill {
        /// Skill to grant or raise.
        skill: Skill,
        /// Base value floor, max value and raise difficulty for the row.
        profile: TalentSkillProfile,
    },
    /// Replace one learned skill with another while preserving investment.
    ReplaceSkill {
        /// Skill removed while the talent is learned.
        from: Skill,
        /// Skill made available while the talent is learned.
        to: Skill,
        /// Base value floor, max value and raise difficulty applied to `to`.
        ///
        /// The max value and raise difficulty always come from here; they are
        /// never inherited from `from`. Base value carried over from `from` is
        /// preserved when it exceeds [`TalentSkillProfile::base`].
        profile: TalentSkillProfile,
    },
    /// Apply several effects from one learned node.
    Composite {
        /// Nested effects applied as though each were learned separately.
        effects: &'static [TalentEffect],
    },
    /// Passive effect that triggers after landed primary physical attacks.
    PrimaryHitProc {
        /// Passive proc configuration.
        proc: TalentPrimaryHitProc,
    },
    /// Add `percent`% to HP, endurance, and/or mana regeneration rate.
    ///
    /// Each component is independent; any may be `0` to leave that pool's
    /// regeneration rate unchanged.
    RegenPercent {
        /// HP regeneration percent bonus.
        hp: i32,
        /// Endurance regeneration percent bonus.
        end: i32,
        /// Mana regeneration percent bonus.
        mana: i32,
    },
    /// Reduce a spell target's effective resist/immunity by `percent`%.
    SpellPenetrationPercent {
        /// Percent reduction applied to the target's `SK_RESIST`/`SK_IMMUN`.
        percent: i32,
    },
    /// Grant a chance for physical attacks to deal amplified damage.
    CriticalStrike {
        /// Chance out of 100 that a landed physical attack crits.
        chance_percent: i32,
        /// Damage multiplier applied on a crit, in percent (e.g. `250` = 2.5x).
        damage_percent: i32,
    },
    /// Add `percent`% to walking movement speed only (attack cadence unaffected).
    MovementSpeedPercent {
        /// Percent bonus applied to the movement speed derivation.
        percent: i32,
    },
    /// Add `percent`% to attack/action cadence only (walking speed unaffected).
    AttackSpeedPercent {
        /// Percent bonus applied to the attack/action speed derivation.
        percent: i32,
    },
    /// Allow one-handed weapons of the given types in the off-hand (shield) slot.
    OffHandWeapons {
        /// Weapon-type flags (e.g. [`ItemFlags::IF_WP_DAGGER`]) accepted off-hand.
        weapons: ItemFlags,
    },
}

/// Passive effect that can trigger from a character's landed primary attack.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TalentPrimaryHitProc {
    /// Number of qualifying landed primary attacks required per trigger.
    pub every_hits: u8,
    /// Effect to apply when the hit count reaches [`Self::every_hits`].
    pub kind: TalentPrimaryHitProcKind,
}

/// The runtime action performed by a primary-hit talent proc.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TalentPrimaryHitProcKind {
    /// Heal the attacker by the given amount of HP.
    HealSelfHp {
        /// Whole HP restored to the attacker.
        hp: i32,
    },
    /// Deal extra damage to the primary defender.
    DamageTarget {
        /// Damage amount passed through the normal damage routine.
        damage: i32,
    },
}

/// Class-agnostic, effect-agnostic description of one talent node.
///
/// All fields are `'static` so per-class tables can be `const`/`static`
/// values stored in read-only memory.
#[derive(Copy, Clone, Debug)]
pub struct TalentNode {
    /// Packed talent slot used for persistence and wire identity.
    pub slot: TalentRef,
    /// Display name shown on the talent button.
    pub name: &'static str,
    /// Tooltip / long-form description.
    pub description: &'static str,
    /// Cost in talent points to learn this node.  Currently always `1`.
    pub cost: u8,
    /// Prior-layer nodes that gate this node. An empty slice means the node
    /// is a root. When multiple entries are present, they represent alternate
    /// picks in the same prerequisite layer, not a requirement to learn all of
    /// them.
    pub prereqs: &'static [TalentRef],
    /// Runtime effect applied by this node.
    pub effect: TalentEffect,
}

impl TalentNode {
    /// Copies this node into another slot with its own prerequisites.
    ///
    /// Used to give each vertical path its own copy of a shared talent so the
    /// paths stay strictly linear.
    ///
    /// # Arguments
    ///
    /// * `slot` - Slot of the copy.
    /// * `prereqs` - Prerequisites of the copy.
    ///
    /// # Returns
    ///
    /// * The node with `slot` and `prereqs` replaced.
    pub const fn at(self, slot: TalentRef, prereqs: &'static [TalentRef]) -> Self {
        Self {
            slot,
            prereqs,
            ..self
        }
    }
}

/// Accumulated talent stat bonuses for one character recompute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TalentStatBonuses {
    /// Attribute bonuses indexed by [`Attribute`] discriminant.
    pub attrib: [i32; 5],
    /// Skill bonuses indexed by canonical [`Skill`] discriminant.
    pub skill: [i32; MAX_SKILLS],
    /// Dodge chance bonuses from talents, in percent.
    pub dodge: i32,
    /// Armor value bonus from talents, in percent of aggregated AV.
    pub armor_percent: i32,
    /// Weapon value bonus from talents, in percent of aggregated WV.
    pub weapon_percent: i32,
    /// Flat HP bonus from talents, added to the max HP pool.
    pub hp_flat: i32,
    /// Flat mana bonus from talents, added to the max mana pool.
    pub mana_flat: i32,
    /// Flat endurance bonus from talents, added to the max endurance pool.
    pub end_flat: i32,
    /// HP regeneration rate bonus from talents, in percent.
    pub hp_regen_percent: i32,
    /// Endurance regeneration rate bonus from talents, in percent.
    pub end_regen_percent: i32,
    /// Mana regeneration rate bonus from talents, in percent.
    pub mana_regen_percent: i32,
    /// Spell penetration bonus from talents, in percent.
    pub spell_penetration_percent: i32,
    /// Critical strike chance from talents, out of 100.
    pub crit_chance_percent: i32,
    /// Critical strike damage multiplier from talents, in percent.
    pub crit_damage_percent: i32,
    /// Movement speed bonus from talents, in percent.
    pub movement_speed_percent: i32,
    /// Attack/action speed bonus from talents, in percent.
    pub attack_speed_percent: i32,
}

impl Default for TalentStatBonuses {
    fn default() -> Self {
        Self {
            attrib: [0; 5],
            skill: [0; MAX_SKILLS],
            dodge: 0,
            armor_percent: 0,
            weapon_percent: 0,
            hp_flat: 0,
            mana_flat: 0,
            end_flat: 0,
            hp_regen_percent: 0,
            end_regen_percent: 0,
            mana_regen_percent: 0,
            spell_penetration_percent: 0,
            crit_chance_percent: 0,
            crit_damage_percent: 0,
            movement_speed_percent: 0,
            attack_speed_percent: 0,
        }
    }
}

/// A complete per-class talent tree.
#[derive(Copy, Clone, Debug)]
pub struct TalentTree {
    /// The class this tree belongs to.
    pub class: Class,
    /// Flat list of every node in the tree.
    pub nodes: &'static [TalentNode],
}

/// Look up the talent tree for a given class.
///
/// Returns `None` for classes that do not have a tree defined yet.
///
/// # Arguments
///
/// * `class` - The character's class.
///
/// # Returns
///
/// * `Some(tree)` if the class has a registered tree.
/// * `None` otherwise.
pub fn tree_for(class: Class) -> Option<&'static TalentTree> {
    match class {
        Class::Harakim => Some(&harakim::HARAKIM_TREE),
        Class::ArchHarakim => Some(&harakim::HARAKIM_TREE),
        Class::Mercenary => Some(&mercenary::MERCENARY_TREE),
        Class::Warrior => Some(&mercenary::MERCENARY_TREE),
        Class::Sorcerer => Some(&mercenary::MERCENARY_TREE),
        Class::SeyanDu => Some(&seyan_du::SEYAN_DU_TREE),
        Class::Templar => Some(&templar::TEMPLAR_TREE),
        Class::ArchTemplar => Some(&templar::TEMPLAR_TREE),
        _ => None,
    }
}

/// Find a node within a tree by its packed slot.
///
/// Linear search; trees are tiny (≤ 184 nodes by storage limit).
///
/// # Arguments
///
/// * `tree` - Tree to search.
/// * `slot` - Node slot to match.
///
/// # Returns
///
/// * `Some(&node)` if a node with `slot` is present in `tree`.
/// * `None` otherwise.
pub fn find_node(tree: &'static TalentTree, slot: TalentRef) -> Option<&'static TalentNode> {
    tree.nodes.iter().find(|n| n.slot == slot)
}

/// Read the number of unspent talent points from the packed array.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
///
/// # Returns
///
/// * The value of `talents[TALENT_POINTS_INDEX]`.
pub fn available_talent_points(talents: &[u8; 25]) -> u8 {
    talents[TALENT_POINTS_INDEX]
}

/// Count how many talent points have been spent across every layer.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
///
/// # Returns
///
/// * Sum of set bits across `talents[TALENT_LAYER_START..TALENT_LAYER_END]`.
pub fn total_points_spent(talents: &[u8; 25]) -> u32 {
    talents[TALENT_LAYER_START..TALENT_LAYER_END]
        .iter()
        .map(|b| b.count_ones())
        .sum()
}

/// Check whether a specific talent slot is currently unlocked.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
/// * `talent_mask` - Single-bit mask of the node being queried.
/// * `talent_layer` - Layer/rank index in
///   `TALENT_LAYER_START..TALENT_LAYER_END`.
///
/// # Returns
///
/// * `true` if `talent_layer` is valid, `talent_mask` is non-zero, and
///   all of its bits are set in `talents[talent_layer]`.
/// * `false` otherwise.
pub fn is_talent_spent(talents: &[u8; 25], talent_mask: u8, talent_layer: usize) -> bool {
    if !(TALENT_LAYER_START..TALENT_LAYER_END).contains(&talent_layer) {
        return false;
    }
    talent_mask != 0 && talents[talent_layer] & talent_mask == talent_mask
}

/// Check whether a specific talent slot is currently unlocked.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
/// * `slot` - Talent slot being queried.
///
/// # Returns
///
/// * `true` if the slot is valid and learned.
/// * `false` otherwise.
pub fn is_talent_slot_spent(talents: &[u8; 25], slot: TalentRef) -> bool {
    is_talent_spent(talents, slot.mask, slot.layer as usize)
}

/// Check whether any talent is already learned in a layer.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
/// * `talent_layer` - Layer/rank index in
///   `TALENT_LAYER_START..TALENT_LAYER_END`.
///
/// # Returns
///
/// * `true` if `talent_layer` is valid and any bit is set in that layer.
/// * `false` otherwise.
pub fn is_talent_layer_spent(talents: &[u8; 25], talent_layer: usize) -> bool {
    (TALENT_LAYER_START..TALENT_LAYER_END).contains(&talent_layer) && talents[talent_layer] != 0
}

/// Check whether a node's prerequisite edge is satisfied.
///
/// A node with no prereqs is a root. A non-root node is available only once
/// one of the specific nodes listed in its `prereqs` has been learned, so a
/// player who picks one vertical path is locked into it and cannot hop to a
/// sibling path's next node.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
/// * `node` - Node whose prerequisite gate should be evaluated.
///
/// # Returns
///
/// * `true` if the node is a root or any listed prerequisite is learned.
/// * `false` otherwise.
pub fn talent_prereqs_met(talents: &[u8; 25], node: &TalentNode) -> bool {
    node.prereqs.is_empty()
        || node
            .prereqs
            .iter()
            .any(|p| is_talent_slot_spent(talents, *p))
}

/// Spend a single talent point on one node in a specific slot.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state.
/// * `slot` - Slot of the node being unlocked.
///
/// # Returns
///
/// * `Ok(())` if the point was spent.
/// * `Err` describing the rejection reason.
pub fn apply_talent_point(talents: &mut [u8; 25], slot: TalentRef) -> Result<(), String> {
    if !slot.has_valid_layer() {
        return Err("Invalid talent layer".to_owned());
    }

    if !slot.has_valid_mask() {
        return Err("Talent mask must have exactly one bit set".to_owned());
    }

    let talent_layer = slot.layer as usize;
    if talents[talent_layer] & slot.mask != 0 {
        return Err("Talent already learned".to_owned());
    }

    if is_talent_layer_spent(talents, talent_layer) {
        return Err("A talent is already learned in this layer".to_owned());
    }

    if talents[TALENT_POINTS_INDEX] < 1 {
        return Err("Not enough points to spend".to_owned());
    }

    talents[TALENT_POINTS_INDEX] -= 1;
    talents[talent_layer] |= slot.mask;

    Ok(())
}

/// Refund every spent talent point back into the unspent-points pool.
///
/// All layer bytes are cleared and the count of previously-set bits is
/// added back into `talents[0]`, saturating at `u8::MAX`.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state to reset in place.
pub fn reset_talent_points(talents: &mut [u8; 25]) {
    let mut refunded_points: u32 = 0;
    for byte in talents
        .iter_mut()
        .take(TALENT_LAYER_END)
        .skip(TALENT_LAYER_START)
    {
        refunded_points += byte.count_ones();
        *byte = 0;
    }
    let refund = u8::try_from(refunded_points).unwrap_or(u8::MAX);
    talents[TALENT_POINTS_INDEX] = talents[TALENT_POINTS_INDEX].saturating_add(refund);
}

/// Grant additional unspent talent points to the player's pool.
///
/// Saturates at `u8::MAX`.
///
/// # Arguments
///
/// * `talents` - Packed talent-tree state to update in place.
/// * `amount` - Number of points to add to `talents[0]`.
pub fn grant_talent_points(talents: &mut [u8; 25], amount: u8) {
    talents[TALENT_POINTS_INDEX] = talents[TALENT_POINTS_INDEX].saturating_add(amount);
}

/// Calculate all stat bonuses granted by currently learned talents.
///
/// # Arguments
///
/// * `kindred` - Character kindred bits used to resolve the class tree.
/// * `talents` - Packed talent-tree state from the character record.
/// * `attrib` - Current attribute rows for base-value lookup.
/// * `skill` - Current skill rows for base-value lookup.
///
/// # Returns
///
/// * Accumulated attribute and skill bonuses from learned stat talents.
pub fn talent_stat_bonuses(
    kindred: i32,
    talents: &[u8; 25],
    attrib: &[[u16; SkillIndex::MaxIndex as usize]; 5],
    skill: &[[u16; SkillIndex::MaxIndex as usize]; MAX_SKILLS],
) -> TalentStatBonuses {
    let class = Class::from(kindred);
    let Some(tree) = tree_for(class) else {
        return TalentStatBonuses::default();
    };

    let mut bonuses = TalentStatBonuses::default();

    for node in tree.nodes {
        if !is_talent_slot_spent(talents, node.slot) {
            continue;
        }
        accumulate_stat_bonus(node.effect, attrib, skill, &mut bonuses);
    }

    bonuses
}

/// Calculate dodge chance bonuses granted by currently learned talents.
///
/// Only learned talent nodes whose effect is [`TalentEffect::DodgeChancePercent`]
/// contribute to the returned value. Characters without a registered talent
/// tree, or without any learned dodge talents, receive no bonus.
///
/// # Arguments
///
/// * `class` - Character class used to resolve the talent tree.
/// * `talents` - Packed talent-tree state from the character record.
///
/// # Returns
///
/// * Accumulated dodge chance bonus from learned talents, in percent.
pub fn talent_dodge_bonuses(class: Class, talents: &[u8; 25]) -> i32 {
    let Some(tree) = tree_for(class) else {
        log::warn!(
            "No talent tree registered for class {:?}; no talent bonuses will be applied",
            class
        );
        return 0;
    };

    let mut bonus_percent = 0;

    for node in tree.nodes {
        if !is_talent_slot_spent(talents, node.slot) {
            continue;
        }
        if let TalentEffect::DodgeChancePercent { percent } = node.effect {
            bonus_percent += percent;
        }
    }

    bonus_percent
}

/// Returns the learned primary-hit passive proc for a character, if any.
///
/// If multiple proc talents are learned, the first matching node in tree order
/// wins. Current trees expose these as mutually exclusive same-layer choices.
///
/// # Arguments
///
/// * `class` - Character class used to resolve the talent tree.
/// * `talents` - Packed talent-tree state from the character record.
///
/// # Returns
///
/// * `Some(proc)` when a learned talent grants a primary-hit proc.
/// * `None` otherwise.
pub fn talent_primary_hit_proc(class: Class, talents: &[u8; 25]) -> Option<TalentPrimaryHitProc> {
    let tree = tree_for(class)?;

    for node in tree.nodes {
        if !is_talent_slot_spent(talents, node.slot) {
            continue;
        }
        if let Some(proc) = primary_hit_proc_from_effect(node.effect) {
            return Some(proc);
        }
    }

    None
}

/// Finds a primary-hit proc in an effect, including nested composite effects.
///
/// # Arguments
///
/// * `effect` - Effect to inspect.
///
/// # Returns
///
/// * `Some(proc)` when the effect grants a primary-hit passive.
/// * `None` otherwise.
fn primary_hit_proc_from_effect(effect: TalentEffect) -> Option<TalentPrimaryHitProc> {
    match effect {
        TalentEffect::PrimaryHitProc { proc } => Some(proc),
        TalentEffect::Composite { effects } => effects
            .iter()
            .find_map(|effect| primary_hit_proc_from_effect(*effect)),
        TalentEffect::Passive
        | TalentEffect::SkillsFlat { .. }
        | TalentEffect::SkillsPercent { .. }
        | TalentEffect::AttributesFlat { .. }
        | TalentEffect::AttributesPercent { .. }
        | TalentEffect::DodgeChancePercent { .. }
        | TalentEffect::ArmorPercent { .. }
        | TalentEffect::WeaponPercent { .. }
        | TalentEffect::HpManaEndFlat { .. }
        | TalentEffect::GrantSkill { .. }
        | TalentEffect::ReplaceSkill { .. }
        | TalentEffect::RegenPercent { .. }
        | TalentEffect::SpellPenetrationPercent { .. }
        | TalentEffect::CriticalStrike { .. }
        | TalentEffect::MovementSpeedPercent { .. }
        | TalentEffect::AttackSpeedPercent { .. }
        | TalentEffect::OffHandWeapons { .. } => None,
    }
}

/// Returns the weapon types a character's learned talents allow off-hand.
///
/// # Arguments
///
/// * `class` - Character class used to resolve the talent tree.
/// * `talents` - Packed talent-tree state from the character record.
///
/// # Returns
///
/// * Union of every learned [`TalentEffect::OffHandWeapons`] weapon flag;
///   empty when no learned talent grants off-hand weapons.
pub fn talent_off_hand_weapons(class: Class, talents: &[u8; 25]) -> ItemFlags {
    let Some(tree) = tree_for(class) else {
        return ItemFlags::empty();
    };

    tree.nodes
        .iter()
        .filter(|node| is_talent_slot_spent(talents, node.slot))
        .fold(ItemFlags::empty(), |acc, node| {
            acc | off_hand_weapons_from_effect(node.effect)
        })
}

/// Finds off-hand weapon flags in an effect, including nested composites.
///
/// # Arguments
///
/// * `effect` - Effect to inspect.
///
/// # Returns
///
/// * The weapon flags the effect allows off-hand, or empty.
fn off_hand_weapons_from_effect(effect: TalentEffect) -> ItemFlags {
    match effect {
        TalentEffect::OffHandWeapons { weapons } => weapons,
        TalentEffect::Composite { effects } => {
            effects.iter().fold(ItemFlags::empty(), |acc, effect| {
                acc | off_hand_weapons_from_effect(*effect)
            })
        }
        _ => ItemFlags::empty(),
    }
}

/// Skill rows that a character's currently learned talents own.
///
/// Talent-granted skills live in reserved skill slots that no character
/// template declares, so any code path that re-stamps a character's skill
/// rows from its template must consult this to avoid destroying them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TalentSkillOwnership {
    /// Skill rows a learned talent granted, or replaced *into*.
    ///
    /// Their base value, max value and raise difficulty are owned by the
    /// talent system and must not be overwritten with template defaults.
    pub granted: [bool; MAX_SKILLS],
    /// Skill rows a learned [`TalentEffect::ReplaceSkill`] removed.
    ///
    /// These must stay empty while the talent is learned; re-adding them
    /// from a template would leave the character holding both halves of a
    /// replacement pair.
    pub replaced: [bool; MAX_SKILLS],
    /// Per-row [`TalentSkillProfile`] declared by the granting talent node.
    ///
    /// Populated for exactly the rows flagged in [`Self::granted`]. When two
    /// learned nodes grant the same row, the last one wins.
    pub granted_profiles: [Option<TalentSkillProfile>; MAX_SKILLS],
}

impl Default for TalentSkillOwnership {
    fn default() -> Self {
        Self {
            granted: [false; MAX_SKILLS],
            replaced: [false; MAX_SKILLS],
            granted_profiles: [None; MAX_SKILLS],
        }
    }
}

impl TalentSkillOwnership {
    /// Returns whether the talent system owns the given skill row.
    ///
    /// # Arguments
    ///
    /// * `skill` - Canonical skill index.
    ///
    /// # Returns
    ///
    /// * `true` when a learned talent granted or replaced into `skill`.
    pub fn is_granted(&self, skill: usize) -> bool {
        self.granted.get(skill).copied().unwrap_or(false)
    }

    /// Returns whether a learned talent removed the given skill row.
    ///
    /// # Arguments
    ///
    /// * `skill` - Canonical skill index.
    ///
    /// # Returns
    ///
    /// * `true` when a learned [`TalentEffect::ReplaceSkill`] cleared `skill`.
    pub fn is_replaced(&self, skill: usize) -> bool {
        self.replaced.get(skill).copied().unwrap_or(false)
    }

    /// Returns the profile the granting talent declared for a skill row.
    ///
    /// # Arguments
    ///
    /// * `skill` - Canonical skill index.
    ///
    /// # Returns
    ///
    /// * `Some(profile)` when a learned talent granted or replaced into
    ///   `skill`.
    /// * `None` when no learned talent owns the row.
    pub fn profile_for(&self, skill: usize) -> Option<TalentSkillProfile> {
        self.granted_profiles.get(skill).copied().flatten()
    }
}

/// Collect the skill rows owned by a character's learned talents.
///
/// # Arguments
///
/// * `class` - Character class, used to select the talent tree.
/// * `talents` - Packed talent bytes (`Character::future1`).
///
/// # Returns
///
/// * Ownership flags for every canonical skill row. All-false when the
///   class has no registered tree or no relevant talent is learned.
pub fn talent_skill_ownership(class: Class, talents: &[u8; 25]) -> TalentSkillOwnership {
    let mut ownership = TalentSkillOwnership::default();

    let Some(tree) = tree_for(class) else {
        return ownership;
    };

    for node in tree.nodes {
        if !is_talent_slot_spent(talents, node.slot) {
            continue;
        }
        accumulate_skill_ownership(node.effect, &mut ownership);
    }

    ownership
}

/// Record one effect's skill-row ownership, including nested composites.
///
/// # Arguments
///
/// * `effect` - Effect to inspect.
/// * `ownership` - Accumulator to mutate.
fn accumulate_skill_ownership(effect: TalentEffect, ownership: &mut TalentSkillOwnership) {
    match effect {
        TalentEffect::GrantSkill { skill, profile } => {
            ownership.granted[skill as usize] = true;
            ownership.granted_profiles[skill as usize] = Some(profile);
        }
        TalentEffect::ReplaceSkill { from, to, profile } => {
            ownership.granted[to as usize] = true;
            ownership.granted_profiles[to as usize] = Some(profile);
            // A pair that replaces a skill with itself leaves the row intact.
            if from as usize != to as usize {
                ownership.replaced[from as usize] = true;
            }
        }
        TalentEffect::Composite { effects } => {
            for effect in effects {
                accumulate_skill_ownership(*effect, ownership);
            }
        }
        TalentEffect::Passive
        | TalentEffect::SkillsFlat { .. }
        | TalentEffect::SkillsPercent { .. }
        | TalentEffect::AttributesFlat { .. }
        | TalentEffect::AttributesPercent { .. }
        | TalentEffect::DodgeChancePercent { .. }
        | TalentEffect::ArmorPercent { .. }
        | TalentEffect::WeaponPercent { .. }
        | TalentEffect::HpManaEndFlat { .. }
        | TalentEffect::PrimaryHitProc { .. }
        | TalentEffect::RegenPercent { .. }
        | TalentEffect::SpellPenetrationPercent { .. }
        | TalentEffect::CriticalStrike { .. }
        | TalentEffect::MovementSpeedPercent { .. }
        | TalentEffect::AttackSpeedPercent { .. }
        | TalentEffect::OffHandWeapons { .. } => {}
    }
}

/// Add one effect's derived stat contribution into `bonuses`.
///
/// # Arguments
///
/// * `effect` - Effect to translate into derived bonuses.
/// * `attrib` - Attribute rows for base-value lookup.
/// * `skill_rows` - Skill rows for base-value lookup.
/// * `bonuses` - Accumulator to mutate.
fn accumulate_stat_bonus(
    effect: TalentEffect,
    attrib: &[[u16; SkillIndex::MaxIndex as usize]; 5],
    skill_rows: &[[u16; SkillIndex::MaxIndex as usize]; MAX_SKILLS],
    bonuses: &mut TalentStatBonuses,
) {
    match effect {
        TalentEffect::SkillsFlat { skills, amounts } => {
            assert_eq!(
                skills.len(),
                amounts.len(),
                "SkillsFlat: skills and amounts must have equal length",
            );
            for (skill, amount) in skills.iter().zip(amounts.iter()) {
                let skill_idx = *skill as usize;
                bonuses.skill[skill_idx] += i32::from(*amount);
            }
        }
        TalentEffect::SkillsPercent { skills, percents } => {
            assert_eq!(
                skills.len(),
                percents.len(),
                "SkillsPercent: skills and percents must have equal length",
            );
            for (skill, percent) in skills.iter().zip(percents.iter()) {
                let skill_idx = *skill as usize;
                let base = skill_rows[skill_idx][SkillIndex::BaseValue as usize];
                bonuses.skill[skill_idx] += percent_bonus(base, *percent);
            }
        }
        TalentEffect::AttributesFlat { attrs, amounts } => {
            assert_eq!(
                attrs.len(),
                amounts.len(),
                "AttributesFlat: attrs and amounts must have equal length",
            );
            for (attr, amount) in attrs.iter().zip(amounts.iter()) {
                bonuses.attrib[*attr as usize] += i32::from(*amount);
            }
        }
        TalentEffect::AttributesPercent { attrs, percents } => {
            assert_eq!(
                attrs.len(),
                percents.len(),
                "AttributesPercent: attrs and percents must have equal length",
            );
            for (attr, percent) in attrs.iter().zip(percents.iter()) {
                let base = attrib[*attr as usize][SkillIndex::BaseValue as usize];
                bonuses.attrib[*attr as usize] += percent_bonus(base, *percent);
            }
        }
        TalentEffect::DodgeChancePercent { percent } => {
            bonuses.dodge += percent;
        }
        TalentEffect::ArmorPercent { percent } => {
            bonuses.armor_percent += percent;
        }
        TalentEffect::WeaponPercent { percent } => {
            bonuses.weapon_percent += percent;
        }
        TalentEffect::HpManaEndFlat { hp, mana, end } => {
            bonuses.hp_flat += hp;
            bonuses.mana_flat += mana;
            bonuses.end_flat += end;
        }
        TalentEffect::RegenPercent { hp, end, mana } => {
            bonuses.hp_regen_percent += hp;
            bonuses.end_regen_percent += end;
            bonuses.mana_regen_percent += mana;
        }
        TalentEffect::SpellPenetrationPercent { percent } => {
            bonuses.spell_penetration_percent += percent;
        }
        TalentEffect::CriticalStrike {
            chance_percent,
            damage_percent,
        } => {
            bonuses.crit_chance_percent += chance_percent;
            bonuses.crit_damage_percent += damage_percent;
        }
        TalentEffect::MovementSpeedPercent { percent } => {
            bonuses.movement_speed_percent += percent;
        }
        TalentEffect::AttackSpeedPercent { percent } => {
            bonuses.attack_speed_percent += percent;
        }
        TalentEffect::Composite { effects } => {
            for effect in effects {
                accumulate_stat_bonus(*effect, attrib, skill_rows, bonuses);
            }
        }
        TalentEffect::Passive
        | TalentEffect::GrantSkill { .. }
        | TalentEffect::ReplaceSkill { .. }
        | TalentEffect::PrimaryHitProc { .. }
        | TalentEffect::OffHandWeapons { .. } => {}
    }
}

/// Calculate a rounded non-negative percent bonus from `base`.
///
/// # Arguments
///
/// * `base` - Base stat value.
/// * `percent` - Percentage bonus to apply.
///
/// # Returns
///
/// * Rounded bonus amount, clamped into `0..=u16::MAX`.
fn percent_bonus(base: u16, percent: i32) -> i32 {
    ((f32::from(base) * (percent as f32 / 100.0)).round() as i32).clamp(0, i32::from(u16::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Returns every tree currently registered with [`tree_for`].
    fn all_trees() -> Vec<&'static TalentTree> {
        vec![
            &harakim::HARAKIM_TREE,
            &mercenary::MERCENARY_TREE,
            &seyan_du::SEYAN_DU_TREE,
            &templar::TEMPLAR_TREE,
        ]
    }

    fn named_node(tree: &'static TalentTree, name: &str) -> &'static TalentNode {
        tree.nodes
            .iter()
            .find(|node| node.name == name)
            .unwrap_or_else(|| panic!("missing talent node '{name}'"))
    }

    // ---- structural validation (runs over every registered tree) ------

    #[test]
    fn every_node_has_single_bit_mask() {
        for tree in all_trees() {
            for node in tree.nodes {
                assert_eq!(
                    node.slot.mask.count_ones(),
                    1,
                    "tree {:?} node '{}' has non-single-bit mask 0x{:02x}",
                    tree.class,
                    node.name,
                    node.slot.mask
                );
            }
        }
    }

    #[test]
    fn every_node_layer_in_range() {
        for tree in all_trees() {
            for node in tree.nodes {
                let layer = node.slot.layer as usize;
                assert!(
                    (TALENT_LAYER_START..TALENT_LAYER_END).contains(&layer),
                    "tree {:?} node '{}' has out-of-range layer {}",
                    tree.class,
                    node.name,
                    layer
                );
            }
        }
    }

    #[test]
    fn no_duplicate_layer_mask_pairs() {
        for tree in all_trees() {
            let mut seen = HashSet::new();
            for node in tree.nodes {
                let key = node.slot;
                if let Some(prev) = tree
                    .nodes
                    .iter()
                    .find(|n| !std::ptr::eq(*n, node) && n.slot == key)
                {
                    if seen.contains(&key) {
                        // already reported once
                        continue;
                    }
                    panic!(
                        "tree {:?} has duplicate (layer={}, mask=0x{:02x}) at nodes '{}' and '{}'",
                        tree.class, node.slot.layer, node.slot.mask, node.name, prev.name
                    );
                }
                seen.insert(key);
            }
        }
    }

    #[test]
    fn no_duplicate_node_names_within_a_column() {
        for tree in all_trees() {
            let mut seen = HashSet::new();
            for node in tree.nodes {
                assert!(
                    seen.insert((node.name, node.slot.mask)),
                    "tree {:?} has duplicate node name '{}' in one column",
                    tree.class,
                    node.name,
                );
            }
        }
    }

    #[test]
    fn templar_harakim_mercenary_trees_are_two_strictly_linear_paths() {
        for tree in [
            &harakim::HARAKIM_TREE,
            &mercenary::MERCENARY_TREE,
            &templar::TEMPLAR_TREE,
        ] {
            let max_layer = tree.nodes.iter().map(|n| n.slot.layer).max().unwrap();
            assert_eq!(tree.nodes.len(), 2 * max_layer as usize, "{:?}", tree.class);
            for layer in 1..=max_layer {
                for mask in [0b01, 0b10] {
                    let node = tree
                        .nodes
                        .iter()
                        .find(|n| n.slot == TalentRef { layer, mask })
                        .unwrap_or_else(|| {
                            panic!("{:?} missing layer {layer} mask {mask:#b}", tree.class)
                        });
                    let expected: &[TalentRef] = if layer == 1 {
                        &[]
                    } else {
                        &[TalentRef {
                            layer: layer - 1,
                            mask,
                        }]
                    };
                    assert_eq!(
                        node.prereqs, expected,
                        "{:?} '{}' must only follow its own column",
                        tree.class, node.name
                    );
                }
            }
        }
    }

    #[test]
    fn every_prereq_resolves() {
        for tree in all_trees() {
            for node in tree.nodes {
                for prereq in node.prereqs {
                    let resolved = tree.nodes.iter().any(|n| n.slot == *prereq);
                    assert!(
                        resolved,
                        "tree {:?} node '{}' has dangling prereq (layer={}, mask=0x{:02x})",
                        tree.class, node.name, prereq.layer, prereq.mask
                    );
                }
            }
        }
    }

    #[test]
    fn prereqs_are_in_strictly_lower_layers() {
        for tree in all_trees() {
            for node in tree.nodes {
                for prereq in node.prereqs {
                    assert!(
                        prereq.layer < node.slot.layer,
                        "tree {:?} node '{}' (layer {}) has non-strictly-lower prereq layer {}",
                        tree.class,
                        node.name,
                        node.slot.layer,
                        prereq.layer
                    );
                }
            }
        }
    }

    #[test]
    fn node_does_not_list_itself_as_prereq() {
        for tree in all_trees() {
            for node in tree.nodes {
                for prereq in node.prereqs {
                    assert!(
                        *prereq != node.slot,
                        "tree {:?} node '{}' lists itself as prereq",
                        tree.class,
                        node.name,
                    );
                }
            }
        }
    }

    #[test]
    fn no_duplicate_prereqs_within_node() {
        for tree in all_trees() {
            for node in tree.nodes {
                let mut seen = HashSet::new();
                for prereq in node.prereqs {
                    assert!(
                        seen.insert((prereq.layer, prereq.mask)),
                        "tree {:?} node '{}' has duplicate prereq (layer={}, mask=0x{:02x})",
                        tree.class,
                        node.name,
                        prereq.layer,
                        prereq.mask
                    );
                }
            }
        }
    }

    #[test]
    fn cost_is_at_least_one() {
        for tree in all_trees() {
            for node in tree.nodes {
                assert!(
                    node.cost >= 1,
                    "tree {:?} node '{}' has cost {} (must be >= 1)",
                    tree.class,
                    node.name,
                    node.cost,
                );
            }
        }
    }

    #[test]
    fn tree_class_matches_module() {
        assert_eq!(harakim::HARAKIM_TREE.class, Class::Harakim);
        assert_eq!(mercenary::MERCENARY_TREE.class, Class::Mercenary);
        assert_eq!(seyan_du::SEYAN_DU_TREE.class, Class::SeyanDu);
        assert_eq!(templar::TEMPLAR_TREE.class, Class::Templar);
    }

    #[test]
    fn name_and_description_non_empty() {
        for tree in all_trees() {
            for node in tree.nodes {
                assert!(
                    !node.name.is_empty(),
                    "tree {:?} has node with empty name",
                    tree.class
                );
                assert!(
                    !node.description.is_empty(),
                    "tree {:?} node '{}' has empty description",
                    tree.class,
                    node.name,
                );
            }
        }
    }

    #[test]
    fn tree_fits_in_storage() {
        let max = 8 * TALENT_LAYER_COUNT;
        for tree in all_trees() {
            assert!(
                tree.nodes.len() <= max,
                "tree {:?} has {} nodes; storage holds at most {}",
                tree.class,
                tree.nodes.len(),
                max,
            );
        }
    }

    // ---- pure-function helpers ----------------------------------------

    #[test]
    fn available_talent_points_reads_slot_zero() {
        let mut t = [0u8; 25];
        t[0] = 42;
        assert_eq!(available_talent_points(&t), 42);
    }

    #[test]
    fn total_points_spent_counts_bits_across_layers() {
        let mut t = [0u8; 25];
        t[0] = 99; // ignored
        t[1] = 0b0000_0101;
        t[5] = 0b1111_0000;
        t[23] = 0b0000_0001;
        assert_eq!(total_points_spent(&t), 2 + 4 + 1);
    }

    #[test]
    fn is_talent_spent_reports_set_bits() {
        let mut t = [0u8; 25];
        t[3] = 0b0001_0000;
        assert!(is_talent_spent(&t, 0b0001_0000, 3));
        assert!(!is_talent_spent(&t, 0b0010_0000, 3));
    }

    #[test]
    fn is_talent_spent_returns_false_for_invalid_layer() {
        let mut t = [0u8; 25];
        t[1] = 0xFF;
        assert!(!is_talent_spent(&t, 1, 0));
        assert!(!is_talent_spent(&t, 1, TALENT_LAYER_END));
    }

    #[test]
    fn is_talent_spent_returns_false_for_zero_mask() {
        let mut t = [0u8; 25];
        t[1] = 0xFF;
        assert!(!is_talent_spent(&t, 0, 1));
    }

    #[test]
    fn is_talent_layer_spent_reports_any_bit_in_valid_layer() {
        let mut t = [0u8; 25];
        assert!(!is_talent_layer_spent(&t, 1));
        t[1] = 0b0000_0010;
        assert!(is_talent_layer_spent(&t, 1));
    }

    #[test]
    fn is_talent_layer_spent_returns_false_for_invalid_layer() {
        let mut t = [0u8; 25];
        t[0] = 0xFF;
        t[TALENT_LAYER_END] = 0xFF;
        assert!(!is_talent_layer_spent(&t, 0));
        assert!(!is_talent_layer_spent(&t, TALENT_LAYER_END));
    }

    #[test]
    fn talent_prereqs_met_allows_one_pick_from_previous_layer() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let dodge = named_node(tree, "Dodge Boost I");
        let mut t = [0u8; 25];
        t[1] = 0b0000_0010;
        assert!(talent_prereqs_met(&t, dodge));
    }

    #[test]
    fn talent_prereqs_met_rejects_empty_prereq_layer() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let dodge = named_node(tree, "Dodge Boost I");
        let t = [0u8; 25];
        assert!(!talent_prereqs_met(&t, dodge));
    }

    #[test]
    fn talent_prereqs_met_locks_player_into_chosen_path() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let mut t = [0u8; 25];
        t[1] = named_node(tree, "Gunpowder Flash").slot.mask;
        t[2] = named_node(tree, "Dodge Boost I").slot.mask;
        assert!(talent_prereqs_met(&t, named_node(tree, "Dodge Boost II")));
        assert!(!talent_prereqs_met(&t, named_node(tree, "Spell Boost II")));

        let mut left = [0u8; 25];
        left[1] = named_node(tree, "Parasite").slot.mask;
        assert!(talent_prereqs_met(&left, named_node(tree, "Spell Boost I")));
        assert!(!talent_prereqs_met(
            &left,
            named_node(tree, "Dodge Boost I")
        ));
    }

    #[test]
    fn tree_for_returns_registered_base_class_trees() {
        assert!(tree_for(Class::Mercenary).is_some());
        assert!(tree_for(Class::Templar).is_some());
        assert!(tree_for(Class::Harakim).is_some());
        assert!(tree_for(Class::SeyanDu).is_some());
        assert!(tree_for(Class::Sorcerer).is_some());
        assert!(tree_for(Class::Warrior).is_some());
        assert!(tree_for(Class::ArchTemplar).is_some());
        assert!(tree_for(Class::ArchHarakim).is_some());
    }

    #[test]
    fn find_node_locates_existing_slot_and_misses_unknown() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let first = tree.nodes.first().expect("mercenary tree non-empty");
        assert!(find_node(tree, first.slot).is_some());
        assert!(
            find_node(
                tree,
                TalentRef {
                    layer: 23,
                    mask: 0b1000_0000,
                }
            )
            .is_none()
        );
    }

    #[test]
    fn talent_ref_from_wire_validates_layer_and_mask() {
        assert_eq!(
            TalentRef::from_wire(1, 0b0000_0010).unwrap(),
            TalentRef {
                layer: 1,
                mask: 0b0000_0010,
            }
        );
        assert!(TalentRef::from_wire(0, 1).is_err());
        assert!(TalentRef::from_wire(TALENT_LAYER_END as u8, 1).is_err());
        assert!(TalentRef::from_wire(1, 0).is_err());
        assert!(TalentRef::from_wire(1, 0b0000_0011).is_err());
    }

    #[test]
    fn talent_dodge_bonuses_returns_zero_for_class_without_registered_tree() {
        let talents = [0u8; 25];

        assert_eq!(talent_dodge_bonuses(Class::Warrior, &talents), 0);
        assert_eq!(talent_dodge_bonuses(Class::Sorcerer, &talents), 0);
    }

    #[test]
    fn talent_dodge_bonuses_returns_zero_when_no_dodge_talent_is_learned() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let flash = named_node(tree, "Gunpowder Flash").slot;
        let mut talents = [0u8; 25];
        talents[flash.layer as usize] |= flash.mask;

        assert_eq!(talent_dodge_bonuses(Class::Mercenary, &talents), 0);
    }

    #[test]
    fn talent_dodge_bonuses_returns_first_dodge_boost_bonus() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let dodge_boost_1 = named_node(tree, "Dodge Boost I").slot;
        let mut talents = [0u8; 25];
        talents[dodge_boost_1.layer as usize] |= dodge_boost_1.mask;

        assert_eq!(talent_dodge_bonuses(Class::Mercenary, &talents), 5);
    }

    #[test]
    fn talent_dodge_bonuses_accumulates_multiple_dodge_boosts() {
        let tree = tree_for(Class::Mercenary).unwrap();
        let dodge_boost_1 = named_node(tree, "Dodge Boost I").slot;
        let dodge_boost_2 = named_node(tree, "Dodge Boost II").slot;
        let mut talents = [0u8; 25];
        talents[dodge_boost_1.layer as usize] |= dodge_boost_1.mask;
        talents[dodge_boost_2.layer as usize] |= dodge_boost_2.mask;

        assert_eq!(talent_dodge_bonuses(Class::Mercenary, &talents), 10);
    }

    // ---- list-variant structural and behavioral tests ----------------

    #[test]
    fn list_variant_lengths_match_in_every_node() {
        for tree in all_trees() {
            for node in tree.nodes {
                assert_valid_effect_lists(tree.class, node.name, node.effect);
            }
        }
    }

    fn assert_valid_effect_lists(class: Class, node_name: &str, effect: TalentEffect) {
        match effect {
            TalentEffect::SkillsFlat { skills, amounts } => {
                assert_eq!(
                    skills.len(),
                    amounts.len(),
                    "tree {:?} node '{}' SkillsFlat list length mismatch",
                    class,
                    node_name,
                );
                assert!(
                    !skills.is_empty(),
                    "tree {:?} node '{}' SkillsFlat must be non-empty",
                    class,
                    node_name,
                );
            }
            TalentEffect::SkillsPercent { skills, percents } => {
                assert_eq!(
                    skills.len(),
                    percents.len(),
                    "tree {:?} node '{}' SkillsPercent list length mismatch",
                    class,
                    node_name,
                );
                assert!(
                    !skills.is_empty(),
                    "tree {:?} node '{}' SkillsPercent must be non-empty",
                    class,
                    node_name,
                );
            }
            TalentEffect::AttributesFlat { attrs, amounts } => {
                assert_eq!(
                    attrs.len(),
                    amounts.len(),
                    "tree {:?} node '{}' AttributesFlat list length mismatch",
                    class,
                    node_name,
                );
                assert!(
                    !attrs.is_empty(),
                    "tree {:?} node '{}' AttributesFlat must be non-empty",
                    class,
                    node_name,
                );
            }
            TalentEffect::AttributesPercent { attrs, percents } => {
                assert_eq!(
                    attrs.len(),
                    percents.len(),
                    "tree {:?} node '{}' AttributesPercent list length mismatch",
                    class,
                    node_name,
                );
                assert!(
                    !attrs.is_empty(),
                    "tree {:?} node '{}' AttributesPercent must be non-empty",
                    class,
                    node_name,
                );
            }
            TalentEffect::Composite { effects } => {
                assert!(
                    !effects.is_empty(),
                    "tree {:?} node '{}' Composite must be non-empty",
                    class,
                    node_name,
                );
                for effect in effects {
                    assert_valid_effect_lists(class, node_name, *effect);
                }
            }
            TalentEffect::Passive
            | TalentEffect::DodgeChancePercent { .. }
            | TalentEffect::ArmorPercent { .. }
            | TalentEffect::WeaponPercent { .. }
            | TalentEffect::HpManaEndFlat { .. }
            | TalentEffect::GrantSkill { .. }
            | TalentEffect::ReplaceSkill { .. }
            | TalentEffect::PrimaryHitProc { .. }
            | TalentEffect::RegenPercent { .. }
            | TalentEffect::SpellPenetrationPercent { .. }
            | TalentEffect::CriticalStrike { .. }
            | TalentEffect::MovementSpeedPercent { .. }
            | TalentEffect::AttackSpeedPercent { .. }
            | TalentEffect::OffHandWeapons { .. } => {}
        }
    }

    fn empty_attrib() -> [[u16; SkillIndex::MaxIndex as usize]; 5] {
        [[0; SkillIndex::MaxIndex as usize]; 5]
    }

    fn empty_skill() -> [[u16; SkillIndex::MaxIndex as usize]; MAX_SKILLS] {
        [[0; SkillIndex::MaxIndex as usize]; MAX_SKILLS]
    }

    #[test]
    fn accumulate_attributes_flat_single_element_list() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::AttributesFlat {
                attrs: &[Attribute::Strength],
                amounts: &[7],
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.attrib[Attribute::Strength as usize], 7);
    }

    #[test]
    fn accumulate_attributes_percent_multi_element_list() {
        let mut attrib = empty_attrib();
        attrib[Attribute::Strength as usize][SkillIndex::BaseValue as usize] = 50;
        attrib[Attribute::Willpower as usize][SkillIndex::BaseValue as usize] = 80;
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength, Attribute::Willpower],
                percents: &[10, 25],
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.attrib[Attribute::Strength as usize], 5);
        assert_eq!(bonuses.attrib[Attribute::Willpower as usize], 20);
    }

    #[test]
    fn accumulate_skills_flat_multi_element_list() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::SkillsFlat {
                skills: &[Skill::Stealth, Skill::LockPicking],
                amounts: &[3, 5],
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.skill[Skill::Stealth as usize], 3);
        assert_eq!(bonuses.skill[Skill::LockPicking as usize], 5);
    }

    #[test]
    fn accumulate_armor_percent_and_weapon_percent_sum_into_bonuses() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::ArmorPercent { percent: 10 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );
        accumulate_stat_bonus(
            TalentEffect::ArmorPercent { percent: 5 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );
        accumulate_stat_bonus(
            TalentEffect::WeaponPercent { percent: 20 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.armor_percent, 15);
        assert_eq!(bonuses.weapon_percent, 20);
    }

    #[test]
    fn accumulate_hp_mana_end_flat_sums_components_independently() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::HpManaEndFlat {
                hp: 10,
                mana: 0,
                end: 5,
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );
        accumulate_stat_bonus(
            TalentEffect::HpManaEndFlat {
                hp: 4,
                mana: 8,
                end: 0,
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.hp_flat, 14);
        assert_eq!(bonuses.mana_flat, 8);
        assert_eq!(bonuses.end_flat, 5);
    }

    #[test]
    fn accumulate_regen_percent_sums_each_pool_independently() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::RegenPercent {
                hp: 0,
                end: 0,
                mana: 100,
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );
        accumulate_stat_bonus(
            TalentEffect::RegenPercent {
                hp: 0,
                end: 100,
                mana: 0,
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.hp_regen_percent, 0);
        assert_eq!(bonuses.end_regen_percent, 100);
        assert_eq!(bonuses.mana_regen_percent, 100);
    }

    #[test]
    fn accumulate_spell_penetration_percent_sums_into_bonuses() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::SpellPenetrationPercent { percent: 15 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.spell_penetration_percent, 15);
    }

    #[test]
    fn accumulate_critical_strike_sums_chance_and_damage_independently() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::CriticalStrike {
                chance_percent: 5,
                damage_percent: 250,
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.crit_chance_percent, 5);
        assert_eq!(bonuses.crit_damage_percent, 250);
    }

    #[test]
    fn accumulate_movement_and_attack_speed_percent_are_independent() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::MovementSpeedPercent { percent: 15 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.movement_speed_percent, 15);
        assert_eq!(bonuses.attack_speed_percent, 0);

        accumulate_stat_bonus(
            TalentEffect::AttackSpeedPercent { percent: 10 },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.movement_speed_percent, 15);
        assert_eq!(bonuses.attack_speed_percent, 10);
    }

    #[test]
    fn accumulate_composite_applies_nested_stat_effects() {
        let mut attrib = empty_attrib();
        attrib[Attribute::Strength as usize][SkillIndex::BaseValue as usize] = 50;
        attrib[Attribute::Agility as usize][SkillIndex::BaseValue as usize] = 40;
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::Composite {
                effects: &[
                    TalentEffect::AttributesPercent {
                        attrs: &[Attribute::Strength, Attribute::Agility],
                        percents: &[10, 10],
                    },
                    TalentEffect::HpManaEndFlat {
                        hp: 100,
                        mana: 0,
                        end: 100,
                    },
                ],
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );

        assert_eq!(bonuses.attrib[Attribute::Strength as usize], 5);
        assert_eq!(bonuses.attrib[Attribute::Agility as usize], 4);
        assert_eq!(bonuses.hp_flat, 100);
        assert_eq!(bonuses.end_flat, 100);
    }

    #[test]
    fn templar_tree_matches_rank_milestone_design() {
        let tree = tree_for(Class::Templar).unwrap();

        assert_eq!(tree.nodes.len(), 24);
        assert_grants_skill(named_node(tree, "Renewal"), Skill::RainsOfRenewal);
        assert_grants_skill(named_node(tree, "Gash"), Skill::Gash);
        assert_attribute_percent(named_node(tree, "Strength Boost I"), Attribute::Strength, 5);
        assert_attribute_percent(
            named_node(tree, "Strength Boost II"),
            Attribute::Strength,
            5,
        );
        assert_grants_skill_at_base(
            named_node(tree, "Meditative Discipline"),
            Skill::Meditate,
            5,
        );
        assert_grants_skill(named_node(tree, "Sun's Blessing"), Skill::SunsBlessing);
        assert_grants_skill(named_node(tree, "Seeing Red"), Skill::SeeingRed);
        assert_hp_end(named_node(tree, "Vitality Boost I"), 100, 50);
        assert_primary_hit_proc(
            named_node(tree, "Renewing Strikes"),
            TalentPrimaryHitProcKind::HealSelfHp { hp: 50 },
        );
        assert_primary_hit_proc(
            named_node(tree, "Judgment Strikes"),
            TalentPrimaryHitProcKind::DamageTarget { damage: 25 },
        );
        assert_hp_end(named_node(tree, "Vitality Boost II"), 100, 50);
        assert_replaces_skill(
            named_node(tree, "Holy Fury"),
            Skill::Warcry,
            Skill::ThunderousFury,
        );
        assert_replaces_skill(
            named_node(tree, "Inner Strength"),
            Skill::Warcry,
            Skill::InnerStrength,
        );
        assert_attribute_percent(named_node(tree, "Agility Boost I"), Attribute::Agility, 5);
        assert_attribute_percent(named_node(tree, "Agility Boost II"), Attribute::Agility, 5);
    }

    #[test]
    fn harakim_tree_matches_rank_milestone_design() {
        let tree = tree_for(Class::Harakim).unwrap();

        assert_eq!(tree.nodes.len(), 24);
        assert_replaces_skill(
            named_node(tree, "Lava Blast"),
            Skill::Blast,
            Skill::LavaBlast,
        );
        assert_grants_skill(named_node(tree, "Revenant Conduit"), Skill::RevenantConduit);
        assert_attribute_percent(
            named_node(tree, "Intuition Boost I"),
            Attribute::Intuition,
            5,
        );
        assert_attribute_percent(
            named_node(tree, "Intuition Boost II"),
            Attribute::Intuition,
            5,
        );
        assert_attribute_percent(
            named_node(tree, "Willpower Boost I"),
            Attribute::Willpower,
            5,
        );
        assert_replaces_skill(named_node(tree, "Ice Stun"), Skill::Stun, Skill::IceStun);
        assert_grants_non_raisable_skill(named_node(tree, "Kindred Spirit"), Skill::KindredSpirit);
        assert_hp_mana_end(named_node(tree, "Captain Reserves"), 25, 100, 25);
        assert_passive(named_node(tree, "Element Switching"));
        assert_grants_skill(
            named_node(tree, "Spellcaster Kindred Spirit"),
            Skill::SpellcasterKindredSpirit,
        );
        assert_attribute_percent(
            named_node(tree, "Intuition Boost III"),
            Attribute::Intuition,
            5,
        );
        assert_grants_skill(named_node(tree, "Elemental Anguish"), Skill::AnguishEarth);
        assert_grants_skill(named_node(tree, "Spectral Pact"), Skill::SpectralPact);
        assert_attribute_percent(
            named_node(tree, "Intuition Boost IV"),
            Attribute::Intuition,
            5,
        );
        assert_attribute_percent(
            named_node(tree, "Willpower Boost II"),
            Attribute::Willpower,
            5,
        );
        assert_hp_mana_end(named_node(tree, "Warlord Ascendancy"), 50, 100, 50);
    }

    #[test]
    fn seyan_du_tree_matches_design() {
        let tree = tree_for(Class::SeyanDu).unwrap();

        assert_eq!(tree.nodes.len(), 12);
        assert_regen_percent(named_node(tree, "Wellspring"), 0, 0, 100);
        assert_regen_percent(named_node(tree, "Second Wind"), 0, 100, 0);
        assert_spell_penetration(named_node(tree, "Piercing Will"), 15);
        assert_attack_speed_percent(named_node(tree, "Fleet Hands"), 10);
        assert_grants_skill(named_node(tree, "Aura of Despair"), Skill::AuraCurse);
        assert_grants_skill(named_node(tree, "War Banner"), Skill::AuraWarBanner);
        assert_movement_speed_percent(named_node(tree, "Windstep"), 15);
        assert_grants_skill(named_node(tree, "Soul Reflection"), Skill::SoulReflection);
        assert_grants_skill(named_node(tree, "Blade Dance"), Skill::BladeDance);
        assert_attribute_percent_multi(
            named_node(tree, "Warrior's Discipline"),
            &[Attribute::Strength, Attribute::Agility],
            &[10, 10],
        );
        assert_attribute_percent_multi(
            named_node(tree, "Scholar's Discipline"),
            &[Attribute::Willpower, Attribute::Intuition],
            &[10, 10],
        );
        assert_attribute_percent(
            named_node(tree, "Unbroken Resolve"),
            Attribute::Braveness,
            20,
        );
    }

    #[test]
    fn mercenary_tree_grants_blade_dance_and_critical_strikes() {
        let tree = tree_for(Class::Mercenary).unwrap();

        assert_grants_skill(named_node(tree, "Blade Dance"), Skill::BladeDance);
        assert!(
            tree.nodes.iter().all(|node| node.name != "Disarm"),
            "Disarm moved to the Seyan'Du tree"
        );
        assert_critical_strike(named_node(tree, "Critical Strikes"), 5, 250);
        assert_replaces_skill(
            named_node(tree, "Contagion"),
            Skill::Curse,
            Skill::Contagion,
        );
    }

    #[test]
    fn talent_primary_hit_proc_returns_learned_templar_choice() {
        let tree = tree_for(Class::Templar).unwrap();
        let mut talents = [0u8; 25];
        let renewing = named_node(tree, "Renewing Strikes").slot;

        assert_eq!(talent_primary_hit_proc(Class::Templar, &talents), None);

        talents[renewing.layer as usize] |= renewing.mask;
        assert_eq!(
            talent_primary_hit_proc(Class::Templar, &talents),
            Some(TalentPrimaryHitProc {
                every_hits: 5,
                kind: TalentPrimaryHitProcKind::HealSelfHp { hp: 50 },
            })
        );
    }

    fn assert_grants_skill(node: &TalentNode, expected: Skill) {
        match node.effect {
            TalentEffect::GrantSkill { skill, profile } => {
                assert_eq!(skill, expected);
                assert_eq!(profile.base, TalentSkillProfile::DEFAULT_NON_MERC.base);
            }
            other => panic!("expected GrantSkill, got {other:?}"),
        }
    }

    fn assert_passive(node: &TalentNode) {
        match node.effect {
            TalentEffect::Passive => {}
            other => panic!("expected Passive, got {other:?}"),
        }
    }

    fn assert_grants_skill_at_base(node: &TalentNode, expected: Skill, expected_base: u16) {
        match node.effect {
            TalentEffect::GrantSkill { skill, profile } => {
                assert_eq!(skill, expected);
                assert_eq!(profile.base, expected_base);
            }
            other => panic!("expected GrantSkill, got {other:?}"),
        }
    }

    /// Asserts a node grants a skill that is visible (icon/name/base) but
    /// cannot be raised further with skill points — used for talents that are
    /// conceptually passive gates but still surface as a skill-list entry.
    fn assert_grants_non_raisable_skill(node: &TalentNode, expected: Skill) {
        match node.effect {
            TalentEffect::GrantSkill { skill, profile } => {
                assert_eq!(skill, expected);
                assert_eq!(profile.base, TalentSkillProfile::DEFAULT_NON_MERC.base);
                assert_eq!(profile.max_value, 0, "should not be raisable beyond base");
                assert_eq!(profile.raise_difficulty, 0, "should not be raisable");
            }
            other => panic!("expected GrantSkill, got {other:?}"),
        }
    }

    fn assert_replaces_skill(node: &TalentNode, expected_from: Skill, expected_to: Skill) {
        match node.effect {
            TalentEffect::ReplaceSkill { from, to, .. } => {
                assert_eq!(from, expected_from);
                assert_eq!(to, expected_to);
            }
            other => panic!("expected ReplaceSkill, got {other:?}"),
        }
    }

    fn assert_attribute_percent(
        node: &TalentNode,
        expected_attr: Attribute,
        expected_percent: i32,
    ) {
        match node.effect {
            TalentEffect::AttributesPercent { attrs, percents } => {
                assert_eq!(attrs, &[expected_attr]);
                assert_eq!(percents, &[expected_percent]);
            }
            other => panic!("expected AttributesPercent, got {other:?}"),
        }
    }

    fn assert_attribute_percent_multi(
        node: &TalentNode,
        expected_attrs: &[Attribute],
        expected_percents: &[i32],
    ) {
        match node.effect {
            TalentEffect::AttributesPercent { attrs, percents } => {
                assert_eq!(attrs, expected_attrs);
                assert_eq!(percents, expected_percents);
            }
            other => panic!("expected AttributesPercent, got {other:?}"),
        }
    }

    fn assert_regen_percent(
        node: &TalentNode,
        expected_hp: i32,
        expected_end: i32,
        expected_mana: i32,
    ) {
        match node.effect {
            TalentEffect::RegenPercent { hp, end, mana } => {
                assert_eq!(hp, expected_hp);
                assert_eq!(end, expected_end);
                assert_eq!(mana, expected_mana);
            }
            other => panic!("expected RegenPercent, got {other:?}"),
        }
    }

    fn assert_spell_penetration(node: &TalentNode, expected_percent: i32) {
        match node.effect {
            TalentEffect::SpellPenetrationPercent { percent } => {
                assert_eq!(percent, expected_percent);
            }
            other => panic!("expected SpellPenetrationPercent, got {other:?}"),
        }
    }

    fn assert_critical_strike(node: &TalentNode, expected_chance: i32, expected_damage: i32) {
        match node.effect {
            TalentEffect::CriticalStrike {
                chance_percent,
                damage_percent,
            } => {
                assert_eq!(chance_percent, expected_chance);
                assert_eq!(damage_percent, expected_damage);
            }
            other => panic!("expected CriticalStrike, got {other:?}"),
        }
    }

    fn assert_hp_end(node: &TalentNode, expected_hp: i32, expected_end: i32) {
        match node.effect {
            TalentEffect::HpManaEndFlat { hp, mana, end } => {
                assert_eq!(hp, expected_hp);
                assert_eq!(mana, 0);
                assert_eq!(end, expected_end);
            }
            other => panic!("expected HpManaEndFlat, got {other:?}"),
        }
    }

    fn assert_movement_speed_percent(node: &TalentNode, expected_percent: i32) {
        match node.effect {
            TalentEffect::MovementSpeedPercent { percent } => {
                assert_eq!(percent, expected_percent);
            }
            other => panic!("expected MovementSpeedPercent, got {other:?}"),
        }
    }

    fn assert_attack_speed_percent(node: &TalentNode, expected_percent: i32) {
        match node.effect {
            TalentEffect::AttackSpeedPercent { percent } => {
                assert_eq!(percent, expected_percent);
            }
            other => panic!("expected AttackSpeedPercent, got {other:?}"),
        }
    }

    fn assert_hp_mana_end(
        node: &TalentNode,
        expected_hp: i32,
        expected_mana: i32,
        expected_end: i32,
    ) {
        match node.effect {
            TalentEffect::HpManaEndFlat { hp, mana, end } => {
                assert_eq!(hp, expected_hp);
                assert_eq!(mana, expected_mana);
                assert_eq!(end, expected_end);
            }
            TalentEffect::Composite { effects } => {
                let mut found = false;
                for effect in effects {
                    if let TalentEffect::HpManaEndFlat { hp, mana, end } = effect {
                        assert_eq!(*hp, expected_hp);
                        assert_eq!(*mana, expected_mana);
                        assert_eq!(*end, expected_end);
                        found = true;
                    }
                }
                assert!(found, "expected composite to contain HpManaEndFlat");
            }
            other => panic!("expected HpManaEndFlat or Composite, got {other:?}"),
        }
    }

    fn assert_primary_hit_proc(node: &TalentNode, expected_kind: TalentPrimaryHitProcKind) {
        match node.effect {
            TalentEffect::PrimaryHitProc { proc } => {
                assert_eq!(proc.every_hits, 5);
                assert_eq!(proc.kind, expected_kind);
            }
            other => panic!("expected PrimaryHitProc, got {other:?}"),
        }
    }

    #[test]
    #[should_panic(expected = "AttributesPercent: attrs and percents must have equal length")]
    fn accumulate_attributes_percent_panics_on_length_mismatch() {
        let attrib = empty_attrib();
        let skill_rows = empty_skill();
        let mut bonuses = TalentStatBonuses::default();

        accumulate_stat_bonus(
            TalentEffect::AttributesPercent {
                attrs: &[Attribute::Strength, Attribute::Willpower],
                percents: &[10],
            },
            &attrib,
            &skill_rows,
            &mut bonuses,
        );
    }
}
