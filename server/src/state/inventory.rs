use crate::driver;
use crate::god::God;
use crate::state::combat::do_ransack_corpse;
use crate::state::logging::do_character_log;
use crate::state::stacking::{
    item_stack_limit, merge_inventory_stacks, merge_item_stack, split_item_stack,
};
use crate::state::stats::do_update_char;
use crate::state::visibility::do_char_can_see_item;

use crate::game_state::GameState;
use core::constants::{CharacterFlags, ItemFlags};
use core::string_operations::c_string_to_str;
use core::types::FontColor;
use std::cmp::Ordering;

impl GameState {
    /// Port of `do_give(cn, co)` from `svr_do.cpp`.
    ///
    /// Transfers the item currently on `cn`'s cursor (`citem`) to `co`.
    /// Behavior includes:
    /// - Handling encoded gold values (high-bit set) as currency transfers
    /// - Validating that an item may be given (`do_maygive`)
    /// - Special driver logic (e.g. holy water vs undead)
    /// - Respecting receiver's current cursor state (placing into their
    ///   inventory if needed via `God::give_character_item`)
    /// - Sending notifications and logging actions
    ///
    /// # Arguments
    /// * `cn` - Giver character id
    /// * `co` - Receiver character id
    ///
    /// # Returns
    /// * `true` on success, `false` on failure
    pub(crate) fn do_give(&mut self, cn: usize, co: usize) -> bool {
        // Check if giver has a carried item
        let citem = self.characters[cn].citem;

        if citem == 0 {
            self.characters[cn].cerrno = core::constants::ERR_FAILED as u16;
            return false;
        }

        // Set success error code
        self.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;

        // Update both characters
        self.characters[cn].set_do_update_flags();
        self.characters[co].set_do_update_flags();

        // Check if citem is gold (high bit set)
        if (citem & 0x80000000) != 0 {
            let gold_amount = citem & 0x7FFFFFFF;

            // Transfer gold
            self.characters[co].gold += gold_amount as i32;
            self.characters[cn].citem = 0;

            // Log messages
            let cn_name = self.characters[cn].get_name().to_owned();
            let co_name = self.characters[co].get_name().to_owned();
            let cn_is_player = self.characters[cn].flags & CharacterFlags::Player.bits() != 0;

            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Green,
                &format!("You give the gold to {}.\n", co_name),
            );
            do_character_log(
                &self.characters,
                &mut self.outbox,
                co,
                FontColor::Yellow,
                &format!(
                    "You got {}G {}S from {}.\n",
                    gold_amount / 100,
                    gold_amount % 100,
                    cn_name
                ),
            );

            if cn_is_player {
                log::info!(
                    "Character {} gives {} ({}) {}G {}S",
                    cn,
                    co_name,
                    co,
                    gold_amount / 100,
                    gold_amount % 100
                );
            }

            // Notify receiver
            self.do_notify_character(
                co as u32,
                i32::from(core::constants::NT_GIVE),
                cn as i32,
                0,
                gold_amount as i32,
                0,
            );

            // Update giver
            self.characters[cn].set_do_update_flags();

            return true;
        }

        // Handle regular item
        let item_idx = citem as usize;

