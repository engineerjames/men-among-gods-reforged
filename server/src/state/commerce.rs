use core::constants::{CharacterFlags, ItemFlags, TICKS};
use core::depot::{
    DEPOT_SLOTS_PER_TAB, DEPOT_TAB_COUNT, format_gold_with_commas, next_tab_unlock_cost_silver,
};
use core::skills;
use core::string_operations::c_string_to_str;
use core::types::FontColor;

use crate::driver;
use crate::game_state::GameState;
use crate::god::God;

/// Percentage of the original depot rent currently charged.
const DEPOT_RENT_PERCENT: i32 = 0;

impl GameState {
    /// Calculates adjusted price based on character's barter skill.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index
    /// * `opr` - Original price of the item
    /// * `flag` - 1 if merchant is selling (player buying), 0 if merchant is buying (player selling)
    ///
    /// # Returns
    ///
    /// Adjusted price after applying barter skill.
    pub(crate) fn barter(&mut self, cn: usize, opr: i32, flag: i32) -> i32 {
        let barter_skill = i32::from(self.characters[cn].skill[skills::SK_BARTER][5]);

        if flag != 0 {
            // Merchant is selling (player is buying)
            // Higher skill = lower price
            let calculated = opr * 4 - (opr * barter_skill) / 50;
            // Price can't go below original price
            if calculated < opr { opr } else { calculated }
        } else {
            // Merchant is buying (player is selling)
            // Higher skill = higher price for player
            let calculated = opr / 4 + (opr * barter_skill) / 200;
            // Price can't go above original price
            if calculated > opr { opr } else { calculated }
        }
    }

