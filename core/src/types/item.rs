//! Item structure

use crate::{
    constants::{ITEM_STACK_COUNT_IDX, ITEM_STACK_MAX_IDX, ItemFlags, MAX_ITEM_STACK},
    skills::MAX_SKILLS,
    string_operations::c_string_to_str,
};
use bincode::{Decode, Encode};

/// Item structure
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Item {
    pub used: u8,               // 1
    pub name: [u8; 40],         // 41
    pub reference: [u8; 40],    // 81, a pair of boots
    pub description: [u8; 200], // 281, A pair of studded leather boots.

    pub flags: u64, // 289, s.a.

    pub value: u32,     // 293, value to a merchant
    pub placement: u16, // 295, see constants above

    pub temp: u16, // 297, created from template temp

    pub damage_state: u8, // 298, has reached damage level X of 5, 0=OK, 4=almost destroyed, 5=destroyed

    // states for non-active [0] and active[1]
    pub max_age: [u32; 2],     // 306, maximum age per state
    pub current_age: [u32; 2], // 314, current age in current state

    pub max_damage: u32,     // 318, maximum damage per state
    pub current_damage: u32, // 322, current damage in current state

    // modifiers - modifiers apply only when the item is being
    // worn (wearable objects) or when spell is cast. After duration expires,
    // the effects are removed.
    //
    // modifiers - modifier [0] applies when the item is being
    // worn (wearable objects) or is added to the powers (spells) for permanent spells
    // modifier [1] applies when it is active
    // modifier [2] is not a modifier but the minimum value that attibute/skill must have to wear or use
    // the item
    pub attrib: [[i16; 3]; 5], // 347

    pub hp: [i16; 3],   // 353
    pub end: [i16; 3],  // 359
    pub mana: [i16; 3], // 365

    pub skill: [[i16; 3]; MAX_SKILLS], // 865

    pub armor: [i8; 2],  // 506
    pub weapon: [i8; 2], // 507

    pub light: [i16; 2], // 511

    pub duration: u32, // 515
    pub cost: u32,     // 519
    pub power: u32,    // 523
    pub active: u32,   // 527

    // map stuff
    pub x: u16,
    pub y: u16,               // 531, current position NOTE: x=0, y=0 = void
    pub carried: u16,         // 533, carried by character carried
    pub sprite_override: u16, // 535, used for potions/spells which change the character sprite

    pub sprite: [i16; 2], // 543
    pub status: [u8; 2],  // 545

    pub gethit_dam: [i8; 2], // 547, damage for hitting this item

    pub min_rank: i8, // minimum rank to wear the item
    pub future: [i8; 3],
    pub future3: [i32; 9], // 587

    pub t_bought: i32, // 591
    pub t_sold: i32,   // 595

    pub driver: u8,      // 596, special routines for LOOKSPECIAL and USESPECIAL
    pub data: [u32; 10], // 634, driver data
}

impl Default for Item {
    fn default() -> Self {
        Self {
            used: 0,
            name: [0; 40],
            reference: [0; 40],
            description: [0; 200],
            flags: 0,
            value: 0,
            placement: 0,
            temp: 0,
            damage_state: 0,
            max_age: [0; 2],
            current_age: [0; 2],
            max_damage: 0,
            current_damage: 0,
            attrib: [[0; 3]; 5],
            hp: [0; 3],
            end: [0; 3],
            mana: [0; 3],
            skill: [[0; 3]; MAX_SKILLS],
            armor: [0; 2],
            weapon: [0; 2],
            light: [0; 2],
            duration: 0,
            cost: 0,
            power: 0,
            active: 0,
            x: 0,
            y: 0,
            carried: 0,
            sprite_override: 0,
            sprite: [0; 2],
            status: [0; 2],
            gethit_dam: [0; 2],
            min_rank: 0,
            future: [0; 3],
            future3: [0; 9],
            t_bought: 0,
            t_sold: 0,
            driver: 0,
            data: [0; 10],
        }
    }
}

