//! Stackable item helpers.
//!
//! A runtime item's stack size lives in `Item.future3[ITEM_STACK_COUNT_IDX]`
//! and its template's maximum in `future3[ITEM_STACK_MAX_IDX]` (see
//! [`core::types::Item::stack_count`] and [`core::types::Item::stack_limit`]).
//! A stack is one item id, so every slot array (backpack, cursor, depot, map)
//! holds stacks without layout changes.

use crate::game_state::GameState;
use crate::god::God;
use core::constants::{ItemFlags, USE_EMPTY};
use core::types::Item;

impl GameState {
    /// Maximum stack size of a runtime item, read from its template.
    ///
    /// # Arguments
    ///
    /// * `item_idx` - Runtime item id.
    ///
    /// # Returns
    ///
    /// * The template's [`Item::stack_limit`], or `1` for invalid ids/templates.
    pub(crate) fn item_stack_limit(&self, item_idx: usize) -> u32 {
        self.items
            .get(item_idx)
            .and_then(|item| self.item_templates.get(item.temp as usize))
            .map_or(1, Item::stack_limit)
    }

    /// Whether two distinct runtime items may share one stack.
    ///
    /// # Arguments
    ///
    /// * `a` - First runtime item id.
    /// * `b` - Second runtime item id.
    ///
    /// # Returns
    ///
    /// * `true` when the template stacks and both items are identical copies.
    pub(crate) fn items_stack(&self, a: usize, b: usize) -> bool {
        a != b
            && Item::is_sane_item(a)
            && Item::is_sane_item(b)
            && self.item_stack_limit(a) > 1
            && self.items[a].stacks_with(&self.items[b])
    }

    /// Moves as many items as fit from stack `from` onto stack `into`.
    ///
    /// When `from` is emptied it is freed (`USE_EMPTY`); the caller must clear
    /// any slot that still references it.
    ///
    /// # Arguments
    ///
    /// * `from` - Source stack.
    /// * `into` - Destination stack.
    /// * `keep` - Minimum number of items to leave in `from` (`0` allows freeing it).
    ///
    /// # Returns
    ///
    /// * The number of items moved (`0` when the items do not stack or `into` is full).
    pub(crate) fn merge_item_stack(&mut self, from: usize, into: usize, keep: u32) -> u32 {
        if !self.items_stack(from, into) {
            return 0;
        }
        let room = self
            .item_stack_limit(into)
            .saturating_sub(self.items[into].stack_count());
        let have = self.items[from].stack_count();
        let moved = room.min(have.saturating_sub(keep));
        if moved == 0 {
            return 0;
        }
        let into_count = self.items[into].stack_count() + moved;
        self.items[into].set_stack_count(into_count);
        self.items[into].flags |= ItemFlags::IF_UPDATE.bits();
        if moved == have {
            self.items[from].used = USE_EMPTY;
            self.items[from].carried = 0;
            self.items[from].x = 0;
            self.items[from].y = 0;
        } else {
            self.items[from].set_stack_count(have - moved);
            self.items[from].flags |= ItemFlags::IF_UPDATE.bits();
        }
        moved
    }

    /// Splits `amount` items off a stack into a new, unplaced item.
    ///
    /// The new item is an exact copy of the stack (same template and state)
    /// with no position or carrier; the caller places it.
    ///
    /// # Arguments
    ///
    /// * `item_idx` - Stack to split.
    /// * `amount` - Items to move into the new item; must be below the stack size.
    ///
    /// # Returns
    ///
    /// * `Some(new_item_id)`, or `None` when `amount` is out of range or no item slot is free.
    pub(crate) fn split_item_stack(&mut self, item_idx: usize, amount: u32) -> Option<usize> {
        if !Item::is_sane_item(item_idx) || self.items[item_idx].used == USE_EMPTY {
            return None;
        }
        let have = self.items[item_idx].stack_count();
        if amount == 0 || amount >= have {
            return None;
        }
        let new_idx = God::get_free_item_slot(self)?;
        let mut copy = self.items[item_idx];
        copy.set_stack_count(amount);
        copy.x = 0;
        copy.y = 0;
        copy.carried = 0;
        copy.flags |= ItemFlags::IF_UPDATE.bits();
        self.items[new_idx] = copy;
        self.items[item_idx].set_stack_count(have - amount);
        self.items[item_idx].flags |= ItemFlags::IF_UPDATE.bits();
        Some(new_idx)
    }