        // Check if item may be given
        if !do_maygive(&self.items, cn, co, item_idx) {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "You're not allowed to do that!\n",
            );
            self.characters[cn].misc_action = core::constants::DR_IDLE as u16;
            return false;
        }

        // NPCs (quest hand-ins, holy water, ...) take one item off a stack;
        // players receive the whole stack.
        let co_is_player = self.characters[co].flags & CharacterFlags::Player.bits() != 0;
        if co_is_player || self.items[item_idx].stack_count() < 2 {
            return self.do_give_citem(cn, co, item_idx);
        }
        let Some(single) = split_item_stack(&mut self.items, &mut self.characters, item_idx, 1)
        else {
            self.characters[cn].misc_action = core::constants::DR_IDLE as u16;
            return false;
        };
        self.items[single].carried = cn as u16;
        self.characters[cn].citem = single as u32;
        let given = self.do_give_citem(cn, co, single);

        // A failed or rejected give may hand the single back (onto the cursor
        // or into the backpack); fold it into the stack again.
        let returned = self.characters[cn].citem as usize;
        self.characters[cn].citem = item_idx as u32;
        if let Some(slot) = (0..40).find(|&n| self.characters[cn].item[n] as usize == single) {
            self.characters[cn].item[slot] = 0;
        }
        let single_back = self.items[single].used != core::constants::USE_EMPTY
            && self.items[single].carried as usize == cn;
        if single_back
            && merge_item_stack(&mut self.items, &self.item_templates, single, item_idx, 0) == 0
        {
            self.stash_loose_item(cn, single);
        }
        if returned != 0 && returned != single && returned & 0x8000_0000 == 0 {
            self.stash_loose_item(cn, returned);
        }
        self.characters[cn].set_do_update_flags();
        given
    }

    /// Hands `cn`'s carried (non-gold) item `item_idx` to `co`.
    ///
    /// Second half of [`GameState::do_give`], after gold and permission checks.
    ///
    /// # Arguments
    /// * `cn` - Giver character id; `item_idx` must be their `citem`.
    /// * `co` - Receiver character id.
    /// * `item_idx` - The carried item being given.
    ///
    /// # Returns
    /// * `true` on success (the giver's `citem` is cleared), `false` on failure (unchanged).
    fn do_give_citem(&mut self, cn: usize, co: usize, item_idx: usize) -> bool {
        // Log the give action
        let item_name = self.items[item_idx].get_name().to_owned();
        let co_name = self.characters[co].get_name().to_owned();

        log::info!(
            "Character {} gives {} ({}) to {} ({})",
            cn,
            item_name,
            item_idx,
            co_name,
            co
        );

        // Special case: driver 31 (holy water) on undead
        let is_holy_water = self.items[item_idx].driver == 31;
        let co_is_undead = self.characters[co].flags & CharacterFlags::Undead.bits() != 0;
        let cn_has_nomagic = self.characters[cn].flags & CharacterFlags::NoMagic.bits() != 0;

        if is_holy_water && co_is_undead {
            if cn_has_nomagic {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "It doesn't work! An evil aura is present.\n",
                );
                self.characters[cn].misc_action = core::constants::DR_IDLE as u16;
                return false;
            }

            // Deal damage to undead
            let damage = self.items[item_idx].data[0];
            self.do_hurt(cn, co, damage as i32, 2);

            // Destroy the item
            self.items[item_idx].used = core::constants::USE_EMPTY;
            self.characters[cn].citem = 0;

            return true;
        }

        // Check for shop destroy flag
        let co_is_player = self.characters[co].flags & CharacterFlags::Player.bits() != 0;
        let has_shop_destroy =
            self.items[item_idx].flags & core::constants::ItemFlags::IF_SHOPDESTROY.bits() != 0;

        if co_is_player && has_shop_destroy {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "Beware! The gods see what you're doing.\n",
            );
        }

        // Transfer the item
        let receiver_has_citem = self.characters[co].citem != 0;

        if receiver_has_citem {
            // Receiver already has a carried item, try to put it in their inventory
            let success = God::give_character_item(self, co, item_idx);

            if success {
                self.characters[cn].citem = 0;
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!("You give {} to {}.\n", item_name, co_name),
                );
            } else {
                self.characters[cn].misc_action = core::constants::DR_IDLE as u16;
                return false;
            }
        } else {
            // Receiver doesn't have a carried item, give it directly
            self.characters[cn].citem = 0;
            self.characters[co].citem = item_idx as u32;

            self.items[item_idx].carried = co as u16;

            self.characters[cn].set_do_update_flags();

            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Green,
                &format!("You give {} to {}.\n", item_name, co_name),
            );
        }

        // Notify receiver
        self.do_notify_character(
            co as u32,
            i32::from(core::constants::NT_GIVE),
            cn as i32,
            item_idx as i32,
            0,
            0,
        );

        true
    }

    /// Port of `do_look_item(cn, in)` from `svr_do.cpp`.
    ///
    /// Presents detailed information about an item to a character, including:
    /// - Description text and build-mode metadata
    /// - Condition/aging/damage status and colored messaging
    /// - Comparison with the currently carried item (if any)
    /// - Special-case driver behavior (tombstone ransack, career pole checks)
    ///
    /// Access checks are performed to ensure the viewer either owns or can see
    /// the item. Additional god/build-mode information is printed when
    /// applicable.
    ///
    /// # Arguments
    /// * `cn` - Viewer character id
    /// * `item_idx` - Item index to inspect
    pub(crate) fn do_look_item(&mut self, cn: usize, item_idx: usize) {
        // Determine if item is active
        let act = if self.items[item_idx].active != 0 {
            1
        } else {
            0
        };

        // Check if character has the item in inventory or worn
        let mut has_item = false;

        // Check inventory
        for n in 0..40 {
            if self.characters[cn].item[n] == item_idx as u32 {
                has_item = true;
                break;
            }
        }

        // Check worn items if not found in inventory
        if !has_item {
            for n in 0..20 {
                if self.characters[cn].worn[n] == item_idx as u32 {
                    has_item = true;
                    break;
                }
            }
        }

        // If character doesn't have item, check if they can see it
        if !has_item
            && do_char_can_see_item(
                &self.map,
                &self.items,
                &self.characters,
                &self.globals,
                &mut self.see_map,
                &mut self.vis,
                cn,
                item_idx,
            ) == 0
        {
            return;
        }

        // Check if item has special look driver
        let has_lookspecial = self.items[item_idx].flags & ItemFlags::IF_LOOKSPECIAL.bits() != 0;

        if has_lookspecial {
            crate::driver::look_driver(
                &self.items,
                &self.item_templates,
                &self.characters,
                &mut self.outbox,
                cn,
                item_idx,
            );
        } else {
            // Show item description
            let description = self.items[item_idx].description;
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Green,
                &format!("{}\n", c_string_to_str(&description)),
            );
            let count = self.items[item_idx].stack_count();
            if count > 1 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!(
                        "There are {count} in this stack (at most {}).\n",
                        item_stack_limit(&self.items, &self.item_templates, item_idx)
                    ),
                );
            }

            // Show condition if item has aging or damage
            let max_age_0 = self.items[item_idx].max_age[act];
            let max_age_1 = self.items[item_idx].max_age[if act == 0 { 1 } else { 0 }];
            let max_damage = self.items[item_idx].max_damage;
            let damage_state = self.items[item_idx].damage_state;

            if max_age_0 != 0 || max_age_1 != 0 || max_damage != 0 {
                let condition_msg = match damage_state {
                    0 => "It's in perfect condition.\n",
                    1 => "It's showing signs of age.\n",
                    2 => "It's fairly old.\n",
                    3 => "It is old.\n",
                    4 => "It is very old and battered.\n",
                    _ => "",
                };

                if !condition_msg.is_empty() {
                    let color = if damage_state >= 4 {
                        FontColor::Yellow
                    } else {
                        FontColor::Green
                    };
                    do_character_log(&self.characters, &mut self.outbox, cn, color, condition_msg);
                }
            }

            // Show god-mode info
            let is_god = self.characters[cn].flags & CharacterFlags::God.bits() != 0;

            if is_god {
                let temp = self.items[item_idx].temp;
                let value = self.items[item_idx].value;
                let active = self.items[item_idx].active;
                let sprite_0 = self.items[item_idx].sprite[0];
                let sprite_1 = self.items[item_idx].sprite[1];
                let max_age_0 = self.items[item_idx].max_age[0];
                let max_age_1 = self.items[item_idx].max_age[1];
                let curr_age_0 = self.items[item_idx].current_age[0];
                let curr_age_1 = self.items[item_idx].current_age[1];
                let max_damage = self.items[item_idx].max_damage;
                let curr_damage = self.items[item_idx].current_damage;

                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!(
                        "ID={}, Temp={}, Value: {}G {}S.\n",
                        item_idx,
                        temp,
                        value / 100,
                        value % 100
                    ),
                );
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!("active={}, sprite={}/{}\n", active, sprite_0, sprite_1),
                );
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!(
                        "max_age={}/{}, current_age={}/{}\n",
                        max_age_0, max_age_1, curr_age_0, curr_age_1
                    ),
                );
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    &format!(
                        "max_damage={}, current_damage={}\n",
                        max_damage, curr_damage
                    ),
                );
            }

            // Compare with carried item if present
            let citem = self.characters[cn].citem;

            if citem != 0 && (citem & 0x80000000) == 0 {
                let citem_idx = citem as usize;

                // Validate carried item
                if citem_idx > 0 && citem_idx < core::constants::MAXITEM {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Green,
                        " \n",
                    );

                    let citem_name = self.items[citem_idx].get_name().to_owned();
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Green,
                        &format!("You compare it with a {}:\n", citem_name),
                    );

                    // Compare weapon stats
                    let weapon_this = self.items[item_idx].weapon[0];
                    let weapon_carried = self.items[citem_idx].weapon[0];
                    let name_this = self.items[item_idx].get_name().to_owned();

                    if weapon_this > weapon_carried {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            &format!("A {} is the better weapon.\n", name_this),
                        );
                    } else if weapon_this < weapon_carried {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            &format!("A {} is the better weapon.\n", citem_name),
                        );
                    } else {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            "No difference as a weapon.\n",
                        );
                    }

                    // Compare armor stats
                    let armor_this = self.items[item_idx].armor[0];
                    let armor_carried = self.items[citem_idx].armor[0];

                    if armor_this > armor_carried {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            &format!("A {} is the better armor.\n", name_this),
                        );
                    } else if armor_this < armor_carried {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            &format!("A {} is the better armor.\n", citem_name),
                        );
                    } else {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Green,
                            "No difference as armor.\n",
                        );
                    }
                }
            } else {
                // No carried item - show item_info if identified
                let is_identified =
                    self.items[item_idx].flags & ItemFlags::IF_IDENTIFIED.bits() != 0;

                if is_identified {
                    driver::item_info(
                        &self.items,
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        item_idx,
                        1,
                    );
                }
            }

            // Special case: tombstone remote scan
            let item_temp = self.items[item_idx].temp;
            let item_data_0 = self.items[item_idx].data[0];

            if item_temp == core::constants::IT_TOMBSTONE as u16 && item_data_0 != 0 {
                do_ransack_corpse(
                    &mut self.items,
                    &self.characters,
                    &mut self.outbox,
                    item_data_0 as usize,
                    cn,
                    "In the tombstone you notice %s!\n",
                );
            }

            // Special case: driver 57 (career pole check)
            let item_driver = self.items[item_idx].driver;
            if item_driver == 57 {
                let points_tot = self.characters[cn].points_tot;
                let data_4 = self.items[item_idx].data[4];

                let percent = std::cmp::min(100, (100 * (points_tot / 10)) / (data_4 as i32 + 1));

                if percent < 50 {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Yellow,
                        "You sense that it's too early in your career to touch this pole.\n",
                    );
                } else if percent < 70 {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Yellow,
                        "You sense that it's a bit early in your career to touch this pole.\n",
                    );
                }
            }
        }
    }
}
/// Port of `do_sort(cn, order)` from `svr_do.cpp`.
///
/// Sorts a character's inventory according to a custom order string. The
/// order string contains single-letter sort keys (for example 'w' for
/// weapons, 'a' for armor, 'v' for value, etc.) which are applied in
/// sequence. Empty inventory slots are moved to the end.
///
/// # Arguments
/// * `item_table` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `cn` - Character id whose inventory will be sorted
/// * `order` - Sort order string composed of single-character keys
pub(crate) fn do_sort(
    item_table: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
    order: &str,
) {
    merge_inventory_stacks(item_table, item_templates, characters, cn);

    // Get a copy of the items array to sort
    let mut items = characters[cn].item;

    // Sort using custom comparison function based on order string
    items.sort_by(|&a, &b| qsort_compare(item_table, a as usize, b as usize, order));

    // Write sorted items back
    characters[cn].item = items;

    // Update character to send changes to client
    do_update_char(characters, cn);
}

