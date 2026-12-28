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

    /// Finds a home for a loose item that `cn` must keep but has no slot for.
    ///
    /// The item goes into `cn`'s backpack (joining matching stacks), else onto
    /// the floor near `cn`, and is destroyed only when neither is possible.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character that owns the item.
    /// * `item_idx` - Item that is not referenced by any slot.
    pub(crate) fn stash_loose_item(&mut self, cn: usize, item_idx: usize) {
        if God::give_character_item(self, cn, item_idx) {
            return;
        }
        let (x, y) = (
            self.characters[cn].x as usize,
            self.characters[cn].y as usize,
        );
        if God::drop_item_fuzzy(self, item_idx, x, y) {
            let name = self.items[item_idx].get_name().to_owned();
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                &format!("You have no room for the {name}, so you drop it.\n"),
            );
        } else {
            log::warn!(
                "stash_loose_item: no room for item {item_idx} of character {cn}; destroying it"
            );
            self.items[item_idx].used = USE_EMPTY;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::driver::use_item::use_driver;
    use crate::game_state::GameState;
    use crate::god::God;
    use crate::player::commands::plr_cmd_inv;
    use crate::test_helpers::{add_test_player, with_test_gs, write_inbuf};
    use core::constants::{
        CharacterFlags, INV_SPLIT, IT_FLASK, ITEM_STACK_MAX_IDX, ItemFlags, USE_ACTIVE, USE_EMPTY,
    };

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
            assert_eq!(
                (gs.items[a].stack_count(), gs.items[b].stack_count()),
                (3, 10)
            );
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
            assert_eq!(
                (gs.items[a].stack_count(), gs.items[b].stack_count()),
                (1, 3)
            );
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

    /// Fills every empty backpack slot of `cn` with distinct non-stackable items.
    fn fill_backpack(gs: &mut GameState, cn: usize) {
        for n in 0..40 {
            if gs.characters[cn].item[n] == 0 {
                let idx = 200 + n;
                gs.items[idx].used = USE_ACTIVE;
                gs.items[idx].carried = cn as u16;
                gs.characters[cn].item[n] = idx as u32;
            }
        }
    }

    /// Builds a `plr_cmd_inv` packet.
    fn inv_packet(what: u32, n: u32, co: u32) -> [u8; 13] {
        let mut packet = [0u8; 13];
        packet[1..5].copy_from_slice(&what.to_le_bytes());
        packet[5..9].copy_from_slice(&n.to_le_bytes());
        packet[9..13].copy_from_slice(&co.to_le_bytes());
        packet
    }

    #[test]
    fn give_spreads_over_partial_stacks_and_keeps_item_id() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].item[2] = add_stack(gs, 1, cn, 6) as u32;
            gs.characters[cn].item[5] = add_stack(gs, 2, cn, 7) as u32;
            let given = add_stack(gs, 3, 0, 5);

            assert!(God::give_character_item(gs, cn, given));
            assert_eq!(gs.characters[cn].item[2], given as u32);
            assert_eq!(gs.items[given].stack_count(), 10);
            assert_eq!(gs.items[given].carried as usize, cn);
            assert_eq!(gs.items[1].used, USE_EMPTY);
            assert_eq!(gs.items[2].stack_count(), 8);
            assert_eq!(gs.characters[cn].item[0], 0);
        });
    }

    #[test]
    fn give_tops_up_partial_then_uses_free_slot() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].item[2] = add_stack(gs, 1, cn, 9) as u32;
            let given = add_stack(gs, 3, 0, 4);

            assert!(God::give_character_item(gs, cn, given));
            assert_eq!(gs.items[1].stack_count(), 10);
            assert_eq!(gs.characters[cn].item[0], given as u32);
            assert_eq!(gs.items[given].stack_count(), 3);
        });
    }

    #[test]
    fn give_to_full_backpack_only_fits_into_stack_room() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].item[0] = add_stack(gs, 1, cn, 9) as u32;
            fill_backpack(gs, cn);

            let too_many = add_stack(gs, 3, 0, 3);
            assert!(!God::give_character_item(gs, cn, too_many));
            assert_eq!(gs.items[1].stack_count(), 9);
            assert_eq!(gs.items[too_many].stack_count(), 3);
            assert_eq!(gs.items[too_many].carried, 0);

            let one = add_stack(gs, 4, 0, 1);
            assert!(God::give_character_item(gs, cn, one));
            assert_eq!(gs.characters[cn].item[0], one as u32);
            assert_eq!(gs.items[one].stack_count(), 10);
        });
    }

    #[test]
    fn dropping_cursor_stack_on_matching_slot_tops_it_up_before_swapping() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].citem = add_stack(gs, 1, cn, 4) as u32;
            gs.characters[cn].item[3] = add_stack(gs, 2, cn, 8) as u32;

            write_inbuf(gs, nr, &inv_packet(0, 3, 0));
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].item[3], 2);
            assert_eq!(gs.items[2].stack_count(), 10);
            assert_eq!(gs.characters[cn].citem, 1);
            assert_eq!(gs.items[1].stack_count(), 2);

            // The slot is full now, so the next click swaps as before.
            write_inbuf(gs, nr, &inv_packet(0, 3, 0));
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].item[3], 1);
            assert_eq!(gs.characters[cn].citem, 2);

            gs.items[2].set_stack_count(3);
            write_inbuf(gs, nr, &inv_packet(0, 3, 0));
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.items[1].stack_count(), 5);
            assert_eq!(gs.items[2].used, USE_EMPTY);
        });
    }

    #[test]
    fn inv_split_moves_clamped_amount_to_empty_cursor() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].item[5] = add_stack(gs, 1, cn, 8) as u32;

            write_inbuf(gs, nr, &inv_packet(INV_SPLIT, 5, 3));
            plr_cmd_inv(gs, nr);
            let split = gs.characters[cn].citem as usize;
            assert_ne!(split, 0);
            assert_eq!(gs.items[split].stack_count(), 3);
            assert_eq!(gs.items[split].carried as usize, cn);
            assert_eq!(gs.items[1].stack_count(), 5);

            // A held cursor blocks splitting.
            write_inbuf(gs, nr, &inv_packet(INV_SPLIT, 5, 1));
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.items[1].stack_count(), 5);

            gs.characters[cn].citem = 0;
            gs.items[split].used = USE_EMPTY;
            write_inbuf(gs, nr, &inv_packet(INV_SPLIT, 5, 1000));
            plr_cmd_inv(gs, nr);
            assert_eq!(gs.items[gs.characters[cn].citem as usize].stack_count(), 4);
            assert_eq!(gs.items[1].stack_count(), 1);
        });
    }

    #[test]
    fn giving_stack_to_npc_hands_over_one_but_player_gets_all() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let co = 2;
            gs.characters[co].used = USE_ACTIVE;
            gs.characters[co].data[49] = STACK_TEMPLATE as i32;
            gs.characters[co].data[50] = 1;
            gs.characters[cn].citem = add_stack(gs, 1, cn, 5) as u32;

            assert!(gs.do_give(cn, co));
            assert_eq!(gs.characters[cn].citem, 1);
            assert_eq!(gs.items[1].stack_count(), 4);
            assert!(gs.characters[cn].item.iter().all(|&it| it == 0));

            let pl = 3;
            gs.characters[pl].used = USE_ACTIVE;
            gs.characters[pl].flags = CharacterFlags::Player.bits();
            assert!(gs.do_give(cn, pl));
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[pl].citem, 1);
            assert_eq!(gs.items[1].stack_count(), 4);
        });
    }

    #[test]
    fn npc_rejecting_one_from_stack_returns_it_to_the_stack() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            let co = 2;
            gs.characters[co].used = USE_ACTIVE;
            gs.characters[cn].citem = add_stack(gs, 1, cn, 5) as u32;

            gs.do_give(cn, co);
            assert_eq!(gs.characters[cn].citem, 1);
            assert_eq!(gs.items[1].stack_count(), 5);
            assert!(gs.characters[cn].item.iter().all(|&it| it == 0));
            assert_eq!(gs.characters[co].citem, 0);

            // Same with a full backpack, where the single comes back on the cursor.
            fill_backpack(gs, cn);
            gs.do_give(cn, co);
            assert_eq!(gs.characters[cn].citem, 1);
            assert_eq!(gs.items[1].stack_count(), 5);
        });
    }

    #[test]
    fn using_potion_stack_keeps_stack_in_place_and_moves_flask_out() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[IT_FLASK].used = USE_ACTIVE;
            gs.characters[cn].item[0] = add_stack(gs, 1, cn, 3) as u32;
            gs.characters[cn].citem = add_stack(gs, 2, cn, 2) as u32;

            use_driver(gs, cn, 1, true);
            assert_eq!(gs.characters[cn].item[0], 1);
            assert_eq!(gs.items[1].stack_count(), 2);
            assert_eq!(gs.characters[cn].citem, 2);
            assert_eq!(gs.items[2].stack_count(), 2);
            let flask = gs.characters[cn].item[1] as usize;
            assert_eq!(gs.items[flask].temp as usize, IT_FLASK);

            use_driver(gs, cn, 2, true);
            assert_eq!(gs.characters[cn].citem, 2);
            assert_eq!(gs.items[2].stack_count(), 1);
            let flask = gs.characters[cn].item[2] as usize;
            assert_eq!(gs.items[flask].temp as usize, IT_FLASK);
        });
    }

    #[test]
    fn depot_deposit_tops_up_existing_stacks_first() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].flags |= CharacterFlags::God.bits();
            gs.characters[cn].depot[4] = add_stack(gs, 1, 0, 8) as u32;

            gs.characters[cn].citem = add_stack(gs, 2, cn, 5) as u32;
            gs.do_depot_char(cn, cn, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.items[1].stack_count(), 10);
            assert_eq!(gs.characters[cn].depot[0], 2);
            assert_eq!(gs.items[2].stack_count(), 3);

            gs.characters[cn].citem = add_stack(gs, 3, cn, 2) as u32;
            gs.do_depot_char(cn, cn, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.items[3].used, USE_EMPTY);
            assert_eq!(gs.items[2].stack_count(), 5);
        });
    }

    #[test]
    fn merchant_sells_one_from_stack_and_buys_whole_stack() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            gs.characters[cn].gold = 10_000;
            let co = 2;
            let merchant_template = 300;
            gs.item_templates[merchant_template].flags = ItemFlags::IF_MISC.bits();
            let merchant = &mut gs.characters[co];
            merchant.used = USE_ACTIVE;
            merchant.flags = CharacterFlags::Merchant.bits();
            merchant.x = 11;
            merchant.y = 10;
            merchant.data[0] = merchant_template as i32;
            merchant.gold = 10_000;
            gs.characters[co].item[0] = add_stack(gs, 1, co, 5) as u32;
            gs.items[1].value = 100;

            gs.do_shop_char(cn, co, 0, 0);
            assert_eq!(gs.characters[co].item[0], 1);
            assert_eq!(gs.items[1].stack_count(), 4);
            let bought = gs.characters[cn].item[0] as usize;
            assert_eq!(gs.items[bought].stack_count(), 1);
            assert_eq!(gs.characters[cn].gold, 10_000 - 400);

            let sold = add_stack(gs, 3, cn, 3);
            gs.items[sold].value = 100;
            gs.items[sold].flags |= ItemFlags::IF_MISC.bits();
            gs.characters[cn].citem = sold as u32;
            gs.do_shop_char(cn, co, 0, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].gold, 10_000 - 400 + 3 * 25);
        });
    }

    #[test]
    fn converting_water_stack_stacks_holy_water_and_teeth_stack_upgrades_necklace() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);

            // Set up Water (464), Holy Water (465), and Water Pot (driver 30).
            const WATER: usize = 464;
            const HOLY_WATER: usize = 465;
            for tid in [WATER, HOLY_WATER] {
                gs.item_templates[tid].used = USE_ACTIVE;
                gs.item_templates[tid].flags = (ItemFlags::IF_TAKE | ItemFlags::IF_USE).bits();
                gs.item_templates[tid].future3[ITEM_STACK_MAX_IDX] = 10;
            }
            gs.item_templates[HOLY_WATER].driver = 31;

            let pot = 10;
            gs.items[pot].used = USE_ACTIVE;
            gs.items[pot].flags = (ItemFlags::IF_USE | ItemFlags::IF_USESPECIAL).bits();
            gs.items[pot].driver = 30;
            gs.items[pot].data[0] = HOLY_WATER as u32;
            gs.items[pot].data[1] = WATER as u32;

            let water = God::create_item(gs, WATER).unwrap();
            assert_eq!(gs.items[water].future3[ITEM_STACK_MAX_IDX], 0);
            gs.items[water].carried = cn as u16;
            gs.items[water].set_stack_count(3);
            gs.characters[cn].citem = water as u32;

            // Convert two mugs of water into holy water; they should stack together.
            use_driver(gs, cn, pot, false);
            use_driver(gs, cn, pot, false);
            assert_eq!(gs.characters[cn].citem, water as u32);
            assert_eq!(gs.items[water].stack_count(), 1);
            let holy = gs.characters[cn].item[0] as usize;
            assert_eq!(gs.items[holy].temp as usize, HOLY_WATER);
            assert_eq!(gs.items[holy].stack_count(), 2);
            assert_eq!(gs.characters[cn].item[1], 0);

            // Set up Lizard's Tooth (206) and Leather Necklace (208 -> 209, driver 14).
            let tooth_tid = core::constants::IT_LIZARDS_TOOTH_LAB2;
            gs.item_templates[tooth_tid].used = USE_ACTIVE;
            gs.item_templates[tooth_tid].flags = ItemFlags::IF_TAKE.bits();
            gs.item_templates[tooth_tid].future3[ITEM_STACK_MAX_IDX] = 10;
            for tid in [208, 209] {
                gs.item_templates[tid].used = USE_ACTIVE;
                gs.item_templates[tid].flags =
                    (ItemFlags::IF_TAKE | ItemFlags::IF_USE | ItemFlags::IF_USESPECIAL).bits();
                gs.item_templates[tid].driver = 14;
                gs.item_templates[tid].data[0] = 216;
            }

            let necklace = God::create_item(gs, 208).unwrap();
            gs.items[necklace].carried = cn as u16;
            gs.characters[cn].item[1] = necklace as u32;

            let teeth = God::create_item(gs, tooth_tid).unwrap();
            gs.items[teeth].carried = cn as u16;
            gs.items[teeth].set_stack_count(4);
            gs.characters[cn].citem = teeth as u32;

            use_driver(gs, cn, necklace, true);
            assert_eq!(gs.characters[cn].citem, teeth as u32);
            assert_eq!(gs.items[teeth].stack_count(), 3);
            let upgraded = gs.characters[cn].item[1] as usize;
            assert_eq!(gs.items[upgraded].temp, 209);
        });
    }

    #[test]
    fn seed_world_only_stores_template_stack_limits() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/world_seed.wsnap");
        let seed = server::valkey::snapshot::WorldSnapshot::from_file(&path).unwrap();
        for (i, item) in seed.items.iter().enumerate() {
            assert!(
                item.future == [0; 3] && item.future3 == [0; 9],
                "item {i} has non-zero future data: {:?} {:?}",
                item.future,
                item.future3
            );
        }
        let mut stackable = 0;
        for (i, temp) in seed.item_templates.iter().enumerate() {
            let mut rest = temp.future3;
            rest[core::constants::ITEM_STACK_MAX_IDX] = 0;
            assert!(
                temp.future == [0; 3] && rest == [0; 9],
                "template {i} has non-zero future data: {:?} {:?}",
                temp.future,
                temp.future3
            );
            let max = temp.future3[core::constants::ITEM_STACK_MAX_IDX];
            if max != 0 {
                assert!(
                    max as u32 == temp.stack_limit(),
                    "template {i} max stack {max} is not usable"
                );
                stackable += 1;
            }
        }
        assert!(stackable > 0, "no stackable templates in the seed world");
        for tid in [100, 206, 267, 464, 465, 833] {
            assert_eq!(
                seed.item_templates[tid].stack_limit(),
                10,
                "template {tid} should be stackable up to 10 in the seed world"
            );
        }
    }

    #[test]
    fn worn_flasks_stack_by_wear_and_brew_or_break_cleanly() {
        use core::constants::{
            FLASK_MAX_USES, IT_HEALING_POTION, IT_RED_FLOWER, ITEM_FLASK_USES_IDX,
        };

        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            for tid in [IT_FLASK, IT_RED_FLOWER, IT_HEALING_POTION] {
                gs.item_templates[tid].used = USE_ACTIVE;
                gs.item_templates[tid].flags = (ItemFlags::IF_TAKE | ItemFlags::IF_USE).bits();
                gs.item_templates[tid].future3[ITEM_STACK_MAX_IDX] = 10;
            }
            gs.item_templates[IT_FLASK].flags |= ItemFlags::IF_USESPECIAL.bits();
            gs.item_templates[IT_FLASK].driver = 4;
            gs.item_templates[IT_HEALING_POTION].flags |= ItemFlags::IF_USEDESTROY.bits();

            // Flasks with matching wear stack; differing wear stays separate.
            let fresh = God::create_item(gs, IT_FLASK).unwrap();
            let fresh2 = God::create_item(gs, IT_FLASK).unwrap();
            let worn = God::create_item(gs, IT_FLASK).unwrap();
            gs.items[worn].future3[ITEM_FLASK_USES_IDX] = 1;
            assert!(gs.items_stack(fresh, fresh2));
            assert!(!gs.items_stack(fresh, worn));

            // Holding a stack of worn flasks on the cursor and clicking a stack of flowers
            // brews a potion with the same wear and leaves both stacks intact.
            gs.items[worn].carried = cn as u16;
            gs.items[worn].set_stack_count(3);
            gs.characters[cn].citem = worn as u32;

            let flowers = God::create_item(gs, IT_RED_FLOWER).unwrap();
            gs.items[flowers].carried = cn as u16;
            gs.items[flowers].set_stack_count(3);
            gs.characters[cn].item[0] = flowers as u32;

            use_driver(gs, cn, flowers, true);
            use_driver(gs, cn, flowers, true);
            assert_eq!(gs.characters[cn].citem, worn as u32);
            assert_eq!(gs.items[worn].stack_count(), 1);
            assert_eq!(gs.characters[cn].item[0], flowers as u32);
            assert_eq!(gs.items[flowers].stack_count(), 1);

            let brewed = gs.characters[cn].item[1] as usize;
            assert_eq!(gs.items[brewed].temp as usize, IT_HEALING_POTION);
            assert_eq!(gs.items[brewed].future3[ITEM_FLASK_USES_IDX], 1);
            assert_eq!(gs.items[brewed].stack_count(), 2);
            assert_eq!(gs.characters[cn].item[2], 0);

            // Drinking from a stack of final-use potions breaks the flask without
            // destroying the remaining potions in the stack.
            gs.items[brewed].future3[ITEM_FLASK_USES_IDX] = FLASK_MAX_USES - 1;
            use_driver(gs, cn, brewed, true);
            assert_eq!(gs.characters[cn].item[1], brewed as u32);
            assert_eq!(gs.items[brewed].stack_count(), 1);
            assert_eq!(gs.characters[cn].item[2], 0);
        });
    }
}