    /// Handles shopping interactions between a character and a merchant or corpse.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character performing the action (player)
    /// * `co` - Target character (merchant or corpse)
    /// * `nr` - Action selector:
    ///   - 0-39: Buy/take from merchant/corpse inventory
    ///   - 40-59: Take from corpse worn items
    ///   - 60: Take carried item from corpse
    ///   - 61: Take gold from corpse
    ///   - 62+: Examine item descriptions (nr-62 gives item slot)
    pub(crate) fn do_shop_char(&mut self, cn: usize, co: usize, nr: i32, autoloot: i32) {
        // Validate parameters
        if co == 0 || co >= core::constants::MAXCHARS || !(0..124).contains(&nr) {
            return;
        }

        // Check if target is a merchant or corpse (body)
        let is_merchant = self.characters[co].flags & CharacterFlags::Merchant.bits() != 0;
        let is_body = self.characters[co].flags & CharacterFlags::Body.bits() != 0;

        if !is_merchant && !is_body {
            return;
        }

        // For living merchants, check visibility
        if !is_body && self.do_char_can_see(cn, co) == 0 {
            return;
        }

        // For corpses, check distance (must be adjacent)
        if is_body {
            let cn_x = i32::from(self.characters[cn].x);
            let cn_y = i32::from(self.characters[cn].y);
            let co_x = i32::from(self.characters[co].x);
            let co_y = i32::from(self.characters[co].y);

            let dx = (cn_x - co_x).abs();
            let dy = (cn_y - co_y).abs();
            let in_range = if autoloot != 0 {
                dx <= 1 && dy <= 1
            } else {
                dx + dy <= 1
            };
            if !in_range {
                return;
            }
        }

        // Handle selling to merchant (player has citem)
        let citem = self.characters[cn].citem;

        if citem != 0 && is_merchant {
            // Check if trying to sell money
            if citem & 0x80000000 != 0 {
                self.do_character_log(cn, FontColor::Green, "You want to sell money? Weird!\n");
                return;
            }

            let item_idx = citem as usize;

            // Check if merchant accepts this type of item
            let merchant_template = self.characters[co].data[0] as usize;

            let item_flags = self.items[item_idx].flags;
            let template_flags = self.item_templates[merchant_template].flags;

            let mut accepts = false;
            if (item_flags & ItemFlags::IF_ARMOR.bits() != 0)
                && (template_flags & ItemFlags::IF_ARMOR.bits() != 0)
            {
                accepts = true;
            }
            if (item_flags & ItemFlags::IF_WEAPON.bits() != 0)
                && (template_flags & ItemFlags::IF_WEAPON.bits() != 0)
            {
                accepts = true;
            }
            if (item_flags & ItemFlags::IF_MAGIC.bits() != 0)
                && (template_flags & ItemFlags::IF_MAGIC.bits() != 0)
            {
                accepts = true;
            }
            if (item_flags & ItemFlags::IF_MISC.bits() != 0)
                && (template_flags & ItemFlags::IF_MISC.bits() != 0)
            {
                accepts = true;
            }

            if !accepts {
                let merchant_name = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    FontColor::Green,
                    &format!("{} doesn't buy those.\n", merchant_name),
                );
                return;
            }

            // Calculate price with barter; a stack sells as a whole.
            let count = self.items[item_idx].stack_count();
            let value = self.do_item_value(item_idx);
            let price = self
                .barter(cn, value as i32, 0)
                .saturating_mul(count as i32);

            // Check if merchant can afford it
            let merchant_gold = self.characters[co].gold;
            if merchant_gold < price {
                let merchant_ref = self.characters[co].get_reference().to_owned();
                self.do_character_log(
                    cn,
                    FontColor::Green,
                    &format!("{} cannot afford that.\n", merchant_ref),
                );
                return;
            }

            // Complete the sale
            self.characters[cn].citem = 0;
            self.characters[cn].gold += price;

            // Transfer item to merchant
            if !God::give_character_item(self, co, item_idx) {
                log::error!(
                    "do_shop_char: god_give_character_item({}, {}) failed",
                    item_idx,
                    co
                );
                return;
            }

            let item_name = self.items[item_idx].get_name().to_owned();

            let item_ref = c_string_to_str(&self.items[item_idx].reference).to_owned();

            chlog!(
                cn,
                "Sold {} for {}G {}S",
                item_name,
                price / 100,
                price % 100
            );

            let what = if count > 1 {
                format!("{count} x {item_ref}")
            } else {
                format!("a {item_ref}")
            };
            self.do_character_log(
                cn,
                FontColor::Yellow,
                &format!("You sold {} for {}G {}S.\n", what, price / 100, price % 100),
            );

            // Update item template statistics
            let temp_id = self.items[item_idx].temp as usize;
            if temp_id > 0 && temp_id < core::constants::MAXTITEM {
                self.item_templates[temp_id].t_sold = self.item_templates[temp_id]
                    .t_sold
                    .saturating_add(count as i32);
            }
        } else {
            // Handle buying/taking/examining items
            if nr < 62 {
                // Buying or taking items
                if nr < 40 {
                    // Inventory slot
                    let item_idx = self.characters[co].item[nr as usize] as usize;

                    if item_idx != 0 {
                        let price = if is_merchant {
                            let value = self.do_item_value(item_idx);
                            let pr = self.barter(cn, value as i32, 1);

                            let player_gold = self.characters[cn].gold;
                            if player_gold < pr {
                                self.do_character_log(
                                    cn,
                                    FontColor::Green,
                                    "You cannot afford that.\n",
                                );
                                return;
                            }
                            pr
                        } else {
                            0
                        };

                        // Merchants sell one item off a stack per click.
                        let item_idx = if is_merchant && self.items[item_idx].stack_count() > 1 {
                            let Some(single) = self.split_item_stack(item_idx, 1) else {
                                return;
                            };
                            single
                        } else {
                            if !God::take_from_char(self, item_idx, co) {
                                log::error!(
                                    "do_shop_char: god_take_from_char({}, {}) failed",
                                    item_idx,
                                    co
                                );
                            }
                            item_idx
                        };

                        let gave_success = God::give_character_item(self, cn, item_idx);

                        if gave_success {
                            if is_merchant {
                                self.characters[cn].gold -= price;
                                self.characters[co].gold += price;

                                let item_name = self.items[item_idx].get_name().to_owned();
                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                chlog!(
                                    cn,
                                    "Bought {} for {}G {}S",
                                    item_name,
                                    price / 100,
                                    price % 100
                                );

                                self.do_character_log(
                                    cn,
                                    FontColor::Yellow,
                                    &format!(
                                        "You bought a {} for {}G {}S.\n",
                                        item_ref,
                                        price / 100,
                                        price % 100
                                    ),
                                );

                                // Update template statistics
                                let temp_id = self.items[item_idx].temp as usize;
                                if temp_id > 0 && temp_id < core::constants::MAXTITEM {
                                    self.item_templates[temp_id].t_bought =
                                        self.item_templates[temp_id].t_bought.saturating_add(1);
                                }
                            } else {
                                let item_name = self.items[item_idx].get_name().to_owned();

                                self.do_character_log(
                                    cn,
                                    FontColor::Yellow,
                                    &format!("You took a {}.\n", item_name),
                                );
                            }
                        } else {
                            // Failed to give item - put it back
                            God::give_character_item(self, co, item_idx);

                            let item_ref =
                                c_string_to_str(&self.items[item_idx].reference).to_owned();

                            if is_merchant {
                                self.do_character_log(
                                    cn,
                                    FontColor::Green,
                                    &format!(
                                        "You cannot buy the {} because your inventory is full.\n",
                                        item_ref
                                    ),
                                );
                            } else {
                                self.do_character_log(
                                    cn,
                                    FontColor::Green,
                                    &format!(
                                        "You cannot take the {} because your inventory is full.\n",
                                        item_ref
                                    ),
                                );
                            }
                        }
                    }
                } else if nr < 60 {
                    // Worn items (only for corpses)
                    if is_body {
                        let worn_slot = (nr - 40) as usize;
                        let item_idx = self.characters[co].worn[worn_slot] as usize;

                        if item_idx != 0 {
                            God::take_from_char(self, item_idx, co);

                            let gave_success = God::give_character_item(self, cn, item_idx);

                            if gave_success {
                                let item_name = self.items[item_idx].get_name().to_owned();
                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                chlog!(cn, "Took {} from corpse", item_name);

                                self.do_character_log(
                                    cn,
                                    FontColor::Yellow,
                                    &format!("You took a {}.\n", item_ref),
                                );
                            } else {
                                // Failed to give item - put it back
                                God::give_character_item(self, co, item_idx);

                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                self.do_character_log(
                                    cn,
                                    FontColor::Green,
                                    &format!(
                                        "You cannot take the {} because your inventory is full.\n",
                                        item_ref
                                    ),
                                );
                            }
                        }
                    }
                } else if nr == 60 {
                    // Carried item (only for corpses)
                    if is_body {
                        let item_idx = self.characters[co].citem as usize;

                        if item_idx != 0 {
                            if !God::take_from_char(self, item_idx, co) {
                                log::error!(
                                    "do_shop_char: god_take_from_char({}, {}) failed",
                                    item_idx,
                                    co
                                );
                                return;
                            }

                            let gave_success = God::give_character_item(self, cn, item_idx);

                            if gave_success {
                                let item_name = self.items[item_idx].get_name().to_owned();
                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                chlog!(cn, "Took {} from corpse", item_name);

                                self.do_character_log(
                                    cn,
                                    FontColor::Yellow,
                                    &format!("You took a {}.\n", item_ref),
                                );
                            } else {
                                if !God::give_character_item(self, co, item_idx) {
                                    log::error!(
                                        "do_shop_char: god_give_character_item({}, {}) failed",
                                        item_idx,
                                        co
                                    );
                                }

                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                self.do_character_log(
                                    cn,
                                    FontColor::Green,
                                    &format!(
                                        "You cannot take the {} because your inventory is full.\n",
                                        item_ref
                                    ),
                                );
                            }
                        }
                    }
                } else {
                    // nr == 61: Take gold (only for corpses)
                    if is_body {
                        let corpse_gold = self.characters[co].gold;

                        if corpse_gold > 0 {
                            self.characters[cn].gold += corpse_gold;
                            self.characters[co].gold = 0;

                            chlog!(
                                cn,
                                "Took {}G {}S from corpse",
                                corpse_gold / 100,
                                corpse_gold % 100
                            );

                            self.do_character_log(
                                cn,
                                FontColor::Yellow,
                                &format!(
                                    "You took {}G {}S.\n",
                                    corpse_gold / 100,
                                    corpse_gold % 100
                                ),
                            );
                        }
                    }
                }
            } else {
                // Examine item descriptions (nr >= 62)
                let exam_nr = nr - 62;

                if exam_nr < 40 {
                    // Inventory item description
                    let item_idx = self.characters[co].item[exam_nr as usize] as usize;

                    if item_idx != 0 {
                        let item_name = self.items[item_idx].get_name().to_owned();
                        let item_desc =
                            c_string_to_str(&self.items[item_idx].description).to_owned();

                        self.do_character_log(cn, FontColor::Yellow, &format!("{}:\n", item_name));
                        self.do_character_log(cn, FontColor::Yellow, &format!("{}\n", item_desc));
                    }
                } else if exam_nr < 60 {
                    // Worn item description (only for corpses), slots 0-19
                    // Note: original C used < 61 (exam_nr 40-60 --> worn_slot 0-20), which is a
                    // buffer overread; citem description is handled in the else branch below.
                    if is_body {
                        let worn_slot = (exam_nr - 40) as usize;
                        let item_idx = self.characters[co].worn[worn_slot] as usize;

                        if item_idx != 0 {
                            let item_name = self.items[item_idx].get_name().to_owned();
                            let item_desc =
                                c_string_to_str(&self.items[item_idx].description).to_owned();

                            self.do_character_log(
                                cn,
                                FontColor::Yellow,
                                &format!("{}:\n", item_name),
                            );
                            self.do_character_log(
                                cn,
                                FontColor::Yellow,
                                &format!("{}\n", item_desc),
                            );
                        }
                    }
                } else {
                    // Carried item description (only for corpses)
                    if is_body {
                        let item_idx = self.characters[co].citem as usize;

                        if item_idx != 0 {
                            let item_name = self.items[item_idx].get_name().to_owned();
                            let item_desc =
                                c_string_to_str(&self.items[item_idx].description).to_owned();

                            self.do_character_log(
                                cn,
                                FontColor::Yellow,
                                &format!("{}:\n", item_name),
                            );
                            self.do_character_log(
                                cn,
                                FontColor::Yellow,
                                &format!("{}\n", item_desc),
                            );
                        }
                    }
                }
            }
        }

