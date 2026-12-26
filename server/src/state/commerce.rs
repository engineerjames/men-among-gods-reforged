use crate::state::inventory::{do_item_value, do_maygive};
use crate::state::logging::do_character_log;
use crate::state::stacking::{merge_item_stack, split_item_stack};
use crate::state::visibility::do_char_can_see;
use core::constants::{CharacterFlags, ItemFlags, TICKS};
use core::skills;
use core::string_operations::c_string_to_str;
use core::types::FontColor;

use crate::driver;
use crate::game_state::GameState;
use crate::god::God;

/// Percentage of the original depot rent currently charged.
const DEPOT_RENT_PERCENT: i32 = 0;

impl GameState {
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
        if !is_body
            && do_char_can_see(
                &self.map,
                &self.items,
                &self.characters,
                &self.globals,
                &mut self.see_map,
                &mut self.vis,
                cn,
                co,
            ) == 0
        {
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
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You want to sell money? Weird!\n",
                );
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
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!("{} doesn't buy those.\n", merchant_name),
                );
                return;
            }

            // Calculate price with barter; a stack sells as a whole.
            let count = self.items[item_idx].stack_count();
            let value = do_item_value(&self.items, item_idx);
            let price = barter(&self.characters, cn, value as i32, 0).saturating_mul(count as i32);

            // Check if merchant can afford it
            let merchant_gold = self.characters[co].gold;
            if merchant_gold < price {
                let merchant_ref = self.characters[co].get_reference().to_owned();
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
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
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Yellow,
                &format!("You sold {} for {}G {}S.\n", what, price / 100, price % 100),
            );

            // Update item template statistics
            let temp_id = self.items[item_idx].temp as usize;
            if temp_id > 0 && temp_id < core::constants::MAXTITEM {
                log::warn!(
                    "TODO: Should update t_sold for template {} after selling item {}",
                    temp_id,
                    item_name
                );
                // self.item_templates[temp_id].t_sold += 1;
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
                            let value = do_item_value(&self.items, item_idx);
                            let pr = barter(&self.characters, cn, value as i32, 1);

                            let player_gold = self.characters[cn].gold;
                            if player_gold < pr {
                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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
                            let Some(single) = split_item_stack(
                                &mut self.items,
                                &mut self.characters,
                                item_idx,
                                1,
                            ) else {
                                return;
                            };
                            single
                        } else {
                            if !God::take_from_char(
                                &mut self.items,
                                &mut self.characters,
                                item_idx,
                                co,
                            ) {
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

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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
                                    log::warn!(
                                        "TODO: Should update t_bought for template {} after buying item {}",
                                        temp_id,
                                        item_name
                                    );
                                    // self.item_templates[temp_id].t_bought += 1;
                                }
                            } else {
                                let item_name = self.items[item_idx].get_name().to_owned();

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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
                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
                                    cn,
                                    FontColor::Green,
                                    &format!(
                                        "You cannot buy the {} because your inventory is full.\n",
                                        item_ref
                                    ),
                                );
                            } else {
                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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
                            God::take_from_char(
                                &mut self.items,
                                &mut self.characters,
                                item_idx,
                                co,
                            );

                            let gave_success = God::give_character_item(self, cn, item_idx);

                            if gave_success {
                                let item_name = self.items[item_idx].get_name().to_owned();
                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                chlog!(cn, "Took {} from corpse", item_name);

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
                                    cn,
                                    FontColor::Yellow,
                                    &format!("You took a {}.\n", item_ref),
                                );
                            } else {
                                // Failed to give item - put it back
                                God::give_character_item(self, co, item_idx);

                                let item_ref =
                                    c_string_to_str(&self.items[item_idx].reference).to_owned();

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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
                            if !God::take_from_char(
                                &mut self.items,
                                &mut self.characters,
                                item_idx,
                                co,
                            ) {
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

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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

                                do_character_log(
                                    &self.characters,
                                    &mut self.outbox,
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

                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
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

                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Yellow,
                            &format!("{}:\n", item_name),
                        );
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Yellow,
                            &format!("{}\n", item_desc),
                        );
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

                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
                                cn,
                                FontColor::Yellow,
                                &format!("{}:\n", item_name),
                            );
                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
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

                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
                                cn,
                                FontColor::Yellow,
                                &format!("{}:\n", item_name),
                            );
                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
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
        let char_x = self.characters[cn].x;
        let char_y = self.characters[cn].y;
        let is_god = self.characters[cn].flags & CharacterFlags::God.bits() != 0;

        if !is_god {
            let map_idx = char_x as usize + char_y as usize * core::constants::SERVER_MAPX as usize;
            let in_bank = self.map[map_idx].flags & u64::from(core::constants::MF_BANK) != 0;

            if !in_bank {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You cannot access your depot outside a bank.\n",
                );
                return;
            }
        }

        let citem = self.characters[cn].citem;

        if citem != 0 {
            // Depositing an item
            if citem & 0x80000000 != 0 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "Use #deposit to put money in the bank!\n",
                );
                return;
            }

            let item_idx = citem as usize;

            // Check if allowed to deposit
            if !do_maygive(&self.items, cn, 0, item_idx) {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You are not allowed to do that!\n",
                );
                return;
            }

            let has_nodepot = self.items[item_idx].flags & ItemFlags::IF_NODEPOT.bits() != 0;

            if has_nodepot {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You are not allowed to do that!\n",
                );
                return;
            }

            let item_ref = c_string_to_str(&self.items[item_idx].reference).to_owned();

            // Top up matching depot stacks first; only a remainder needs a new slot.
            let mut merged = 0;
            for n in 0..62 {
                let into = self.characters[co].depot[n] as usize;
                if into != 0 {
                    merged +=
                        merge_item_stack(&mut self.items, &self.item_templates, item_idx, into, 0);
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
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Yellow,
                    &format!("You deposited {}.\n", item_ref),
                );
                chlog!(cn, "Deposited {} x {} into depot stacks", merged, item_ref);
                return;
            }

            let storage_cost = do_depot_cost(&mut self.items, item_idx);

            // Try to add to depot
            if do_add_depot(&mut self.characters, co, item_idx) {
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
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Yellow,
                    &message,
                );

                chlog!(
                    cn,
                    "Deposited {} into depot (cost {}G {}S per tick)",
                    item_name,
                    storage_cost / 100,
                    storage_cost % 100
                );
            }
        } else {
            // Withdrawing or examining items
            if nr < 62 {
                // Withdraw item from depot
                let item_idx = self.characters[co].depot[nr as usize];

                if item_idx != 0 {
                    let gave_success = God::give_character_item(self, cn, item_idx as usize);

                    if gave_success {
                        self.characters[co].depot[nr as usize] = 0;

                        let item_ref =
                            c_string_to_str(&self.items[item_idx as usize].reference).to_owned();

                        let item_name = self.items[item_idx as usize].get_name().to_owned();

                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Yellow,
                            &format!("You took the {} from your depot.\n", item_ref),
                        );

                        chlog!(cn, "Took {} from depot", item_name);
                    } else {
                        let item_ref =
                            c_string_to_str(&self.items[item_idx as usize].reference).to_owned();

                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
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
                // Examine item in depot
                let exam_slot = (nr - 62) as usize;
                let item_idx = self.characters[co].depot[exam_slot];

                if item_idx != 0 {
                    let item_name = self.items[item_idx as usize].get_name().to_owned();
                    let item_desc =
                        c_string_to_str(&self.items[item_idx as usize].description).to_owned();

                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Yellow,
                        &format!("{}:\n", item_name),
                    );
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Yellow,
                        &format!("{}\n", item_desc),
                    );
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
        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            core::types::FontColor::Yellow,
            message,
        );
        // Match original `do_depot`: immediately open the depot (shop-style) UI.
        self.do_look_depot(cn, cn);
    }
}
/// Calculates adjusted price based on character's barter skill.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Character index
/// * `opr` - Original price of the item
/// * `flag` - 1 if merchant is selling (player buying), 0 if merchant is buying (player selling)
///
/// # Returns
///
/// Adjusted price after applying barter skill.
pub(crate) fn barter(characters: &[core::types::Character], cn: usize, opr: i32, flag: i32) -> i32 {
    let barter_skill = i32::from(characters[cn].skill[skills::SK_BARTER][5]);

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

/// Port of `do_depot_cost(int in)` from `svr_do.cpp`
///
/// Calculates the storage cost for depositing an item in the depot.
/// Cost is based on item value, power, special flags, and the current rent rate.
///
/// # Arguments
/// * `items` - Item table.
/// * `item_idx` - The index of the item to calculate depot cost for
///
/// # Returns
/// * Storage cost in silver per Astonian day
pub(crate) fn do_depot_cost(items: &mut [core::types::Item], item_idx: usize) -> i32 {
    if DEPOT_RENT_PERCENT == 0 || item_idx == 0 || item_idx >= core::constants::MAXITEM {
        return 0;
    }

    let item = &mut items[item_idx];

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

/// Port of `do_add_depot(int cn, int in)` from `svr_do.cpp`
///
/// Adds an item to a character's depot storage.
/// Finds the first empty slot in the depot and stores the item there.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character index
/// * `item_idx` - The index of the item to add to depot
///
/// # Returns
/// * `true` - Item was successfully added to depot
/// * `false` - Depot is full (all 62 slots occupied)
pub(crate) fn do_add_depot(
    characters: &mut [core::types::Character],
    cn: usize,
    item_idx: usize,
) -> bool {
    // Find first empty depot slot
    let empty_slot = (0..62).find(|&n| characters[cn].depot[n] == 0);

    // If no empty slot found, depot is full
    let slot = match empty_slot {
        Some(n) => n,
        None => return false,
    };

    // Add item to depot slot
    characters[cn].depot[slot] = item_idx as u32;
    characters[cn].set_do_update_flags();

    true
}

/// Port of `do_pay_depot(int cn)` from `svr_do.cpp`
///
/// Handles depot storage fee payment. If the character doesn't have enough gold in
/// their bank account (data[13]), this function automatically sells the least valuable
/// items from the depot to cover the storage costs.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Character index
///
/// # Process
/// 1. Calculate total depot storage cost
/// 2. If not enough gold in bank account, sell cheapest depot items until enough funds
/// 3. Deduct storage cost from bank account
/// 4. Track total depot costs paid
pub(crate) fn do_pay_depot(
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
) {
    loop {
        // Calculate total cost for all items in depot
        let total_cost = get_depot_cost(items, characters, cn);

        if total_cost == 0 {
            break;
        }

        let bank_balance = characters[cn].data[13];

        if total_cost > bank_balance {
            // Not enough money - find and sell cheapest item
            let mut cheapest_value = 99999999;
            let mut cheapest_slot = None;

            for n in 0..62 {
                let item_idx = characters[cn].depot[n];
                if item_idx != 0 {
                    let value = do_item_value(items, item_idx as usize)
                        .saturating_mul(items[item_idx as usize].stack_count());
                    if value < cheapest_value {
                        cheapest_value = value;
                        cheapest_slot = Some(n);
                    }
                }
            }

            // If no items to sell, panic
            let slot = match cheapest_slot {
                Some(n) => n,
                None => {
                    log::error!("PANIC: depot forced sale failed for cn={}", cn);
                    return;
                }
            };

            // Sell the item for half its value
            let sell_value = cheapest_value / 2;

            let item_idx = characters[cn].depot[slot];

            // Add proceeds to bank account
            characters[cn].data[13] += sell_value as i32;

            // Mark item as empty (destroyed)
            items[item_idx as usize].used = core::constants::USE_EMPTY;

            // Remove item from depot
            characters[cn].depot[slot] = 0;
            characters[cn].depot_sold += 1;

            let item_name = items[item_idx as usize].get_name().to_owned();

            chlog!(
                cn,
                "Bank sold {} for {}G {}S to pay for depot (slot {})",
                item_name,
                sell_value / 100,
                sell_value % 100,
                slot
            );
        } else {
            // Enough money - pay the cost
            characters[cn].data[13] -= total_cost;
            characters[cn].depot_cost += total_cost;
            break;
        }
    }
}

/// Helper function to calculate total depot storage cost
///
/// Sums up the storage cost for all items currently in the depot.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `cn` - Character index
///
/// # Returns
/// * Total storage cost for all depot items
pub(crate) fn get_depot_cost(
    items: &mut [core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
) -> i32 {
    let mut total = 0;
    for n in 0..62 {
        let item_idx = characters[cn].depot[n];
        if item_idx != 0 {
            total += do_depot_cost(items, item_idx as usize);
        }
    }
    total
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

            assert_eq!(super::do_depot_cost(&mut gs.items, 10), 0);
            gs.do_depot_char(cn, cn, 0);
            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.characters[cn].depot[0], 10);
            let log = logged_text(gs, nr);
            assert!(log.contains("You deposited"));
            assert!(!log.contains("rent"));
            assert_eq!(super::get_depot_cost(&mut gs.items, &gs.characters, cn), 0);
            super::do_pay_depot(&mut gs.items, &mut gs.characters, cn);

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
}