/// Permanently destroys the item the character is holding on the cursor.
///
/// Used by the `/trash` command and the inventory trash can. Carried gold
/// (`citem` with the `0x80000000` bit) is never destroyed.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character whose carried item is destroyed.
pub(crate) fn do_trash_citem(
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    let citem = characters[cn].citem;
    if (citem & 0x80000000) != 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You cannot trash gold.\n",
        );
        return;
    }
    let in_idx = citem as usize;
    if !core::types::Item::is_sane_item(in_idx) || items[in_idx].used != core::constants::USE_ACTIVE
    {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You are not holding anything to trash.\n",
        );
        return;
    }

    let name = items[in_idx].get_name().to_owned();
    chlog!(cn, "Trashed carried item {} ({})", name, in_idx);
    items[in_idx].used = core::constants::USE_EMPTY;
    characters[cn].citem = 0;
    do_update_char(characters, cn);
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("You destroyed the {}.\n", name),
    );
}

/// Port of the `qsort_proc(in1, in2, order)` comparator from `svr_do.cpp`.
///
/// Comparison routine used by `do_sort` to order two item indices based on
/// the provided `order` string. Handles empty slots, type-based checks
/// (weapon/armor/consumable), and numeric comparisons (hp/end/mana/value),
/// with a stable fallback on `temp` to preserve determinism.
///
/// # Arguments
/// * `items` - Item table.
/// * `in1` - Item index for the first item (0 means empty slot)
/// * `in2` - Item index for the second item (0 means empty slot)
/// * `order` - Sort order string influencing comparison
///
/// # Returns
/// * `Ordering` indicating the sort relation of `in1` and `in2`.
pub(crate) fn qsort_compare(
    items: &[core::types::Item],
    in1: usize,
    in2: usize,
    order: &str,
) -> std::cmp::Ordering {
    // Handle empty slots - they go to the end
    if in1 == 0 && in2 == 0 {
        return Ordering::Equal;
    }
    if in1 != 0 && in2 == 0 {
        return Ordering::Less;
    }
    if in1 == 0 && in2 != 0 {
        return Ordering::Greater;
    }

    // Compare based on order string criteria
    let item1 = &items[in1];
    let item2 = &items[in2];

    for ch in order.chars() {
        match ch {
            'w' => {
                // Sort by weapon
                let is_weapon1 = item1.flags & core::constants::ItemFlags::IF_WEAPON.bits() != 0;
                let is_weapon2 = item2.flags & core::constants::ItemFlags::IF_WEAPON.bits() != 0;
                if is_weapon1 && !is_weapon2 {
                    return Ordering::Less;
                }
                if !is_weapon1 && is_weapon2 {
                    return Ordering::Greater;
                }
            }
            'a' => {
                // Sort by armor
                let is_armor1 = item1.flags & core::constants::ItemFlags::IF_ARMOR.bits() != 0;
                let is_armor2 = item2.flags & core::constants::ItemFlags::IF_ARMOR.bits() != 0;
                if is_armor1 && !is_armor2 {
                    return Ordering::Less;
                }
                if !is_armor1 && is_armor2 {
                    return Ordering::Greater;
                }
            }
            'p' => {
                // Sort by usable/consumable (use-destroy)
                let is_usedestroy1 =
                    item1.flags & core::constants::ItemFlags::IF_USEDESTROY.bits() != 0;
                let is_usedestroy2 =
                    item2.flags & core::constants::ItemFlags::IF_USEDESTROY.bits() != 0;
                if is_usedestroy1 && !is_usedestroy2 {
                    return Ordering::Less;
                }
                if !is_usedestroy1 && is_usedestroy2 {
                    return Ordering::Greater;
                }
            }
            'h' => {
                // Sort by HP (higher first)
                if item1.hp[0] > item2.hp[0] {
                    return Ordering::Less;
                }
                if item1.hp[0] < item2.hp[0] {
                    return Ordering::Greater;
                }
            }
            'e' => {
                // Sort by endurance (higher first)
                if item1.end[0] > item2.end[0] {
                    return Ordering::Less;
                }
                if item1.end[0] < item2.end[0] {
                    return Ordering::Greater;
                }
            }
            'm' => {
                // Sort by mana (higher first)
                if item1.mana[0] > item2.mana[0] {
                    return Ordering::Less;
                }
                if item1.mana[0] < item2.mana[0] {
                    return Ordering::Greater;
                }
            }
            'v' => {
                // Sort by value (higher first)
                if item1.value > item2.value {
                    return Ordering::Less;
                }
                if item1.value < item2.value {
                    return Ordering::Greater;
                }
            }
            _ => {
                // Unknown character, skip
            }
        }
    }

    // Fall back to sort by value
    if item1.value > item2.value {
        return Ordering::Less;
    }
    if item1.value < item2.value {
        return Ordering::Greater;
    }

    // Finally sort by temp (to maintain stability)
    if item1.temp > item2.temp {
        return Ordering::Greater;
    }
    if item1.temp < item2.temp {
        return Ordering::Less;
    }

    Ordering::Equal
}