        // Update merchant shop display if applicable
        if is_merchant {
            driver::update_shop(self, co);
        }

        // Refresh the character/corpse display
        self.do_look_char(cn, co, 0, autoloot, 1);
    }

    /// Port of `do_depot_cost(int in)` from `svr_do.cpp`
    ///
    /// Calculates the storage cost for depositing an item in the depot.
    /// Cost is based on item value, power, special flags, and the current rent rate.
    ///
    /// # Arguments
    /// * `item_idx` - The index of the item to calculate depot cost for
    ///
    /// # Returns
    /// * Storage cost in silver per Astonian day
    pub(crate) fn do_depot_cost(&mut self, item_idx: usize) -> i32 {
        if DEPOT_RENT_PERCENT == 0 || item_idx == 0 || item_idx >= core::constants::MAXITEM {
            return 0;
        }

        let item = &mut self.items[item_idx];

        let mut cost = 1;

        // Add cost based on item value
        cost += item.value as i32 / 1600;

        // Add cost based on item power (cubic formula)
        let power = item.power as i32;
        cost += (power * power * power) / 16000;

        // Items that are destroyed in labyrinth have much higher storage cost
        if item.flags & ItemFlags::IF_LABYDESTROY.bits() != 0 {
            cost += 20000;
        }

        cost.saturating_mul(item.stack_count() as i32) * DEPOT_RENT_PERCENT / 100
    }

    /// Checks whether `cn` is currently standing on a bank tile or has the
    /// God flag, logging an error message if not.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index attempting a depot operation.
    ///
    /// # Returns
    ///
    /// * `true` if depot access is permitted, `false` otherwise.
    pub(crate) fn can_access_depot(&mut self, cn: usize) -> bool {
        let char_x = self.characters[cn].x;
        let char_y = self.characters[cn].y;
        let is_god = self.characters[cn].flags & CharacterFlags::God.bits() != 0;

        if !is_god {
            let map_idx = char_x as usize + char_y as usize * core::constants::SERVER_MAPX as usize;
            let in_bank = self.map[map_idx].flags & u64::from(core::constants::MF_BANK) != 0;

            if !in_bank {
                self.do_character_log(
                    cn,
                    FontColor::Green,
                    "You cannot access your depot outside a bank.\n",
                );
                return false;
            }
        }
        true
    }

    /// Adds an item to the first empty slot in a specific depot tab.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index.
    /// * `tab` - 0-based depot tab index (`0..unlocked_tabs`).
    /// * `item_idx` - Item index to store.
    ///
    /// # Returns
    ///
    /// * `true` if stored, `false` if the tab is full or locked.
    pub(crate) fn do_add_depot_in_tab(&mut self, cn: usize, tab: u8, item_idx: usize) -> bool {
        if tab >= self.depot_unlocked_tabs(cn) {
            return false;
        }
        let empty_slot = (0..DEPOT_SLOTS_PER_TAB).find(|&n| self.depot_slot(cn, tab, n) == 0);

        let slot = match empty_slot {
            Some(n) => n,
            None => return false,
        };

        self.set_depot_slot(cn, tab, slot, item_idx as u32);
        self.characters[cn].set_do_update_flags();

        true
    }

    /// Switches `cn`'s active bank depot tab to `tab` and refreshes the depot UI.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index.
    /// * `tab` - 0-based tab index (`0..unlocked_tabs`).
    pub(crate) fn do_depot_select_tab(&mut self, cn: usize, tab: u8) {
        if !self.can_access_depot(cn) {
            return;
        }
        if !self.set_depot_active_tab(cn, tab) {
            self.do_character_log(
                cn,
                FontColor::Red,
                "That depot tab is locked. Unlock previous tabs first.\n",
            );
            return;
        }
        self.do_look_depot(cn, cn);
    }

    /// Unlocks the next sequential bank depot tab for `cn`, deducting its gold
    /// cost from the character's bank balance first and falling back to
    /// inventory gold for any remainder.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index.
    /// * `expected_tab` - 0-based index of the tab the client expects to unlock
    ///   (must match `self.depot_unlocked_tabs(cn)` to prevent double-unlocks).
    pub(crate) fn do_depot_unlock_tab(&mut self, cn: usize, expected_tab: u8) {
        if !self.can_access_depot(cn) {
            return;
        }

        let unlocked = self.depot_unlocked_tabs(cn);
        if unlocked as usize >= DEPOT_TAB_COUNT {
            self.do_character_log(
                cn,
                FontColor::Yellow,
                "All bank depot tabs are already unlocked.\n",
            );
            return;
        }
        if expected_tab != unlocked {
            // Stale or duplicate unlock click; refresh client state.
            self.do_look_depot(cn, cn);
            return;
        }

        let Some(cost) = next_tab_unlock_cost_silver(unlocked) else {
            return;
        };

        let bank_available = self.characters[cn].data[13].max(0);
        let inv_available = self.characters[cn].gold.max(0);
        let total_available = i64::from(bank_available) + i64::from(inv_available);

        if total_available < i64::from(cost) {
            self.do_character_log(
                cn,
                FontColor::Red,
                &format!(
                    "You need {} to unlock depot tab {}.\n",
                    format_gold_with_commas(cost),
                    unlocked + 1
                ),
            );
            self.do_look_depot(cn, cn);
            return;
        }

        let from_bank = bank_available.min(cost);
        let from_inv = cost - from_bank;
        self.characters[cn].data[13] -= from_bank;
        self.characters[cn].gold -= from_inv;

        let new_unlocked = self.unlock_next_depot_tab(cn);
        let new_tab = new_unlocked - 1;
        self.set_depot_active_tab(cn, new_tab);
        self.characters[cn].set_do_update_flags();

        chlog!(
            cn,
            "Unlocked depot tab {} for {} (bank={}s, inv={}s)",
            new_unlocked,
            format_gold_with_commas(cost),
            from_bank,
            from_inv
        );
        self.do_character_log(
            cn,
            FontColor::Yellow,
            &format!(
                "You unlocked bank depot tab {} for {}.\n",
                new_unlocked,
                format_gold_with_commas(cost)
            ),
        );

        self.do_update_char(cn);
        self.do_look_depot(cn, cn);
    }

    /// Merges matching stacks and sorts all items in `tab` using the same
    /// comparator as inventory sort (`do_sort(cn, "")`), then refreshes the
    /// depot display.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index.
    /// * `tab` - 0-based depot tab index (`0..unlocked_tabs`).
    pub(crate) fn do_depot_sort_tab(&mut self, cn: usize, tab: u8) {
        if !self.can_access_depot(cn) {
            return;
        }
        if !self.set_depot_active_tab(cn, tab) {
            return;
        }

        let mut items = self.depot_tab_items(cn, tab);

        // Merge same-template partial stacks within this tab first (mirroring
        // `merge_inventory_stacks`).
        for into_slot in 0..DEPOT_SLOTS_PER_TAB {
            for from_slot in (into_slot + 1)..DEPOT_SLOTS_PER_TAB {
                let into = items[into_slot] as usize;
                let from = items[from_slot] as usize;
                if self.merge_item_stack(from, into, 0) == 0 {
                    continue;
                }
                if self.items[from].used == core::constants::USE_EMPTY {
                    items[from_slot] = 0;
                }
            }
        }

        items.sort_by(|&a, &b| self.qsort_compare(a as usize, b as usize, ""));
        self.set_depot_tab_items(cn, tab, items);
        self.characters[cn].set_do_update_flags();
        self.do_look_depot(cn, cn);
    }

    /// Port of `do_pay_depot(int cn)` from `svr_do.cpp`
    ///
    /// Handles depot storage fee payment. If the character doesn't have enough gold in
    /// their bank account (data[13]), this function automatically sells the least valuable
    /// items from the depot to cover the storage costs.
    ///
    /// # Arguments
    /// * `cn` - Character index
    ///
    /// # Process
    /// 1. Calculate total depot storage cost
    /// 2. If not enough gold in bank account, sell cheapest depot items until enough funds
    /// 3. Deduct storage cost from bank account
    /// 4. Track total depot costs paid
    pub(crate) fn do_pay_depot(&mut self, cn: usize) {
        loop {
            // Calculate total cost for all items in depot
            let total_cost = self.get_depot_cost(cn);

            if total_cost == 0 {
                break;
            }

            let bank_balance = self.characters[cn].data[13];

            if total_cost > bank_balance {
                // Not enough money - find and sell cheapest item across all depot tabs
                let mut cheapest_value = 99999999;
                let mut cheapest_loc = None;
                let unlocked = self.depot_unlocked_tabs(cn);

                for tab in 0..unlocked {
                    for n in 0..DEPOT_SLOTS_PER_TAB {
                        let item_idx = self.depot_slot(cn, tab, n);
                        if item_idx != 0 {
                            let value = self
                                .do_item_value(item_idx as usize)
                                .saturating_mul(self.items[item_idx as usize].stack_count());
                            if value < cheapest_value {
                                cheapest_value = value;
                                cheapest_loc = Some((tab, n));
                            }
                        }
                    }
                }

                // If no items to sell, panic
                let (tab, slot) = match cheapest_loc {
                    Some(loc) => loc,
                    None => {
                        log::error!("PANIC: depot forced sale failed for cn={}", cn);
                        return;
                    }
                };

                // Sell the item for half its value
                let sell_value = cheapest_value / 2;

                let item_idx = self.depot_slot(cn, tab, slot);

                // Add proceeds to bank account
                self.characters[cn].data[13] += sell_value as i32;

                // Mark item as empty (destroyed)
                self.items[item_idx as usize].used = core::constants::USE_EMPTY;

                // Remove item from depot
                self.set_depot_slot(cn, tab, slot, 0);
                self.characters[cn].depot_sold += 1;

                let item_name = self.items[item_idx as usize].get_name().to_owned();

                chlog!(
                    cn,
                    "Bank sold {} for {}G {}S to pay for depot (tab {}, slot {})",
                    item_name,
                    sell_value / 100,
                    sell_value % 100,
                    tab + 1,
                    slot
                );
            } else {
                // Enough money - pay the cost
                self.characters[cn].data[13] -= total_cost;
                self.characters[cn].depot_cost += total_cost;
                break;
            }
        }
    }

    /// Helper function to calculate total depot storage cost
    ///
    /// Sums up the storage cost for all items currently in the depot.
    ///
    /// # Arguments
    /// * `cn` - Character index
    ///
    /// # Returns
    /// * Total storage cost for all depot items
    pub(crate) fn get_depot_cost(&mut self, cn: usize) -> i32 {
        let mut total = 0;
        let unlocked = self.depot_unlocked_tabs(cn);
        for tab in 0..unlocked {
            for n in 0..DEPOT_SLOTS_PER_TAB {
                let item_idx = self.depot_slot(cn, tab, n);
                if item_idx != 0 {
                    total += self.do_depot_cost(item_idx as usize);
                }
            }
        }
        total
    }

    /// Port of `do_depot_char(int cn, int co, int nr)` from `svr_do.cpp`
    ///
    /// Handles depot (bank storage) interactions for a character.
    /// Allows depositing items into depot, withdrawing items, and examining items.
    ///
    /// # Arguments
    /// * `cn` - Character performing the action
    /// * `co` - Target character (must be same as cn for depot)
    /// * `nr` - Action selector:
    ///   - 0-61: Withdraw item from depot slot
    ///   - 62+: Examine item in depot (nr-62 gives slot)
    ///   - If character has citem: Deposit that item
    pub(crate) fn do_depot_char(&mut self, cn: usize, co: usize, nr: i32) {
        // Validate parameters
        if co == 0 || co >= core::constants::MAXCHARS || !(0..124).contains(&nr) {
            return;
        }

        // Can only access own depot
        if cn != co {
            return;
        }

        // Check if in a bank or is god
        if !self.can_access_depot(cn) {
            return;
        }

        let active_tab = self.depot_active_tab(co);
        let citem = self.characters[cn].citem;

        if citem != 0 {
            // Depositing an item
            if citem & 0x80000000 != 0 {
                self.do_character_log(
                    cn,
                    FontColor::Green,
                    "Use #deposit to put money in the bank!\n",
                );
                return;
            }

            let item_idx = citem as usize;

            // Check if allowed to deposit
            if !self.do_maygive(cn, 0, item_idx) {
                self.do_character_log(cn, FontColor::Green, "You are not allowed to do that!\n");
                return;
            }

            let has_nodepot = self.items[item_idx].flags & ItemFlags::IF_NODEPOT.bits() != 0;

            if has_nodepot {
                self.do_character_log(cn, FontColor::Green, "You are not allowed to do that!\n");
                return;
            }

            let item_ref = c_string_to_str(&self.items[item_idx].reference).to_owned();

            // Top up matching depot stacks in the active tab first; only a remainder needs a new slot.
            let mut merged = 0;
            for n in 0..DEPOT_SLOTS_PER_TAB {
                let into = self.depot_slot(co, active_tab, n) as usize;
                if into != 0 {
                    merged += self.merge_item_stack(item_idx, into, 0);
                }
                if self.items[item_idx].used == core::constants::USE_EMPTY {
                    break;
                }
            }
            if merged > 0 {
                self.characters[co].set_do_update_flags();
            }
            if self.items[item_idx].used == core::constants::USE_EMPTY {
                self.characters[cn].citem = 0;
                self.do_character_log(
                    cn,
                    FontColor::Yellow,
                    &format!("You deposited {}.\n", item_ref),
                );
                chlog!(
                    cn,
                    "Deposited {} x {} into depot tab {} stacks",
                    merged,
                    item_ref,
                    active_tab + 1
                );
                return;
            }

            let storage_cost = self.do_depot_cost(item_idx);

            // Try to add to active depot tab
            if self.do_add_depot_in_tab(co, active_tab, item_idx) {
                self.characters[cn].citem = 0;

                let item_name = self.items[item_idx].get_name().to_owned();

                let message = if storage_cost == 0 {
                    format!("You deposited {}.\n", item_ref)
                } else {
                    // TICKS Astonian days pass per Earth day.
                    let earth_cost = storage_cost * TICKS;
                    format!(
                        "You deposited {}. The rent is {}G {}S per Astonian day or {}G {}S per Earth day.\n",
                        item_ref,
                        storage_cost / 100,
                        storage_cost % 100,
                        earth_cost / 100,
                        earth_cost % 100
                    )
                };
                self.do_character_log(cn, FontColor::Yellow, &message);

                chlog!(
                    cn,
                    "Deposited {} into depot tab {} (cost {}G {}S per tick)",
                    item_name,
                    active_tab + 1,
                    storage_cost / 100,
                    storage_cost % 100
                );
            } else {
                self.do_character_log(
                    cn,
                    FontColor::Green,
                    &format!("Depot tab {} is full.\n", active_tab + 1),
                );
            }
        } else {
            // Withdrawing or examining items
            if nr < 62 {
                // Withdraw item from active depot tab
                let item_idx = self.depot_slot(co, active_tab, nr as usize);

                if item_idx != 0 {
                    let gave_success = God::give_character_item(self, cn, item_idx as usize);

                    if gave_success {
                        self.set_depot_slot(co, active_tab, nr as usize, 0);

                        let item_ref =
                            c_string_to_str(&self.items[item_idx as usize].reference).to_owned();

                        let item_name = self.items[item_idx as usize].get_name().to_owned();

                        self.do_character_log(
                            cn,
                            FontColor::Yellow,
                            &format!("You took the {} from your depot.\n", item_ref),
                        );

                        chlog!(cn, "Took {} from depot tab {}", item_name, active_tab + 1);
                    } else {
                        let item_ref =
                            c_string_to_str(&self.items[item_idx as usize].reference).to_owned();

                        self.do_character_log(
                            cn,
                            FontColor::Green,
                            &format!(
                                "You cannot take the {} because your inventory is full.\n",
                                item_ref
                            ),
                        );
                    }
                }
            } else {
                // Examine item in active depot tab
                let exam_slot = (nr - 62) as usize;
                let item_idx = self.depot_slot(co, active_tab, exam_slot);

                if item_idx != 0 {
                    let item_name = self.items[item_idx as usize].get_name().to_owned();
                    let item_desc =
                        c_string_to_str(&self.items[item_idx as usize].description).to_owned();

                    self.do_character_log(cn, FontColor::Yellow, &format!("{}:\n", item_name));
                    self.do_character_log(cn, FontColor::Yellow, &format!("{}\n", item_desc));
                }
            }
        }
    }

    /// Displays depot information banner to the player.
    ///
    /// Shows introductory text about the depot storage system.
    ///
    /// # Arguments
    /// * `cn` - Character index
    pub(crate) fn do_depot(&mut self, cn: usize) {
        let message = if DEPOT_RENT_PERCENT == 0 {
            "This is your bank depot. You can store up to 62 items here for free.\n"
        } else {
            "This is your bank depot. You can store up to 62 items here. You have to pay rent for each item.\n"
        };
        self.do_character_log(cn, core::types::FontColor::Yellow, message);
        // Match original `do_depot`: immediately open the depot (shop-style) UI.
        self.do_look_depot(cn, cn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{add_test_player, attach_test_socket, logged_text, with_test_gs};

    #[test]
    fn depot_storage_is_free_and_items_remain_transferable_without_a_balance() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].flags |= CharacterFlags::God.bits();
            gs.items[10].used = core::constants::USE_ACTIVE;
            gs.items[10].value = 160_000;
            gs.items[10].power = 100;
            gs.items[10].flags = ItemFlags::IF_LABYDESTROY.bits();
            gs.characters[cn].citem = 10;
            gs.characters[cn].data[13] = -1;
            gs.characters[cn].depot_cost = 7;

            assert_eq!(gs.do_depot_cost(10), 0);
            gs.do_depot_char(cn, cn, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].depot[0], 10);
            let log = logged_text(gs, nr);
            assert!(log.contains("You deposited"));
            assert!(!log.contains("rent"));
            assert_eq!(gs.get_depot_cost(cn), 0);
            gs.do_pay_depot(cn);

            assert_eq!(gs.characters[cn].data[13], -1);
            assert_eq!(gs.characters[cn].depot[0], 10);
            assert_eq!(gs.items[10].used, core::constants::USE_ACTIVE);
            assert_eq!(gs.characters[cn].depot_sold, 0);
            assert_eq!(gs.characters[cn].depot_cost, 7);
            gs.do_depot_char(cn, cn, 0);
            assert_eq!(gs.characters[cn].depot[0], 0);
            assert!(gs.characters[cn].item.contains(&10));
        });
    }

    #[test]
    fn depot_tab_unlock_spends_bank_first_then_inventory_sequentially() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].flags |= CharacterFlags::God.bits();

            assert_eq!(gs.depot_unlocked_tabs(cn), 1);
            assert_eq!(gs.depot_active_tab(cn), 0);

            // Tab 2 costs 1g (100s). Bank has 40s, inventory has 100s -> takes 40s bank + 60s inv.
            gs.characters[cn].data[13] = 40;
            gs.characters[cn].gold = 100;
            gs.do_depot_unlock_tab(cn, 1);
            assert_eq!(gs.depot_unlocked_tabs(cn), 2);
            assert_eq!(gs.depot_active_tab(cn), 1);
            assert_eq!(gs.characters[cn].data[13], 0);
            assert_eq!(gs.characters[cn].gold, 40);

            // Duplicate click for tab 1 is ignored without charging.
            gs.do_depot_unlock_tab(cn, 1);
            assert_eq!(gs.depot_unlocked_tabs(cn), 2);
            assert_eq!(gs.characters[cn].gold, 40);

            // Skipping ahead to tab 3 (index 3) is ignored.
            gs.characters[cn].data[13] = 5_000;
            gs.do_depot_unlock_tab(cn, 3);
            assert_eq!(gs.depot_unlocked_tabs(cn), 2);
            assert_eq!(gs.characters[cn].data[13], 5_000);

            // Unlock Tab 3 (5g = 500s) purely from bank balance.
            gs.do_depot_unlock_tab(cn, 2);
            assert_eq!(gs.depot_unlocked_tabs(cn), 3);
            assert_eq!(gs.depot_active_tab(cn), 2);
            assert_eq!(gs.characters[cn].data[13], 4_500);
            assert_eq!(gs.characters[cn].gold, 40);

            // Insufficient funds for Tab 4 (10g = 1,000s).
            gs.characters[cn].data[13] = 500;
            gs.characters[cn].gold = 400;
            gs.do_depot_unlock_tab(cn, 3);
            assert_eq!(gs.depot_unlocked_tabs(cn), 3);
            assert_eq!(gs.characters[cn].data[13], 500);
            assert_eq!(gs.characters[cn].gold, 400);
        });
    }

    #[test]
    fn depot_sort_merges_stacks_and_orders_active_tab_like_inventory() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].flags |= CharacterFlags::God.bits();

            // Unlock Tab 2 and switch to it.
            gs.characters[cn].data[13] = 100;
            gs.do_depot_unlock_tab(cn, 1);
            assert_eq!(gs.depot_active_tab(cn), 1);

            // Create two stackable potions (value 10) and one valuable sword (value 500).
            gs.item_templates[5].future3[core::constants::ITEM_STACK_MAX_IDX] = 10;
            for (idx, val, temp, count) in [(10, 10, 5, 3), (11, 500, 9, 1), (12, 10, 5, 4)] {
                gs.items[idx].used = core::constants::USE_ACTIVE;
                gs.items[idx].value = val;
                gs.items[idx].temp = temp;
                gs.items[idx].carried = cn as u16;
                gs.items[idx].set_stack_count(count);
            }

            // Place sparsely in Tab 2.
            gs.set_depot_slot(cn, 1, 5, 10);
            gs.set_depot_slot(cn, 1, 12, 11);
            gs.set_depot_slot(cn, 1, 20, 12);
            // Put an item in Tab 1 to confirm sorting Tab 2 doesn't touch Tab 1.
            gs.characters[cn].depot[10] = 99;

            gs.do_depot_sort_tab(cn, 1);

            // Higher-value item first, merged stack second, trailing slots empty.
            assert_eq!(gs.depot_slot(cn, 1, 0), 11);
            assert_eq!(gs.depot_slot(cn, 1, 1), 10);
            assert_eq!(gs.items[10].stack_count(), 7);
            assert_eq!(gs.items[12].used, core::constants::USE_EMPTY);
            assert_eq!(gs.depot_slot(cn, 1, 2), 0);
            // Tab 1 untouched.
            assert_eq!(gs.characters[cn].depot[10], 99);
        });
    }

    #[test]
    fn shop_buy_and_sell_update_template_statistics() {
        with_test_gs(|gs| {
            let (player, _nr) = add_test_player(gs);
            let merchant = player + 1;

            let mapx = core::constants::SERVER_MAPX as usize;
            gs.globals.dlight = 255;

            gs.characters[player].x = 50;
            gs.characters[player].y = 50;
            gs.characters[player].gold = 10_000;
            gs.characters[player].flags |= CharacterFlags::Infrared.bits();
            gs.map[50 + 50 * mapx].ch = player as u32;
            gs.map[50 + 50 * mapx].light = 255;

            gs.characters[merchant].used = core::constants::USE_ACTIVE;
            gs.characters[merchant].flags = CharacterFlags::Merchant.bits();
            gs.characters[merchant].x = 51;
            gs.characters[merchant].y = 50;
            gs.characters[merchant].gold = 10_000;
            gs.characters[merchant].data[0] = 51;
            gs.map[51 + 50 * mapx].ch = merchant as u32;
            gs.map[51 + 50 * mapx].light = 255;

            // Template 51: stackable misc item worth 100s each.
            gs.item_templates[51].used = core::constants::USE_ACTIVE;
            gs.item_templates[51].flags = ItemFlags::IF_MISC.bits() | ItemFlags::IF_TAKE.bits();
            gs.item_templates[51].value = 100;
            gs.item_templates[51].future3[core::constants::ITEM_STACK_MAX_IDX] = 10;

            let merch_item = God::create_item(gs, 51).expect("create merchant item");
            gs.items[merch_item].carried = merchant as u16;
            gs.items[merch_item].set_stack_count(3);
            gs.characters[merchant].item[0] = merch_item as u32;

            // Buying from a merchant stack buys 1 item and increments t_bought by 1.
            gs.do_shop_char(player, merchant, 0, 0);
            assert_eq!(gs.item_templates[51].t_bought, 1);
            assert_eq!(gs.item_templates[51].t_sold, 0);

            // Selling a stack of 4 items increments t_sold by 4.
            let player_stack = God::create_item(gs, 51).expect("create player stack");
            assert_eq!(gs.items[player_stack].t_bought, 0);
            assert_eq!(gs.items[player_stack].t_sold, 0);
            gs.items[player_stack].carried = player as u16;
            gs.items[player_stack].set_stack_count(4);
            gs.characters[player].citem = player_stack as u32;

            gs.do_shop_char(player, merchant, 62, 0);
            assert_eq!(gs.item_templates[51].t_bought, 1);
            assert_eq!(gs.item_templates[51].t_sold, 4);
        });
    }
}