impl Item {
    /// Get name as a string slice
    ///
    /// # Returns
    ///
    /// * Value returned by `get_name`.
    pub fn get_name(&self) -> &str {
        c_string_to_str(&self.name)
    }

    /// Check if item has labyrinth destroy flag
    ///
    /// # Returns
    ///
    /// * `true` when `has_laby_destroy` succeeds or the condition is met, otherwise `false`.
    pub fn has_laby_destroy(&self) -> bool {
        (self.flags & ItemFlags::IF_LABYDESTROY.bits()) != 0
    }

    /// Check if item has soulstone flag
    ///
    /// # Returns
    ///
    /// * `true` when `has_soulstone` succeeds or the condition is met, otherwise `false`.
    pub fn has_soulstone(&self) -> bool {
        (self.flags & ItemFlags::IF_SOULSTONE.bits()) != 0
    }

    /// Serializes this item to bincode bytes.
    ///
    /// # Returns
    ///
    /// * Encoded item bytes.
    ///
    /// # Panics
    ///
    /// * Panics if bincode serialization fails.
    pub fn to_bytes(&self) -> Vec<u8> {
        bincode::encode_to_vec(self, bincode::config::standard()).expect("Item::to_bytes failed")
    }

    /// Decodes an item from bincode bytes.
    ///
    /// # Arguments
    ///
    /// * `data` - Serialized item bytes.
    ///
    /// # Returns
    ///
    /// * `Some(Item)` when all bytes decode successfully, otherwise `None`.
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let (value, consumed): (Self, usize) =
            bincode::decode_from_slice(data, bincode::config::standard()).ok()?;
        if consumed == data.len() {
            Some(value)
        } else {
            None
        }
    }

    /// Returns whether an item template id is in the valid template range.
    ///
    /// # Arguments
    ///
    /// * `template_id` - Item template id to validate.
    ///
    /// # Returns
    ///
    /// * `true` when `template_id` can address an item template slot.
    pub fn is_sane_item_template(template_id: usize) -> bool {
        (template_id > 0) && (template_id < crate::constants::MAXTITEM)
    }

    /// Returns whether this item is marked unique.
    ///
    /// # Returns
    ///
    /// * `true` when the unique flag is set, otherwise `false`.
    pub fn is_unique(&self) -> bool {
        (self.flags & ItemFlags::IF_UNIQUE.bits()) != 0
    }

    /// Returns whether an item id is in the valid runtime item range.
    ///
    /// # Arguments
    ///
    /// * `item_id` - Runtime item id to validate.
    ///
    /// # Returns
    ///
    /// * `true` when `item_id` can address a runtime item slot.
    pub fn is_sane_item(item_id: usize) -> bool {
        (item_id > 0) && (item_id < crate::constants::MAXITEM)
    }

    /// Number of items in this stack (an unstacked item counts as one).
    ///
    /// # Returns
    ///
    /// * The stack size, always at least `1`.
    pub fn stack_count(&self) -> u32 {
        self.future3[ITEM_STACK_COUNT_IDX].max(1) as u32
    }

    /// Set the number of items in this stack.
    ///
    /// A single item is stored as `0` so unstacked items keep the legacy
    /// all-zero `future3` layout.
    ///
    /// # Arguments
    ///
    /// * `count` - New stack size; `0` and `1` both store a single item.
    pub fn set_stack_count(&mut self, count: u32) {
        self.future3[ITEM_STACK_COUNT_IDX] = if count <= 1 {
            0
        } else {
            count.min(i32::MAX as u32) as i32
        };
    }

    /// Maximum stack size for items created from this template.
    ///
    /// Only templates that never change after creation may stack: nothing
    /// wearable, ageing, damageable, activatable, unique, magical-spell or
    /// money-like, so every copy stays interchangeable. Any other template
    /// reports `1` even when a larger maximum is configured.
    ///
    /// # Returns
    ///
    /// * The configured maximum (capped at [`MAX_ITEM_STACK`]), or `1` when
    ///   the template does not stack.
    pub fn stack_limit(&self) -> u32 {
        let max = self.future3[ITEM_STACK_MAX_IDX];
        let changes = self.placement != 0
            || self.max_age != [0, 0]
            || self.max_damage != 0
            || self.active != 0
            || ItemFlags::from_bits_truncate(self.flags).intersects(NON_STACKABLE_FLAGS);
        if max <= 1 || changes {
            1
        } else {
            (max as u32).min(MAX_ITEM_STACK)
        }
    }

    /// Whether `other` is an identical copy that may share a stack with this item.
    ///
    /// Compares every field except the per-slot bookkeeping (position,
    /// carrier, stack size, client update flag and trade timestamps), so a copy
    /// that was changed in any way after creation never merges. The template's
    /// [`Item::stack_limit`] must still be checked separately.
    ///
    /// # Arguments
    ///
    /// * `other` - Candidate item to merge with.
    ///
    /// # Returns
    ///
    /// * `true` when both items are in use, share a template and are otherwise identical.
    pub fn stacks_with(&self, other: &Item) -> bool {
        let normalized = |item: &Item| Item {
            x: 0,
            y: 0,
            carried: 0,
            t_bought: 0,
            t_sold: 0,
            flags: item.flags & !ItemFlags::IF_UPDATE.bits(),
            future3: {
                let mut future3 = item.future3;
                future3[ITEM_STACK_COUNT_IDX] = 0;
                future3[ITEM_STACK_MAX_IDX] = 0;
                future3
            },
            ..*item
        };
        self.used != 0
            && other.used != 0
            && self.temp == other.temp
            && normalized(self) == normalized(other)
    }
}