/// Port of `do_maygive(cn, co, in)` from `svr_do.cpp`.
///
/// Determines whether an item may be given or dropped from one character
/// to another. Currently implements a small set of protections (for
/// example preventing giving lag-scroll items). The function returns
/// `true` for items that are allowed to be transferred.
///
/// # Arguments
/// * `items` - Item table.
/// * `_cn` - Giver character id (retained for API compatibility)
/// * `_co` - Receiver character id (retained for API compatibility)
/// * `item_idx` - Item index to check
///
/// # Returns
/// * `true` if the item may be given/dropped
/// * `false` if the item is disallowed (e.g., lag scroll)
pub(crate) fn do_maygive(
    items: &[core::types::Item],
    _cn: usize,
    _co: usize,
    item_idx: usize,
) -> bool {
    // Check if item index is valid
    if !(1..core::constants::MAXITEM).contains(&item_idx) {
        return true; // Invalid items are considered "may give" (will be handled elsewhere)
    }

    // Check if item is a lag scroll - these cannot be given/dropped
    let is_lagscroll = if item_idx < items.len() {
        items[item_idx].temp == core::constants::IT_LAGSCROLL as u16
    } else {
        false
    };

    if is_lagscroll {
        return false; // Lag scrolls cannot be given
    }

    true // All other items may be given
}

/// Port of `do_item_value(in)` from `svr_do.cpp`.
///
/// Returns the stored value of an item used in economic calculations.
/// Performs bounds-checking on the provided index and returns 0 for
/// invalid indices.
///
/// # Arguments
/// * `items` - Item table.
/// * `item_idx` - Item index to query
///
/// # Returns
/// * Item value in copper/lowest unit (u32), or 0 when `item_idx` invalid
pub(crate) fn do_item_value(items: &[core::types::Item], item_idx: usize) -> u32 {
    if !(1..core::constants::MAXITEM).contains(&item_idx) {
        return 0;
    }

    items[item_idx].value
}