    /// Merges same-template partial stacks in a character's backpack.
    ///
    /// Earlier slots are filled first; emptied stacks are freed and their
    /// slots cleared.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character whose backpack is compacted.
    ///
    /// # Returns
    ///
    /// * `true` when any stack changed.
    pub(crate) fn merge_inventory_stacks(&mut self, cn: usize) -> bool {
        let mut changed = false;
        for into_slot in 0..40 {
            for from_slot in into_slot + 1..40 {
                let into = self.characters[cn].item[into_slot] as usize;
                let from = self.characters[cn].item[from_slot] as usize;
                if self.merge_item_stack(from, into, 0) == 0 {
                    continue;
                }
                changed = true;
                if self.items[from].used == USE_EMPTY {
                    self.characters[cn].item[from_slot] = 0;
                }
            }
        }
        if changed {
            self.characters[cn].set_do_update_flags();
        }
        changed
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::game_state::GameState;
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{ITEM_STACK_MAX_IDX, ItemFlags, USE_ACTIVE, USE_EMPTY};

    /// Template id used for stackable test items.
    pub(crate) const STACK_TEMPLATE: usize = 101;

    /// Makes `STACK_TEMPLATE` stackable up to `max` and creates a carried stack of `count`.
    pub(crate) fn add_stack(gs: &mut GameState, idx: usize, cn: usize, count: u32) -> usize {
        let template = &mut gs.item_templates[STACK_TEMPLATE];
        template.used = USE_ACTIVE;
        template.flags = (ItemFlags::IF_TAKE | ItemFlags::IF_USE | ItemFlags::IF_USEDESTROY).bits();
        template.future3[ITEM_STACK_MAX_IDX] = 10;
        gs.items[idx] = *template;
        gs.items[idx].temp = STACK_TEMPLATE as u16;
        gs.items[idx].carried = cn as u16;
        gs.items[idx].set_stack_count(count);
        idx
    }

    #[test]
    fn merge_moves_up_to_limit_and_frees_emptied_source() {
        with_test_gs(|gs| {
            let a = add_stack(gs, 1, 0, 7);
            let b = add_stack(gs, 2, 0, 6);
            assert_eq!(gs.merge_item_stack(a, b, 0), 4);
            assert_eq!((gs.items[a].stack_count(), gs.items[b].stack_count()), (3, 10));
            assert_eq!(gs.merge_item_stack(a, b, 0), 0);

            gs.items[b].set_stack_count(2);
            assert_eq!(gs.merge_item_stack(a, b, 0), 3);
            assert_eq!(gs.items[a].used, USE_EMPTY);
            assert_eq!(gs.items[b].stack_count(), 5);
        });
    }

    #[test]
    fn merge_respects_keep_and_refuses_changed_copies() {
        with_test_gs(|gs| {
            let a = add_stack(gs, 1, 0, 3);
            let b = add_stack(gs, 2, 0, 1);
            assert_eq!(gs.merge_item_stack(a, b, 1), 2);
            assert_eq!(gs.items[a].stack_count(), 1);

            gs.items[b].data[0] = 42;
            assert_eq!(gs.merge_item_stack(a, b, 0), 0);
        });
    }

    #[test]
    fn split_creates_unplaced_copy() {
        with_test_gs(|gs| {
            let a = add_stack(gs, 1, 5, 4);
            assert!(gs.split_item_stack(a, 4).is_none());
            assert!(gs.split_item_stack(a, 0).is_none());
            let b = gs.split_item_stack(a, 3).unwrap();
            assert_ne!(a, b);
            assert_eq!((gs.items[a].stack_count(), gs.items[b].stack_count()), (1, 3));
            assert_eq!(gs.items[b].carried, 0);
            assert!(gs.items[a].stacks_with(&gs.items[b]));
        });
    }

    #[test]
    fn inventory_merge_compacts_partial_stacks() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].item[0] = add_stack(gs, 1, cn, 4) as u32;
            gs.characters[cn].item[3] = add_stack(gs, 2, cn, 5) as u32;
            gs.characters[cn].item[7] = add_stack(gs, 3, cn, 2) as u32;

            assert!(gs.merge_inventory_stacks(cn));
            assert_eq!(gs.characters[cn].item[0], 1);
            assert_eq!(gs.items[1].stack_count(), 10);
            assert_eq!(gs.characters[cn].item[3], 0);
            assert_eq!(gs.characters[cn].item[7], 3);
            assert_eq!(gs.items[3].stack_count(), 1);
            assert!(!gs.merge_inventory_stacks(cn));
        });
    }
}