/// Item flags that rule a template out of stacking (see [`Item::stack_limit`]).
const NON_STACKABLE_FLAGS: ItemFlags = ItemFlags::IF_MONEY
    .union(ItemFlags::IF_SPELL)
    .union(ItemFlags::IF_UNIQUE)
    .union(ItemFlags::IF_USEACTIVATE)
    .union(ItemFlags::IF_USEDEACTIVATE)
    .union(ItemFlags::IF_REACTIVATE)
    .union(ItemFlags::IF_PERMSPELL)
    .union(ItemFlags::IF_ALWAYSEXP1)
    .union(ItemFlags::IF_ALWAYSEXP2)
    .union(ItemFlags::IF_LIGHTAGE)
    .union(ItemFlags::IF_EXPIREPROC)
    .union(ItemFlags::IF_SOULSTONE)
    .union(ItemFlags::IF_STEPACTION)
    .union(ItemFlags::IF_HIDDEN);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_item_to_bytes_size() {
        let item = Item::default();
        let bytes = item.to_bytes();
        assert!(!bytes.is_empty(), "Serialized Item should not be empty");
    }

    #[test]
    fn test_item_roundtrip() {
        let mut original = Item {
            used: 1,
            name: *b"Test Item\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            reference: *b"a test item\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            flags: 0x123456789ABCDEF0,
            value: 1000,
            placement: 5,
            temp: 100,
            damage_state: 2,
            ..Item::default()
        };
        original.attrib[0] = [1, 2, 3];
        original.hp = [100, 200, 50];
        original.skill[0] = [10, 20, 5];
        original.armor = [5, 10];
        original.weapon = [15, 20];
        original.x = 100;
        original.y = 200;
        original.sprite = [500, 600];
        original.driver = 42;
        original.data = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

        let bytes = original.to_bytes();
        let deserialized = Item::from_bytes(&bytes).expect("Failed to deserialize Item");
        assert_eq!(original, deserialized);
    }

    #[test]
    fn test_item_from_bytes_insufficient_data() {
        let mut bytes = Item::default().to_bytes();
        bytes.pop();
        assert!(
            Item::from_bytes(&bytes).is_none(),
            "Should fail with insufficient data"
        );
    }

    #[test]
    fn test_item_get_name() {
        let item = Item {
            name: *b"Sword of Power\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            ..Item::default()
        };
        assert_eq!(item.get_name(), "Sword of Power");
    }

    #[test]
    fn test_item_flags() {
        let mut item = Item {
            flags: ItemFlags::IF_LABYDESTROY.bits(),
            ..Item::default()
        };
        assert!(item.has_laby_destroy());
        assert!(!item.has_soulstone());

        item.flags = ItemFlags::IF_SOULSTONE.bits();
        assert!(!item.has_laby_destroy());
        assert!(item.has_soulstone());

        item.flags = ItemFlags::IF_UNIQUE.bits();
        assert!(item.is_unique());
    }

    /// Builds an in-use stackable template with the given maximum.
    fn stack_template(max: i32) -> Item {
        let mut item = Item {
            used: 1,
            temp: 101,
            flags: (ItemFlags::IF_TAKE | ItemFlags::IF_USE | ItemFlags::IF_USEDESTROY).bits(),
            ..Item::default()
        };
        item.future3[ITEM_STACK_MAX_IDX] = max;
        item
    }

    #[test]
    fn stack_count_defaults_to_one_and_stores_single_as_zero() {
        let mut item = stack_template(20);
        assert_eq!(item.stack_count(), 1);
        item.set_stack_count(7);
        assert_eq!(item.stack_count(), 7);
        item.set_stack_count(1);
        assert_eq!(item.future3[ITEM_STACK_COUNT_IDX], 0);
        item.set_stack_count(0);
        assert_eq!(item.stack_count(), 1);
    }

    #[test]
    fn stack_limit_requires_never_changing_template() {
        assert_eq!(stack_template(20).stack_limit(), 20);
        assert_eq!(stack_template(1).stack_limit(), 1);
        assert_eq!(stack_template(0).stack_limit(), 1);
        assert_eq!(stack_template(50_000).stack_limit(), MAX_ITEM_STACK);

        let wearable = Item {
            placement: crate::constants::PL_RING,
            ..stack_template(20)
        };
        let ageing = Item {
            max_age: [100, 0],
            ..stack_template(20)
        };
        let damageable = Item {
            max_damage: 5,
            ..stack_template(20)
        };
        let mut unique = stack_template(20);
        unique.flags |= ItemFlags::IF_UNIQUE.bits();
        let mut activatable = stack_template(20);
        activatable.flags |= ItemFlags::IF_USEACTIVATE.bits();
        for item in [wearable, ageing, damageable, unique, activatable] {
            assert_eq!(item.stack_limit(), 1);
        }
    }

    #[test]
    fn stacks_with_ignores_slot_bookkeeping_only() {
        let a = stack_template(20);
        let mut b = a;
        b.carried = 9;
        b.x = 3;
        b.flags |= ItemFlags::IF_UPDATE.bits();
        b.set_stack_count(5);
        b.future3[ITEM_STACK_MAX_IDX] = 0;
        assert!(a.stacks_with(&b));

        let mut changed = b;
        changed.data[0] = 1;
        assert!(!a.stacks_with(&changed));
        let other_template = Item { temp: 102, ..b };
        assert!(!a.stacks_with(&other_template));
        let freed = Item { used: 0, ..b };
        assert!(!a.stacks_with(&freed));
    }

    #[test]
    fn test_item_is_sane() {
        assert!(!Item::is_sane_item(0));
        assert!(Item::is_sane_item(1));
        assert!(Item::is_sane_item(100));
        assert!(Item::is_sane_item(crate::constants::MAXITEM - 1));
        assert!(!Item::is_sane_item(crate::constants::MAXITEM));
        assert!(!Item::is_sane_item(crate::constants::MAXITEM + 1));
    }
}
