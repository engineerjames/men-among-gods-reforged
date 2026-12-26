use crate::state::communication::resolve_char_target;
use crate::state::logging::{do_character_log, do_sayx};
use crate::state::player_actions::do_afk;
use crate::state::stacking::{item_stack_limit, items_stack, merge_item_stack};
use crate::state::stats::do_update_char;
use crate::state::visibility::{can_go, do_add_light};
use core::{
    ban_store::{BanRecord, BanTarget, ipv4_to_string, parse_ipv4},
    constants::{
        ArmorType, CharacterFlags, DX_DOWN, DX_LEFT, DX_LEFTDOWN, DX_LEFTUP, DX_RIGHT,
        DX_RIGHTDOWN, DX_RIGHTUP, DX_UP, MagicArmorType, character_flags_name,
    },
    logout_reasons::LogoutReason,
    ranks, skills,
    string_operations::c_string_to_str,
    traits,
    types::{Character, Map},
};

use server::valkey::ban as valkey_ban;
use server::valkey::tick_worker::{BanWriteAction, BanWriteRequest};

use crate::{
    area, chlog, driver, effect::EffectManager, game_state::GameState, helpers, player, populate,
    state::communication::CharTargetKind,
};

pub struct God {}
impl God {
    /// Drop a character near the target using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `character_id` - Character id used by this function.
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    /// * `backup_x` - Value passed to `drop_char_fuzzy_large`.
    /// * `backup_y` - Value passed to `drop_char_fuzzy_large`.
    ///
    /// # Returns
    ///
    /// * `true` when `drop_char_fuzzy_large` succeeds or the condition is met, otherwise `false`.
    pub fn drop_char_fuzzy_large(
        gs: &mut GameState,
        character_id: usize,
        x: usize,
        y: usize,
        backup_x: usize,
        backup_y: usize,
    ) -> bool {
        let x_m1 = x.saturating_sub(1);
        let x_m2 = x.saturating_sub(2);
        let y_m1 = y.saturating_sub(1);
        let y_m2 = y.saturating_sub(2);

        let positions_to_try: [(usize, usize); 25] = [
            (x, y),
            (x + 1, y),
            (x_m1, y),
            (x, y + 1),
            (x, y_m1),
            (x + 1, y + 1),
            (x + 1, y_m1),
            (x_m1, y + 1),
            (x_m1, y_m1),
            (x + 2, y_m2),
            (x + 2, y_m1),
            (x + 2, y),
            (x + 2, y + 1),
            (x + 2, y + 2),
            (x_m2, y_m2),
            (x_m2, y_m1),
            (x_m2, y),
            (x_m2, y + 1),
            (x_m2, y + 2),
            (x_m1, y + 2),
            (x, y + 2),
            (x + 1, y + 2),
            (x_m1, y_m2),
            (x, y_m2),
            (x + 1, y_m2),
        ];

        for (try_x, try_y) in positions_to_try.iter() {
            let early_return = can_go(
                &gs.map,
                &gs.items,
                &mut gs.vis,
                backup_x as i32,
                backup_y as i32,
                *try_x as i32,
                *try_y as i32,
            ) != 0
                && Self::drop_char(gs, character_id, *try_x, *try_y);

            if early_return {
                return true;
            }
        }

        false
    }

    /// Create an item using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `item_templates` - Item template table.
    /// * `characters` - Character table.
    pub(crate) fn create_item(
        items: &mut [core::types::Item],
        item_templates: &[core::types::Item],
        characters: &mut [core::types::Character],
        template_id: usize,
    ) -> Option<usize> {
        if !core::types::Item::is_sane_item_template(template_id) {
            return None;
        }

        if item_templates[template_id].used == core::constants::USE_EMPTY {
            log::error!(
                "Attempted to create item with an unused template ID: {}",
                template_id
            );
            return None;
        }

        if item_templates[template_id].is_unique() {
            // Check if the unique item already exists
            for item in items.iter() {
                if item.used != core::constants::USE_EMPTY && item.temp as usize == template_id {
                    log::error!(
                        "Attempted to create unique item with template ID {} but it already exists.",
                        template_id
                    );
                    return None;
                }
            }
        }

        let free_item_id = Self::get_free_item_slot(items, characters).unwrap_or_else(|| {
            log::error!("No free item slots available to create new item.");
            0
        });

        let template_copy = item_templates[template_id];
        items[free_item_id] = template_copy;
        items[free_item_id].temp = template_id as u16;

        Some(free_item_id)
    }

    // TODO: Optimize this later
    /// Find a free item slot in the global item array.
    ///
    /// Returns `Some(index)` when a free slot is found, otherwise `None`.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `characters` - Character table.
    pub(crate) fn get_free_item_slot(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
    ) -> Option<usize> {
        for item_id in 1..core::constants::MAXITEM {
            if items[item_id].used != core::constants::USE_EMPTY {
                continue;
            }

            // Safety net: if an item was destroyed but left referenced by a character,
            // reusing this slot would make the client briefly show it as a different
            // template before server-side validity checks clear it.
            let carried = items[item_id].carried as usize;
            if carried != 0 {
                if Character::is_sane_character(carried) {
                    let ch = &mut characters[carried];
                    if ch.citem as usize == item_id {
                        ch.citem = 0;
                    }
                    for slot in 0..40 {
                        if ch.item[slot] as usize == item_id {
                            ch.item[slot] = 0;
                        }
                    }
                    for slot in 0..20 {
                        if ch.worn[slot] as usize == item_id {
                            ch.worn[slot] = 0;
                        }
                        if ch.spell[slot] as usize == item_id {
                            ch.spell[slot] = 0;
                        }
                    }
                    for slot in 0..62 {
                        if ch.depot[slot] as usize == item_id {
                            ch.depot[slot] = 0;
                        }
                    }
                    ch.set_do_update_flags();
                }

                items[item_id].carried = 0;
                items[item_id].x = 0;
                items[item_id].y = 0;
            }

            return Some(item_id);
        }
        None
    }

    // Implementation of god_give_char from svr_god.cpp

    /// Give an item to a character using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `character_id` - Character id used by this function.
    /// * `item_id` - Item id or index used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `give_character_item` succeeds or the condition is met, otherwise `false`.
    pub fn give_character_item(gs: &mut GameState, character_id: usize, item_id: usize) -> bool {
        if !core::types::Item::is_sane_item(item_id) {
            log::error!("Invalid item ID {} when giving item.", item_id);
            return false;
        }

        if !gs.characters[character_id].is_living_character(character_id) {
            log::error!("Invalid character ID {} when giving item.", character_id);
            return false;
        }

        let (old_x, old_y, old_carried, old_active, old_light_inactive, old_light_active) = {
            let item = &gs.items[item_id];
            (
                item.x,
                item.y,
                item.carried,
                item.active,
                item.light[0],
                item.light[1],
            )
        };

        // If the item is currently on the ground, ensure the map no longer references it
        // before we move it into inventory. Otherwise, the item GC will later notice the
        // map->item mismatch and clear the tile, which can produce visible sprite glitches.
        if old_carried == 0 && Map::is_sane_coordinates(old_x as usize, old_y as usize) {
            let map_index =
                (old_x as usize) + (old_y as usize) * core::constants::SERVER_MAPX as usize;

            let map_it = gs.map[map_index].it;
            if map_it == item_id as u32 {
                let light_value = if old_active != 0 {
                    old_light_active
                } else {
                    old_light_inactive
                };

                if light_value != 0 {
                    do_add_light(
                        &mut gs.map,
                        &gs.items,
                        &gs.characters,
                        &gs.globals,
                        &mut gs.see_map,
                        &mut gs.vis,
                        i32::from(old_x),
                        i32::from(old_y),
                        -i32::from(light_value),
                    );
                }

                gs.map[map_index].it = 0;
            }
        }

        let item_name = gs.items[item_id].get_name().to_owned();
        let char_name = gs.characters[character_id].get_name().to_owned();
        log::debug!(
            "Attempting to give item '{}' to character '{}'",
            item_name,
            char_name,
        );

        if let Some(slot) = Self::stack_into_inventory(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            character_id,
            item_id,
        ) {
            gs.characters[character_id].item[slot] = item_id as u32;
            gs.items[item_id].x = 0;
            gs.items[item_id].y = 0;
            gs.items[item_id].carried = character_id as u16;
            gs.characters[character_id].set_do_update_flags();
            true
        } else {
            log::error!(
                "No free inventory slots available for character '{}' (ID {}).",
                char_name,
                character_id
            );
            false
        }
    }

    /// Pick the backpack slot for `item_id`, folding it into matching stacks.
    ///
    /// `item_id` always survives as the item that ends up in the returned
    /// slot, so callers may keep using it after [`God::give_character_item`].
    /// Matching partial stacks are absorbed into it (their ids are freed):
    ///
    /// 1. If the partial stacks have room for all of `item_id`, the overflow
    ///    tops up the later partials and the first partial is absorbed (its
    ///    slot is reused).
    /// 2. Otherwise, with a free slot, partial stacks are topped up from
    ///    `item_id` (keeping at least one) and the free slot is used.
    ///
    /// Nothing changes when no slot can be found.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `item_templates` - Item template table.
    /// * `characters` - Character table.
    /// * `character_id` - Receiving character.
    /// * `item_id` - Item (stack) being given.
    ///
    /// # Returns
    ///
    /// * The backpack slot that `item_id` should occupy (now empty or holding a
    ///   freed stack), or `None` when the backpack has no room.
    fn stack_into_inventory(
        items: &mut [core::types::Item],
        item_templates: &[core::types::Item],
        characters: &mut [core::types::Character],
        character_id: usize,
        item_id: usize,
    ) -> Option<usize> {
        let limit = item_stack_limit(items, item_templates, item_id);
        let free_slot = characters[character_id].get_next_inventory_slot();
        if limit <= 1 {
            return free_slot;
        }
        let partials: Vec<usize> = (0..40)
            .filter(|&slot| {
                let other = characters[character_id].item[slot] as usize;
                items_stack(items, item_templates, item_id, other)
                    && items[other].stack_count() < limit
            })
            .collect();
        let count = items[item_id].stack_count();
        let held =
            |chars: &[core::types::Character], slot: usize| chars[character_id].item[slot] as usize;

        let room: u32 = partials
            .iter()
            .map(|&slot| limit - items[held(characters, slot)].stack_count())
            .sum();
        let Some((&first, rest)) = partials.split_first().filter(|_| room >= count) else {
            let free_slot = free_slot?;
            for &slot in &partials {
                let other = held(characters, slot);
                merge_item_stack(items, item_templates, item_id, other, 1);
            }
            return Some(free_slot);
        };
        for &slot in rest {
            let overflow = (items[item_id].stack_count()
                + items[held(characters, first)].stack_count())
            .saturating_sub(limit);
            if overflow == 0 {
                break;
            }
            let other = held(characters, slot);
            let keep = items[item_id].stack_count() - overflow;
            merge_item_stack(items, item_templates, item_id, other, keep);
        }
        let other = held(characters, first);
        merge_item_stack(items, item_templates, other, item_id, 0);
        characters[character_id].item[first] = 0;
        Some(first)
    }

    /// Transfer a character using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `character_id` - Character id used by this function.
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `transfer_char` succeeds or the condition is met, otherwise `false`.
    pub fn transfer_char(gs: &mut GameState, character_id: usize, x: usize, y: usize) -> bool {
        if !Character::is_sane_character(character_id) || !Map::is_sane_coordinates(x, y) {
            log::error!(
                "Invalid character ID {} or coordinates ({}, {}) in transfer_char",
                character_id,
                x,
                y
            );
            return false;
        }

        let character = &mut gs.characters[character_id];
        character.status = 0;
        character.attack_cn = 0;
        character.skill_nr = 0;
        character.goto_x = x as u16;
        character.goto_y = y as u16; // TODO: This was missing before... should this be here?

        let positions_to_try: [(usize, usize); 5] = [
            (x, y),
            (x + 3, y),
            (x, y + 3),
            (x.saturating_sub(3), y),
            (x, y.saturating_sub(3)),
        ];

        for (try_x, try_y) in positions_to_try.iter() {
            if Self::drop_char_fuzzy_large(gs, character_id, *try_x, *try_y, x, y) {
                Self::move_companions_with_owner(gs, character_id);
                return true;
            }
        }

        false
    }

    /// Brings a player's live Ghost Companion(s) along after `transfer_char`
    /// relocates them.
    ///
    /// Covers both the base `CHD_COMPANION` slot and the `CHD_COMPANION2`
    /// slot granted by the Kindred Spirit talent, so both companions follow
    /// when a player recalls, steps on a portal/hole/ladder, uses a
    /// teleport/lag scroll, is moved by `/goto`, or dies and is returned to
    /// their temple.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `owner_id` - Character id that was just transferred.
    fn move_companions_with_owner(gs: &mut GameState, owner_id: usize) {
        if (gs.characters[owner_id].flags & CharacterFlags::Player.bits()) == 0 {
            return;
        }

        let (x, y) = (
            gs.characters[owner_id].x as usize,
            gs.characters[owner_id].y as usize,
        );

        for slot in [
            core::constants::CHD_COMPANION,
            core::constants::CHD_COMPANION2,
        ] {
            let cc = gs.characters[owner_id].data[slot] as usize;
            if cc == 0 || !Character::is_sane_character(cc) {
                continue;
            }
            if gs.characters[cc].data[63] != owner_id as i32
                || gs.characters[cc].temp != core::constants::CT_COMPANION as u16
                || gs.characters[cc].used == core::constants::USE_EMPTY
                || (gs.characters[cc].flags & CharacterFlags::Body.bits()) != 0
                || (gs.characters[cc].x as usize == x && gs.characters[cc].y as usize == y)
            {
                continue;
            }
            Self::transfer_char(gs, cc, x, y);
        }
    }

    /// Place a character near a tile using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `character_id` - Character id used by this function.
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `drop_char_fuzzy` succeeds or the condition is met, otherwise `false`.
    pub fn drop_char_fuzzy(gs: &mut GameState, character_id: usize, x: usize, y: usize) -> bool {
        let x_m1 = x.saturating_sub(1);
        let x_m2 = x.saturating_sub(2);
        let y_m1 = y.saturating_sub(1);
        let y_m2 = y.saturating_sub(2);

        let positions_to_try: [(usize, usize); 25] = [
            (x, y),
            (x + 1, y),
            (x_m1, y),
            (x, y + 1),
            (x, y_m1),
            (x + 1, y + 1),
            (x + 1, y_m1),
            (x_m1, y + 1),
            (x_m1, y_m1),
            (x + 2, y_m2),
            (x + 2, y_m1),
            (x + 2, y),
            (x + 2, y + 1),
            (x + 2, y + 2),
            (x_m2, y_m2),
            (x_m2, y_m1),
            (x_m2, y),
            (x_m2, y + 1),
            (x_m2, y + 2),
            (x_m1, y + 2),
            (x, y + 2),
            (x + 1, y + 2),
            (x_m1, y_m2),
            (x, y_m2),
            (x + 1, y_m2),
        ];

        for (try_x, try_y) in positions_to_try.iter() {
            let early_return = can_go(
                &gs.map,
                &gs.items,
                &mut gs.vis,
                *try_x as i32,
                *try_y as i32,
                *try_x as i32,
                *try_y as i32,
            ) != 0
                && Self::drop_char(gs, character_id, *try_x, *try_y);

            if early_return {
                return true;
            }
        }

        false
    }

    /// Create a character using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `item_templates` - Item template table.
    /// * `characters` - Character table.
    /// * `character_templates` - Character template table.
    /// * `template_id` - Identifier passed to `create_char`.
    /// * `with_items` - Value passed to `create_char`.
    ///
    /// # Returns
    ///
    /// * `Some` value when `create_char` produces one, otherwise `None`.
    pub fn create_char(
        items: &mut [core::types::Item],
        item_templates: &[core::types::Item],
        characters: &mut [core::types::Character],
        character_templates: &[core::types::Character],
        template_id: usize,
        with_items: bool,
    ) -> Option<i32> {
        let unused_index = (1..core::constants::MAXCHARS)
            .find(|&i| characters[i].used == core::constants::USE_EMPTY);

        let char_index = match unused_index {
            Some(index) => index,
            None => {
                log::error!("No free character slots available to create new character.");
                return None;
            }
        };

        // Copy template into character slot
        let template_copy = character_templates[template_id];
        characters[char_index] = template_copy;

        // Templates can carry runtime fields like `player`; never inherit a player binding.
        characters[char_index].player = 0;
        characters[char_index].pass1 = crate::helpers::random_mod(0x3fffffff);
        characters[char_index].pass2 = crate::helpers::random_mod(0x3fffffff);
        characters[char_index].temp = template_id as u16;

        loop {
            log::info!("Generating random name for new character...");
            let potential_new_name = core::names::randomly_generate_name();

            let name_exists = characters.iter().any(|existing_char| {
                existing_char.used != core::constants::USE_EMPTY
                    && existing_char
                        .get_name()
                        .eq_ignore_ascii_case(&potential_new_name)
            });
            if !name_exists {
                let mut name_arr = [0u8; 40];
                let name_bytes = potential_new_name.as_bytes();
                let copy_len = name_bytes.len().min(40);
                name_arr[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
                characters[char_index].name = name_arr;
                log::info!(
                    "Assigned name '{}' to new character (ID {})",
                    characters[char_index].get_name(),
                    char_index
                );
                break;
            }

            log::info!(
                "Generated name '{}' already exists. Retrying...",
                potential_new_name
            );
        }

        let character = &mut characters[char_index];
        character.reference = character.name;
        character.description = character
            .get_default_description()
            .as_bytes()
            .iter()
            .take(200)
            .copied()
            .collect::<Vec<u8>>()
            .try_into()
            .unwrap_or([0; 200]); // TODO: Is this really the right way to do this?

        for i in 0..100_usize {
            character.data[i] = 0;
        }
        // character_templates carry stale/garbage future3 values (never
        // zeroed, previously harmless unused padding); a freshly created
        // character must start with no pentagram/quest progress and no
        // bogus Seyan'Du rune-swap cooldown.
        character.future3 = [0; 12];
        character.attack_cn = 0;
        character.skill_nr = 0;
        character.goto_x = 0;
        character.goto_y = 0; // TODO: This was missing before... should this be here?
        character.use_nr = 0;
        character.misc_action = 0;
        character.stunned = 0;
        character.retry = 0;
        character.dir = core::constants::DX_DOWN;

        let mut flag = 0;
        for i in 0..40 {
            let mut tmp = characters[char_index].item[i];
            if tmp == 0 {
                continue;
            }

            if with_items {
                tmp = Self::create_item(items, item_templates, characters, tmp as usize)
                    .unwrap_or(0) as u32;
                if tmp == 0 {
                    log::error!(
                        "Failed to create item from template new character ID {}",
                        char_index
                    );
                    flag = 1;
                }
                if tmp != 0 && items[tmp as usize].used != core::constants::USE_EMPTY {
                    items[tmp as usize].carried = char_index as u16;
                }
            } else {
                tmp = 0;
            }

            characters[char_index].item[i] = tmp;
        }

        for i in 0..20 {
            let mut tmp_worn = characters[char_index].worn[i];
            if tmp_worn == 0 {
                continue;
            }

            if with_items {
                tmp_worn = Self::create_item(items, item_templates, characters, tmp_worn as usize)
                    .unwrap_or(0) as u32;
                if tmp_worn == 0 {
                    log::error!(
                        "Failed to create worn item from template for new character ID {}",
                        char_index
                    );
                    flag = 1;
                }
                if core::types::Item::is_sane_item(tmp_worn as usize) {
                    items[tmp_worn as usize].carried = char_index as u16;
                }
            } else {
                tmp_worn = 0;
            }

            characters[char_index].worn[i] = tmp_worn;
        }

        for i in 0..20 {
            if characters[char_index].spell[i] != 0 {
                characters[char_index].spell[i] = 0;
            }
        }

        let mut tmp_citem = characters[char_index].citem;
        if tmp_citem != 0 {
            if with_items {
                tmp_citem = Self::create_item(items, item_templates, characters, tmp_citem as usize)
                    .unwrap_or(0) as u32;
                if tmp_citem == 0 {
                    log::error!(
                        "Failed to create citem from template for new character ID {}",
                        char_index
                    );
                    flag = 1;
                }
                if core::types::Item::is_sane_item(tmp_citem as usize) {
                    items[tmp_citem as usize].carried = char_index as u16;
                }
            } else {
                tmp_citem = 0;
            }

            characters[char_index].citem = tmp_citem;
        }

        if flag != 0 {
            log::error!(
                "One or more items failed to be created for new character ID {}",
                char_index
            );
            Self::destroy_items(items, characters, char_index);
            characters[char_index].used = core::constants::USE_EMPTY;
            return None;
        }

        characters[char_index].a_end = 1000000;
        characters[char_index].a_hp = 1000000;
        characters[char_index].a_mana = 1000000;
        characters[char_index].set_do_update_flags();

        Some(char_index as i32)
    }

    /// Destroy a character's items using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `char_id` - Identifier passed to `destroy_items`.
    pub fn destroy_items(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        char_id: usize,
    ) {
        if !core::types::Character::is_sane_character(char_id) {
            log::error!("Invalid character ID {} in destroy_items", char_id);
            return;
        }

        // Destroy all inventory items (40 slots)
        for n in 0..40 {
            let item_id = characters[char_id].item[n] as usize;
            if item_id != 0 {
                characters[char_id].item[n] = 0;
                if core::types::Item::is_sane_item(item_id) {
                    items[item_id].used = core::constants::USE_EMPTY;
                }
            }
        }

        // Destroy all worn items (20 slots)
        for n in 0..20 {
            let worn_id = characters[char_id].worn[n] as usize;
            if worn_id != 0 {
                characters[char_id].worn[n] = 0;
                if core::types::Item::is_sane_item(worn_id) {
                    items[worn_id].used = core::constants::USE_EMPTY;
                }
            }

            let spell_id = characters[char_id].spell[n] as usize;
            if spell_id != 0 {
                characters[char_id].spell[n] = 0;
                if core::types::Item::is_sane_item(spell_id) {
                    items[spell_id].used = core::constants::USE_EMPTY;
                }
            }
        }

        // Destroy carried item (citem)
        let citem_id = characters[char_id].citem as usize;
        if citem_id != 0 {
            characters[char_id].citem = 0;
            // TODO: Refactor this check--it is duplicated due to the != 0
            // check above anyway.
            if core::types::Item::is_sane_item(citem_id) {
                items[citem_id].used = core::constants::USE_EMPTY;
            }
        }

        // If player, destroy depot/storage items (62 slots)
        if characters[char_id].is_player() {
            for n in 0..62 {
                let depot_id = characters[char_id].depot[n] as usize;
                if depot_id != 0 {
                    characters[char_id].depot[n] = 0;
                    if core::types::Item::is_sane_item(depot_id) {
                        items[depot_id].used = core::constants::USE_EMPTY;
                    }
                }
            }
        }

        characters[char_id].set_do_update_flags();
    }

    /// Take an item from a character using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `item_id` - Item id or index used by this function.
    /// * `cn` - Character index used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `take_from_char` succeeds or the condition is met, otherwise `false`.
    pub fn take_from_char(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        item_id: usize,
        cn: usize,
    ) -> bool {
        if !core::types::Item::is_sane_item(item_id) {
            return false;
        }

        if !characters[cn].is_living_character(cn) {
            return false;
        }

        // Remove from citem
        if characters[cn].citem as usize == item_id {
            characters[cn].citem = 0;
        } else {
            // Try inventory
            let mut found = false;
            for n in 0..40 {
                if characters[cn].item[n] as usize == item_id {
                    characters[cn].item[n] = 0;
                    found = true;
                    break;
                }
            }
            if !found {
                // Try worn
                for n in 0..20 {
                    if characters[cn].worn[n] as usize == item_id {
                        characters[cn].worn[n] = 0;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return false;
                }
            }
        }

        // Clear item carriage
        items[item_id].x = 0;
        items[item_id].y = 0;
        items[item_id].carried = 0;

        // Mark character for update
        characters[cn].set_do_update_flags();

        // Call update hook in GameState so network/clients can be informed.
        do_update_char(characters, cn);

        true
    }

    /// Drop an item using an explicit game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    /// * `see_map` - Per-character visibility caches.
    /// * `vis` - Global visibility scratch state.
    /// * `item_id` - Item id or index used by this function.
    /// * `x` - X coordinate used by this function.
    /// * `y` - Y coordinate used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `drop_item` succeeds or the condition is met, otherwise `false`.
    pub fn drop_item(
        map: &mut [core::types::Map],
        items: &mut [core::types::Item],
        characters: &[core::types::Character],
        globals: &core::types::Global,
        see_map: &mut [core::types::SeeMap],
        vis: &mut crate::state::visibility::VisScratch,
        item_id: usize,
        x: usize,
        y: usize,
    ) -> bool {
        if !Map::is_sane_coordinates(x, y) {
            return false;
        }

        let map_index = x + y * core::constants::SERVER_MAPX as usize;

        let can_drop = !(map[map_index].ch != 0
            || map[map_index].to_ch != 0
            || map[map_index].it != 0
            || (map[map_index].flags
                & u64::from(core::constants::MF_MOVEBLOCK | core::constants::MF_DEATHTRAP))
                != 0
            || map[map_index].fsprite != 0);

        if !can_drop {
            return false;
        }

        // Update the item first so if other systems validate map->item consistency
        // concurrently, they won't observe a map reference to an item with stale coordinates.
        items[item_id].x = x as u16;
        items[item_id].y = y as u16;
        items[item_id].carried = 0;
        let light_value = if items[item_id].active != 0 {
            items[item_id].light[1]
        } else {
            items[item_id].light[0]
        };
        if light_value != 0 {
            do_add_light(
                map,
                items,
                characters,
                globals,
                see_map,
                vis,
                x as i32,
                y as i32,
                i32::from(light_value),
            );
        }

        // Write the map reference last.
        map[map_index].it = item_id as u32;

        true
    }

    /// Place a character using an explicit game-state borrow.
    pub(crate) fn drop_char(gs: &mut GameState, character_id: usize, x: usize, y: usize) -> bool {
        if !Map::is_sane_coordinates(x, y) {
            return false;
        }

        let map_index = x + y * core::constants::SERVER_MAPX as usize;

        let item_on_tile = gs.map[map_index].it;
        let move_is_valid = !(gs.map[map_index].ch != 0
            || (item_on_tile != 0
                && gs.items[item_on_tile as usize].flags
                    & core::constants::ItemFlags::IF_MOVEBLOCK.bits()
                    != 0)
            || gs.map[map_index].flags & u64::from(core::constants::MF_MOVEBLOCK) != 0
            || gs.map[map_index].flags & u64::from(core::constants::MF_TAVERN) != 0
            || gs.map[map_index].flags & u64::from(core::constants::MF_DEATHTRAP) != 0);

        if !move_is_valid {
            return false;
        }

        // Remove from previous tile (if any), update coords and insert into map
        player::map::plr_map_remove(
            &mut gs.map,
            &mut gs.items,
            &mut gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            character_id,
        );
        gs.characters[character_id].x = x as i16;
        gs.characters[character_id].y = y as i16;
        gs.characters[character_id].tox = x as i16;
        gs.characters[character_id].toy = y as i16;
        player::map::plr_map_set(gs, character_id);

        true
    }

    /// Change the password for character `co` as requested by `cn`.
    ///
    /// Validates permission and updates the stored password fields.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    /// * `co` - Target character
    /// * `pass` - New password string
    ///
    /// # Returns
    ///
    /// * `true` when `change_pass` succeeds or the condition is met, otherwise `false`.
    pub fn change_pass(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
        pass: &str,
    ) -> bool {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return false;
        }

        let pass_hash = pass.as_bytes();
        let pass1 = pass_hash
            .iter()
            .take(4)
            .fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
        let pass2 = pass_hash
            .iter()
            .skip(4)
            .take(4)
            .fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
        let char_name = {
            let character = &mut characters[co];
            character.pass1 = pass1;
            character.pass2 = pass2;
            character.set_do_update_flags();
            character.get_name().to_owned()
        };
        log::info!("Password changed for character {}", char_name);
        let target_name = characters[co].get_name().to_owned();
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "You have changed the password for character '{}'.\n",
                target_name
            ),
        );
        true
    }

    // This function is unused in the original implementation

    /// Remove an item from a character while reusing an existing game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `characters` - Character table.
    fn remove_item(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        cn: usize,
        item_id: usize,
    ) -> bool {
        if !Character::is_sane_character(cn) || !core::types::Item::is_sane_item(item_id) {
            return false;
        }

        // Check inventory slots
        for n in 0..40 {
            if characters[cn].item[n] == item_id as u32 {
                characters[cn].item[n] = 0;
                items[item_id].carried = 0;
                characters[cn].set_do_update_flags();
                return true;
            }
        }

        // Check worn/wielded slots
        for n in 0..20 {
            if characters[cn].worn[n] == item_id as u32 {
                characters[cn].worn[n] = 0;
                items[item_id].carried = 0;
                characters[cn].set_do_update_flags();
                return true;
            }
        }

        false
    }

    /// Try to drop an item near a tile while reusing an existing game-state borrow.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    /// * `see_map` - Per-character visibility caches.
    /// * `vis` - Global visibility scratch state.
    pub(crate) fn drop_item_fuzzy(
        map: &mut [core::types::Map],
        items: &mut [core::types::Item],
        characters: &[core::types::Character],
        globals: &core::types::Global,
        see_map: &mut [core::types::SeeMap],
        vis: &mut crate::state::visibility::VisScratch,
        nr: usize,
        x: usize,
        y: usize,
    ) -> bool {
        let positions_to_try: [(usize, usize); 25] = [
            (x, y),
            (x + 1, y),
            (x - 1, y),
            (x, y + 1),
            (x, y - 1),
            (x + 1, y + 1),
            (x + 1, y - 1),
            (x - 1, y + 1),
            (x - 1, y - 1),
            (x + 2, y - 2),
            (x + 2, y - 1),
            (x + 2, y),
            (x + 2, y + 1),
            (x + 2, y + 2),
            (x - 2, y - 2),
            (x - 2, y - 1),
            (x - 2, y),
            (x - 2, y + 1),
            (x - 2, y + 2),
            (x - 1, y + 2),
            (x, y + 2),
            (x + 1, y + 2),
            (x - 1, y - 2),
            (x, y - 2),
            (x + 1, y - 2),
        ];

        for (try_x, try_y) in positions_to_try.iter() {
            if Self::drop_item(
                map, items, characters, globals, see_map, vis, nr, *try_x, *try_y,
            ) {
                return true;
            }
        }

        false
    }

    /// Teleport `co` to coordinates parsed from `cx`/`cy` at the request of `cn`.
    /// `cx` can contain direction modifiers (n/s/e/w) or absolute values.
    ///
    /// Parses the coordinate strings and delegates to transfer logic.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - Target character
    /// * `cx`, `cy` - Coordinate strings
    pub fn goto(gs: &mut GameState, cn: usize, co: usize, cx: &str, cy: &str) {
        log::debug!(
            "goto() called by character {} to move character {} to '{},{}'",
            cn,
            co,
            cx,
            cy
        );
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        // We expect at least one of the values passed in to be non-empty
        if cx.is_empty() && cy.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "Invalid coordinates provided for goto command: '{},{}'.\n",
                    cx, cy
                ),
            );
            return;
        }

        let character_name = gs.characters[co].get_name().to_owned();
        let character_visible = gs.characters[co].flags & CharacterFlags::Invisible.bits() == 0
            && gs.characters[co].flags & CharacterFlags::GreaterInv.bits() == 0;
        let target = Self::goto_cardinal_length(&gs.characters, &mut gs.outbox, cn, cx, cy)
            .or_else(|| Self::goto_target_coordinates(cn, cx, cy))
            .or_else(|| Self::goto_character_by_name(&gs.characters, &mut gs.outbox, cn, cx, cy));

        if let Some((x, y)) = target {
            let orig_pos = {
                let character = &gs.characters[co];
                (character.x as usize, character.y as usize)
            };

            if character_visible {
                EffectManager::fx_add_effect(
                    &mut gs.effects,
                    12,
                    0,
                    orig_pos.0 as i32,
                    orig_pos.1 as i32,
                    0,
                );
            }

            if !Self::transfer_char(gs, co, x, y) {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "GOTO failed. Dykstra was right (Elrac will explain this comment if you ask nicely).\n",
                );
                return;
            }

            let new_pos = {
                let character = &gs.characters[co];
                (i32::from(character.x), i32::from(character.y))
            };
            if character_visible {
                EffectManager::fx_add_effect(&mut gs.effects, 12, 0, new_pos.0, new_pos.1, 0);
            }
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                &format!(
                    "{} teleported to ({}, {})\n",
                    if cn == co { "You" } else { &character_name },
                    new_pos.0,
                    new_pos.1
                ),
            );
            return;
        }

        log::error!(
            "Failed to execute goto command for character {} with input '{},{}'",
            cn,
            cx,
            cy
        );

        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Red,
            &format!("goto() failed with input '{},{}'\n", cx, cy),
        );
    }

    fn goto_target_coordinates(cn: usize, cx: &str, cy: &str) -> Option<(usize, usize)> {
        let target_x = match cx.parse::<usize>() {
            Ok(val) => val,
            Err(_) => {
                log::error!(
                    "Failed to parse X coordinate '{}' in goto command for character {}",
                    cx,
                    cn
                );
                return None;
            }
        };

        let target_y = match cy.parse::<usize>() {
            Ok(val) => val,
            Err(_) => {
                log::error!(
                    "Failed to parse Y coordinate '{}' in goto command for character {}",
                    cy,
                    cn
                );
                return None;
            }
        };

        Some((target_x, target_y))
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    fn goto_cardinal_length(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        cx: &str,
        cy: &str,
    ) -> Option<(usize, usize)> {
        if cx.chars().next().unwrap_or_default().is_alphabetic()
            && !cy.chars().next().unwrap_or_default().is_numeric()
        {
            log::debug!("Not a cardinal direction + length formatted goto command");
            return None;
        }

        if cx.chars().next().unwrap_or_default().is_numeric()
            && cy.chars().next().unwrap_or_default().is_numeric()
        {
            log::debug!("Not a cardinal direction + length formatted goto command");
            return None;
        }

        // Attempting to use format like "n 10" or "s 5", etc;
        // but we didn't use N/S/E/W as the first character
        if !["n", "s", "e", "w"].contains(&cx.to_lowercase().as_str()) {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "Invalid coordinate format provided for goto command: '{},{}'.\n",
                    cx, cy
                ),
            );
            return None;
        }

        let character = &characters[cn];
        let (current_x, current_y) = (character.x as usize, character.y as usize);
        let max_x = i64::from(core::constants::SERVER_MAPX - 2);
        let max_y = i64::from(core::constants::SERVER_MAPY - 2);

        let parse_len = |axis: &str| -> Option<i64> {
            cy.parse::<i64>().map(Some).unwrap_or_else(|_| {
                log::error!(
                    "Failed to parse {} coordinate '{}' in goto command for character {}",
                    axis,
                    cy,
                    cn
                );
                None
            })
        };

        // North - decrease x
        // South - increase x
        // East  - increase y
        // West  - decrease y
        let (target_x, target_y) = match cx.to_lowercase().as_str() {
            "n" => {
                let val = parse_len("X")?;
                let new_x = ((current_x as i64) - val).clamp(1, max_x) as usize;
                (new_x, current_y)
            }
            "s" => {
                let val = parse_len("X")?;
                let new_x = ((current_x as i64) + val).clamp(1, max_x) as usize;
                (new_x, current_y)
            }
            "e" => {
                let val = parse_len("Y")?;
                let new_y = ((current_y as i64) + val).clamp(1, max_y) as usize;
                (current_x, new_y)
            }
            "w" => {
                let val = parse_len("Y")?;
                let new_y = ((current_y as i64) - val).clamp(1, max_y) as usize;
                (current_x, new_y)
            }
            _ => {
                log::error!(
                    "Invalid cardinal direction '{}' in goto command for character {} - this should've been filtered out already",
                    cx,
                    cn
                );
                return None;
            }
        };

        Some((target_x, target_y))
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    fn goto_character_by_name(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        cx: &str,
        cy: &str,
    ) -> Option<(usize, usize)> {
        if cx.chars().next().is_none_or(|c| c.is_numeric()) || !cy.is_empty() {
            log::debug!("Not a character name formatted goto command");
            return None;
        }

        let target_name = cx;
        let Some(co) =
            resolve_char_target(characters, outbox, cn, target_name, CharTargetKind::Any)
        else {
            log::error!("Character name '{}' not found in goto command", target_name);
            return None;
        };

        Some((characters[co].x as usize, characters[co].y as usize))
    }

    /// Show comprehensive information about character `co` to `cn`.
    ///
    /// Mirrors the admin `info` command, revealing attributes, positions,
    /// flags and privileged data depending on caller permissions.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - Target character
    pub fn info(gs: &mut GameState, cn: usize, co: usize) {
        if !Character::is_sane_character(cn) {
            return;
        }
        if !Character::is_sane_character(co) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "There's no such character.\n",
            );
            return;
        }

        // Access checks: sane NPCs are hidden from non-gods/imp/usurp; gods hidden from non-gods
        let denied = {
            let target = &gs.characters[co];
            let caller = &gs.characters[cn];
            let is_sane_npc = (target.flags & CharacterFlags::Player.bits()) == 0;
            let caller_is_priv = (caller.flags & CharacterFlags::God.bits()) != 0
                || (caller.flags & CharacterFlags::Imp.bits()) != 0
                || (caller.flags & CharacterFlags::Usurp.bits()) != 0;
            (is_sane_npc && !caller_is_priv)
                || (((target.flags & CharacterFlags::God.bits()) != 0)
                    && (caller.flags & CharacterFlags::God.bits()) == 0)
        };
        if denied {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Access denied.\n",
            );
            return;
        }

        // Print detailed character info via char_info first (matches C++ flow)
        driver::char_info(&gs.items, &gs.characters, &mut gs.outbox, cn, co);

        // cnum_str: only visible to IMP/USURP
        let cnum_str = {
            let caller = &gs.characters[cn];
            if (caller.flags & CharacterFlags::Imp.bits()) != 0
                || (caller.flags & CharacterFlags::Usurp.bits()) != 0
            {
                format!(" ({})", co)
            } else {
                String::new()
            }
        };

        // Determine position visibility
        let (
            pos_x,
            pos_y,
            pts,
            need,
            player_flag,
            temp_val,
            hp_max,
            end_max,
            mana_max,
            speed,
            gold,
            gold_data13,
            kindred,
            data_vals,
            luck,
            gethit_dam,
            current_online_time,
            total_online_time,
            alignment,
            armor,
            weapon,
            a_hp,
            a_end,
            a_mana,
        ) = {
            let t = &gs.characters[co];
            let posx = i32::from(t.x);
            let posy = i32::from(t.y);
            let p = t.points_tot;
            let need = helpers::points_tolevel(t.points_tot as u32) as i32;
            let player_flag = (t.flags & CharacterFlags::Player.bits()) != 0;
            (
                posx,
                posy,
                p,
                need,
                player_flag,
                i32::from(t.temp),
                i32::from(t.hp[5]),
                i32::from(t.end[5]),
                i32::from(t.mana[5]),
                i32::from(t.speed),
                t.gold,
                t.data[13],
                t.kindred,
                t.data,
                t.luck,
                i32::from(t.gethit_dam),
                t.current_online_time as i32,
                t.total_online_time as i32,
                i32::from(t.alignment),
                i32::from(t.armor),
                i32::from(t.weapon),
                t.a_hp,
                t.a_end,
                t.a_mana,
            )
        };

        let hp_cur = a_hp / 1000;
        let end_cur = a_end / 1000;
        let mana_cur = a_mana / 1000;

        fn int2str(val: i32) -> String {
            let val = val.max(0);
            if val < 99_000 {
                format!("{}", val)
            } else if val < 99_000_000 {
                format!("{}K", val / 1000)
            } else {
                format!("{}M", val / 1_000_000)
            }
        }

        // Hide position if invisible to caller (match original invis_level check)
        let mut px = pos_x;
        let mut py = pos_y;
        let (hide_pos, caller_priv) = {
            let tflags = gs.characters[co].flags;
            let caller = &gs.characters[cn];
            let invis_or_nowho = (tflags & CharacterFlags::Invisible.bits()) != 0
                || (tflags & CharacterFlags::NoWho.bits()) != 0;
            let caller_priv = (caller.flags & CharacterFlags::Imp.bits()) != 0
                || (caller.flags & CharacterFlags::Usurp.bits()) != 0;
            (invis_or_nowho, caller_priv)
        };
        if hide_pos && !caller_priv {
            let cn_invis_level = helpers::invis_level(&gs.characters[cn]);
            let co_invis_level = helpers::invis_level(&gs.characters[co]);
            if co_invis_level > cn_invis_level {
                px = 0;
                py = 0;
            }
        }

        let pos_str = if px != 0 || py != 0 {
            format!(" Pos={},{}.", px, py)
        } else {
            String::new()
        };

        // Print header line depending on player or NPC
        if player_flag {
            let rank_short = ranks::rank_name_shortened(pts as u32);
            let target_name = gs.characters[co].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!(
                    "{} {}{}{} Pts/need={}/{}.\n",
                    rank_short,
                    target_name,
                    cnum_str,
                    pos_str,
                    int2str(pts),
                    int2str(need)
                ),
            );
        } else {
            // NPC
            let temp_str = {
                let caller = &gs.characters[cn];
                if (caller.flags & CharacterFlags::Imp.bits()) != 0
                    || (caller.flags & CharacterFlags::Usurp.bits()) != 0
                {
                    format!(" Temp={}", temp_val)
                } else {
                    String::new()
                }
            };
            let rank_short = ranks::rank_name_shortened(pts as u32);
            let target_name = gs.characters[co].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!(
                    "{} {}{}{}{}.\n",
                    rank_short, target_name, cnum_str, pos_str, temp_str
                ),
            );
        }

        // HP/End/Mana line
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!(
                "HP={}/{}, End={}/{}, Mana={}/{}.\n",
                hp_cur, hp_max, end_cur, end_max, mana_cur, mana_max
            ),
        );

        // Speed/Gold line
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!(
                "Speed={}. Gold={}.{:02}G ({}.{:02}G).\n",
                speed,
                gold / 100,
                gold % 100,
                gold_data13 / 100,
                gold_data13 % 100
            ),
        );

        // Last PvP attack for purple players
        if player_flag
            && (kindred & traits::KIN_PURPLE as i32) != 0
            && data_vals[core::constants::CHD_ATTACKTIME] != 0
        {
            let dt = gs.globals.ticker - gs.characters[co].data[core::constants::CHD_ATTACKTIME];
            if (gs.characters[cn].flags & CharacterFlags::Imp.bits()) != 0 {
                let victim = gs.characters[co].data[core::constants::CHD_ATTACKVICT] as usize;
                if Character::is_sane_character(victim) {
                    let victim_name = gs.characters[victim].get_name().to_owned();
                    do_character_log(
                        &gs.characters,
                        &mut gs.outbox,
                        cn,
                        core::types::FontColor::Yellow,
                        &format!(
                            "Last PvP attack: {}, against {}.\n",
                            helpers::ago_string(dt as u128),
                            victim_name
                        ),
                    );
                }
            } else {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("Last PvP attack: {}.\n", helpers::ago_string(dt as u128)),
                );
            }
        }

        // Additional info for IMP/USURP
        let caller_priv = {
            let c = &gs.characters[cn];
            (c.flags & CharacterFlags::Imp.bits()) != 0
                || (c.flags & CharacterFlags::Usurp.bits()) != 0
        };
        if caller_priv {
            // Print several data fields similar to C++ output
            {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "Killed {} NPCs below rank, {} NPCs at rank, {} NPCs above rank.\n",
                        data_vals[23], data_vals[24], data_vals[25]
                    ),
                );
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "Killed {} players outside arena, killed {} shopkeepers.\n",
                        data_vals[29], data_vals[40]
                    ),
                );
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "BS: Killed {} NPCs below rank, {} NPCs at rank, {} NPCs above rank, {} candles returned.\n",
                        data_vals[26], data_vals[27], data_vals[28], data_vals[43]
                    ),
                );
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "Armor={}, Weapon={}. Alignment={}.\n",
                        armor, weapon, alignment
                    ),
                );
                // Group/Single Awake/Spells
                let group_count = if gs.characters[co].group_active() {
                    1
                } else {
                    0
                };
                let single_awake = data_vals[92];
                let spells = data_vals[96];
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "Group={} ({}), Single Awake={}, Spells={}.\n",
                        data_vals[42], group_count, single_awake, spells
                    ),
                );
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("Luck={}, Gethit_Dam={}.\n", luck, gethit_dam),
                );
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "Current Online Time: {}d {}h {}m {}s, Total Online Time: {}d {}h {}m {}s.\n",
                        current_online_time / (core::constants::TICKS * 60 * 60 * 24),
                        (current_online_time / (core::constants::TICKS * 60 * 60)) % 24,
                        (current_online_time / (core::constants::TICKS * 60)) % 60,
                        (current_online_time / core::constants::TICKS) % 60,
                        total_online_time / (core::constants::TICKS * 60 * 60 * 24),
                        (total_online_time / (core::constants::TICKS * 60 * 60)) % 24,
                        (total_online_time / (core::constants::TICKS * 60)) % 60,
                        (total_online_time / core::constants::TICKS) % 60
                    ),
                );
            }

            // Self-destruct time for sane NPCs
            if (gs.characters[co].flags & CharacterFlags::Player.bits()) == 0
                && gs.characters[co].data[64] != 0
            {
                let t = gs.characters[co].data[64] - gs.globals.ticker;
                let t_secs = t / core::constants::TICKS;
                let mins = t_secs / 60;
                let secs = t_secs % 60;
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("Will self destruct in {}m {}s.\n", mins, secs),
                );
            }
        }
    }

    /// Inspect a concrete item instance and display details to `cn`.
    ///
    /// # Arguments
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    /// * `item_index` - Item instance index
    pub fn iinfo(
        items: &[core::types::Item],
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        item_index: usize,
    ) {
        if !Character::is_sane_character(cn) || !core::types::Item::is_sane_item(item_index) {
            return;
        }

        let item = &items[item_index];
        let sprite_0_to_print = item.sprite[0];
        let sprite_1_to_print = item.sprite[1];
        let carried_to_print = item.carried;
        let used = item.used;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Item Info: ID={}, Sprite=[{},{}], Carried={}, Used={}\n",
                item_index, sprite_0_to_print, sprite_1_to_print, carried_to_print, used
            ),
        );
    }

    /// Inspect an item template and display its fields to `cn`.
    ///
    /// # Arguments
    /// * `item_templates` - Item template table.
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    /// * `template` - Item template id
    pub fn tinfo(
        item_templates: &[core::types::Item],
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        template: usize,
    ) {
        if !Character::is_sane_character(cn) || !core::types::Item::is_sane_item_template(template)
        {
            return;
        }

        let tmpl = &item_templates[template];
        let sprite_0_to_print = tmpl.sprite[0];
        let sprite_1_to_print = tmpl.sprite[1];
        let used_to_print = tmpl.used;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Template Info: ID={}, Sprite=[{},{}], Used={}\n",
                template, sprite_0_to_print, sprite_1_to_print, used_to_print
            ),
        );
    }

    /// List or check unique items on the server for admin inspection.
    ///
    /// # Arguments
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    pub fn unique(
        items: &[core::types::Item],
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            "Listing unique items:",
        );
        for i in 1..core::constants::MAXITEM {
            if items[i].used != core::constants::USE_EMPTY && items[i].is_unique() {
                let sprite_0_to_print = items[i].sprite[0];
                let sprite_1_to_print = items[i].sprite[1];
                let carried_to_print = items[i].carried;
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Green,
                    &format!(
                        "  Item {}: Sprite=[{},{}], Carried={}\n",
                        i, sprite_0_to_print, sprite_1_to_print, carried_to_print
                    ),
                );
            }
        }
    }

    /// Produce a 'who' listing visible to `cn`.
    ///
    /// Formatting and visibility respects flags and privacy levels.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    pub fn who(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let cn_flags = characters[cn].flags;
        let cn_is_god = (cn_flags & CharacterFlags::God.bits()) != 0;
        let cn_is_imp_or_god =
            (cn_flags & (CharacterFlags::God.bits() | CharacterFlags::Imp.bits())) != 0;
        let cn_is_god_imp_or_usurp = (cn_flags
            & (CharacterFlags::God.bits()
                | CharacterFlags::Imp.bits()
                | CharacterFlags::Usurp.bits()))
            != 0;

        let cn_invis_level = helpers::invis_level(&characters[cn]);

        let mut players = 0;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Blue,
            "-----------------------------------------------\n",
        );

        for n in 1..core::constants::MAXCHARS {
            let c = &characters[n];
            if c.used != core::constants::USE_ACTIVE {
                continue;
            }

            let n_flags = c.flags;
            let n_is_player = (n_flags & CharacterFlags::Player.bits()) != 0;
            let n_is_usurp = (n_flags & CharacterFlags::Usurp.bits()) != 0;
            let n_is_invisible = (n_flags & CharacterFlags::Invisible.bits()) != 0;
            let n_is_nowho = (n_flags & CharacterFlags::NoWho.bits()) != 0;
            let n_is_staff = (n_flags & CharacterFlags::Staff.bits()) != 0;
            let n_is_god = (n_flags & CharacterFlags::God.bits()) != 0;

            let font = if !n_is_player {
                if !n_is_usurp {
                    continue;
                }
                if !cn_is_imp_or_god {
                    continue;
                }
                core::types::FontColor::Blue
            } else if n_is_invisible {
                let n_invis_level = helpers::invis_level(&characters[n]);
                if cn_invis_level < n_invis_level {
                    continue;
                }
                core::types::FontColor::Red
            } else if n_is_nowho {
                if !cn_is_imp_or_god {
                    continue;
                }
                core::types::FontColor::Blue
            } else if n_is_staff || n_is_god {
                core::types::FontColor::Green
            } else {
                core::types::FontColor::Yellow
            };

            players += 1;

            let mut showarea = true;
            if n_is_god && !cn_is_god {
                showarea = false;
            }
            let n_is_purple = (c.kindred as u32 & traits::KIN_PURPLE) != 0;
            if n_is_purple && !cn_is_god_imp_or_usurp {
                showarea = false;
            }

            let name = c.get_name().to_owned();
            let points_str = helpers::format_number(c.points_tot);
            let area_str = if showarea {
                area::get_area_m(i32::from(c.x), i32::from(c.y), false)
            } else {
                "--------".to_owned()
            };

            let is_poh = (n_flags & CharacterFlags::Poh.bits()) != 0;
            let is_poh_leader = (n_flags & CharacterFlags::PohLeader.bits()) != 0;

            do_character_log(
                characters,
                outbox,
                cn,
                font,
                &format!(
                    "{:4}: {:<10.10}{}{}{} {:<8.8} {:<18.18}\n",
                    n,
                    name,
                    if n_is_purple { '*' } else { ' ' },
                    if is_poh { '+' } else { ' ' },
                    if is_poh_leader { '+' } else { ' ' },
                    points_str,
                    area_str,
                ),
            );
        }

        for n in 1..core::constants::MAXCHARS {
            let c = &characters[n];
            let n_flags = c.flags;
            if (n_flags & CharacterFlags::Player.bits()) != 0 {
                continue;
            }
            if c.data[63] != cn as i32 {
                continue;
            }

            let rank_short = ranks::rank_name_shortened(c.points_tot as u32);
            let name = c.get_name().to_owned();
            let area_str = area::get_area_m(i32::from(c.x), i32::from(c.y), false);
            let n_is_purple = (c.kindred as u32 & traits::KIN_PURPLE) != 0;
            let is_poh = (n_flags & CharacterFlags::Poh.bits()) != 0;
            let is_poh_leader = (n_flags & CharacterFlags::PohLeader.bits()) != 0;

            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Blue,
                &format!(
                    "{:.5} {:<10.10}{}{}{} {:<23.23}\n",
                    rank_short,
                    name,
                    if n_is_purple { '*' } else { ' ' },
                    if is_poh { '+' } else { ' ' },
                    if is_poh_leader { '+' } else { ' ' },
                    area_str,
                ),
            );
        }

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Blue,
            "-----------------------------------------------\n",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!(
                "{:3} player{} online.\n",
                players,
                if players > 1 { "s" } else { "" }
            ),
        );
    }

    /// Show implemented admin commands or privileges.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    pub fn implist(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let cn_flags = characters[cn].flags;
        let cn_is_god = (cn_flags & CharacterFlags::God.bits()) != 0;
        let cn_is_god_imp_or_usurp = (cn_flags
            & (CharacterFlags::God.bits()
                | CharacterFlags::Imp.bits()
                | CharacterFlags::Usurp.bits()))
            != 0;

        let mut imps = 0;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Blue,
            "-----------------------------------------------\n",
        );

        for n in 1..core::constants::MAXCHARS {
            let c = &characters[n];
            if c.used == core::constants::USE_EMPTY {
                continue;
            }

            let n_flags = c.flags;
            if (n_flags & CharacterFlags::Player.bits()) == 0 {
                continue;
            }
            if (n_flags & CharacterFlags::Imp.bits()) == 0 {
                continue;
            }

            imps += 1;

            let mut showarea = true;
            let n_is_god = (n_flags & CharacterFlags::God.bits()) != 0;
            if n_is_god && !cn_is_god {
                showarea = false;
            }
            let n_is_purple = (c.kindred as u32 & traits::KIN_PURPLE) != 0;
            if n_is_purple && !cn_is_god_imp_or_usurp {
                showarea = false;
            }

            let name = c.get_name().to_owned();
            let points_str = helpers::format_number(c.points_tot);
            let area_str = if showarea {
                area::get_area_m(i32::from(c.x), i32::from(c.y), false)
            } else {
                "--------".to_owned()
            };

            let is_poh = (n_flags & CharacterFlags::Poh.bits()) != 0;
            let is_poh_leader = (n_flags & CharacterFlags::PohLeader.bits()) != 0;

            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!(
                    "{:4}: {:<10.10}{}{}{} {:<8.8} {:.18}\n",
                    n,
                    name,
                    if n_is_purple { '*' } else { ' ' },
                    if is_poh { '+' } else { ' ' },
                    if is_poh_leader { '+' } else { ' ' },
                    points_str,
                    area_str
                ),
            );
        }

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Blue,
            "-----------------------------------------------\n",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!("{:3} imp{}.\n", imps, if imps > 1 { "s" } else { "" }),
        );
    }

    /// Show a compact user 'who' listing to `cn` (counts/brief data).
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    pub fn user_who(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let cn_flags = characters[cn].flags;
        let cn_is_god = (cn_flags & CharacterFlags::God.bits()) != 0;
        let cn_is_god_imp_or_usurp = (cn_flags
            & (CharacterFlags::God.bits()
                | CharacterFlags::Imp.bits()
                | CharacterFlags::Usurp.bits()))
            != 0;

        let mut players = 0;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "-----------------------------------------------\n",
        );

        for n in 1..core::constants::MAXCHARS {
            let c = &characters[n];
            let n_flags = c.flags;
            if (n_flags & CharacterFlags::Player.bits()) == 0 {
                continue;
            }
            let n_is_invisible = (n_flags & CharacterFlags::Invisible.bits()) != 0;
            let n_is_nowho = (n_flags & CharacterFlags::NoWho.bits()) != 0;
            if c.used != core::constants::USE_ACTIVE || n_is_invisible || n_is_nowho {
                continue;
            }

            players += 1;

            let n_is_staff = (n_flags & CharacterFlags::Staff.bits()) != 0;
            let n_is_god = (n_flags & CharacterFlags::God.bits()) != 0;
            let font = if n_is_staff || n_is_god {
                core::types::FontColor::Green
            } else {
                core::types::FontColor::Yellow
            };

            let mut showarea = true;
            if n_is_god && !cn_is_god {
                showarea = false;
            }
            let n_is_purple = (c.kindred as u32 & traits::KIN_PURPLE) != 0;
            if n_is_purple && !cn_is_god_imp_or_usurp {
                showarea = false;
            }

            let rank_short = ranks::rank_name_shortened(c.points_tot as u32);
            let name = c.get_name().to_owned();
            let area_str = if showarea {
                area::get_area_m(i32::from(c.x), i32::from(c.y), false)
            } else {
                "--------".to_owned()
            };

            let is_poh = (n_flags & CharacterFlags::Poh.bits()) != 0;
            let is_poh_leader = (n_flags & CharacterFlags::PohLeader.bits()) != 0;

            do_character_log(
                characters,
                outbox,
                cn,
                font,
                &format!(
                    "{:.5} {:<10.10}{}{}{} {:<23.23}\n",
                    rank_short,
                    name,
                    if n_is_purple { '*' } else { ' ' },
                    if is_poh { '+' } else { ' ' },
                    if is_poh_leader { '+' } else { ' ' },
                    area_str,
                ),
            );
        }

        let gc = characters[cn].data[core::constants::CHD_COMPANION] as usize;
        if Character::is_sane_character(gc) && characters[gc].is_living_character(gc) {
            let gc_name = characters[gc].get_name().to_owned();
            let points_str = helpers::format_number(characters[gc].points_tot);
            let area_str = area::get_area_m(
                i32::from(characters[gc].x),
                i32::from(characters[gc].y),
                false,
            );
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Blue,
                &format!(
                    "{:4}: {:<10.10}@ {:<8.8} {:<20.20}\n",
                    gc, gc_name, points_str, area_str
                ),
            );
        }

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "-----------------------------------------------\n",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!(
                "{:3} player{} online.\n",
                players,
                if players > 1 { "s" } else { "" }
            ),
        );
    }

    /// Display a simple top-players leaderboard to `cn`.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    pub fn top(
        characters: &[core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Simple top players list - would need proper ranking system
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            "Top players by points:",
        );
        // This is simplified - original had more complex ranking
        for i in 1..core::constants::MAXCHARS {
            let c = &characters[i];
            if c.is_living_character(i) && c.is_player() && c.points > 100000 {
                let points_to_print = c.points;
                let name = c.get_name().to_owned();
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Green,
                    &format!("  {}: Points={}\n", name, points_to_print),
                );
            }
        }
    }

    /// Admin create item command: spawn item template `x` for `cn`.
    ///
    /// Attempts to create from template and deliver it to the caller.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `x` - Template id
    pub fn create(gs: &mut GameState, cn: usize, x: i32) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Match original behavior: require a sane, take-able template.
        if x == 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "No such item.\n",
            );
            return;
        }

        let template_id = x as usize;
        if !core::types::Item::is_sane_item_template(template_id) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Bad item number: {}.\n", x),
            );
            return;
        }

        let is_takeable = (gs.item_templates[template_id].flags
            & core::constants::ItemFlags::IF_TAKE.bits())
            != 0;

        if !is_takeable {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Item template {} is not take-able.\n", x),
            );
            return;
        }

        let item_id = Self::create_item(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            template_id,
        );

        if let Some(item_id) = item_id {
            if !Self::give_character_item(gs, cn, item_id) {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "Your inventory is full!\n",
                );
                return;
            }

            let item_name = gs.items[item_id].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Created one {}.\n", item_name),
            );
            chlog!(cn, "IMP: created one {}.", item_name);
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("god_create_item() failed for {}.\n", x),
            );
        }
    }

    /// Admin create item command: spawn special armor template for `cn`.
    ///
    /// Attempts to create and deliver it to the caller.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `armor` - Armor type (Titanium, Steel, etc.)
    /// * `animal` - Animal type (Bear, Lion, etc.)
    /// * `godly` - 'godly' or not provided
    pub fn create_special(gs: &mut GameState, cn: usize, armor: &str, animal: &str, godly: &str) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let armor_type = ArmorType::from_abbrev(armor).unwrap_or(ArmorType::Cloth);

        if armor_type == ArmorType::Cloth || armor_type == ArmorType::Leather {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Invalid armor type specified.\n",
            );
            return;
        }

        let animal_type = MagicArmorType::from_abbrev(animal).unwrap_or(MagicArmorType::Bear);
        let is_godly = godly.to_lowercase().starts_with("go");

        let (helmet_temp, armor_temp) = match armor_type {
            ArmorType::Bronze => (57usize, 59usize),
            ArmorType::Steel => (63usize, 65usize),
            ArmorType::Gold => (69usize, 71usize),
            ArmorType::Crystal => (75usize, 76usize),
            ArmorType::Titanium => (94usize, 95usize),
            ArmorType::Emerald => (981usize, 982usize),
            ArmorType::Cloth | ArmorType::Leather => {
                // Already filtered above, but keep an explicit guard.
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "Invalid armor type specified.\n",
                );
                return;
            }
        };

        let mut created: [usize; 2] = [0, 0];
        for (idx, temp) in [helmet_temp, armor_temp].iter().copied().enumerate() {
            let item_id = match Self::create_item(
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                temp,
            ) {
                Some(item_id) => item_id,
                None => {
                    // Clean up any items already created.
                    for &id in created.iter() {
                        if id != 0 {
                            gs.items[id].used = core::constants::USE_EMPTY;
                        }
                    }
                    do_character_log(
                        &gs.characters,
                        &mut gs.outbox,
                        cn,
                        core::types::FontColor::Red,
                        &format!("god_create_item() failed for {}.\n", temp),
                    );
                    return;
                }
            };

            created[idx] = item_id;

            // Apply the same logic as helpers::create_special_item, but deterministically based on args.
            {
                let item = &mut gs.items[item_id];

                // Match C: the resulting item should not be linked to its original template.
                item.temp = 0;

                let mul: i16 = if is_godly { 2 } else { 1 };
                let pref: &str = if is_godly { "Godly " } else { "" };

                let suffix: &str = match animal_type {
                    MagicArmorType::Lion => {
                        item.attrib[core::constants::AT_BRAVE as usize][0] += 4 * mul;
                        " of the Lion"
                    }
                    MagicArmorType::Snake => {
                        item.attrib[core::constants::AT_WILL as usize][0] += 4 * mul;
                        " of the Snake"
                    }
                    MagicArmorType::Owl => {
                        item.attrib[core::constants::AT_INT as usize][0] += 4 * mul;
                        " of the Owl"
                    }
                    MagicArmorType::Weasel => {
                        item.attrib[core::constants::AT_AGIL as usize][0] += 4 * mul;
                        " of the Weasel"
                    }
                    MagicArmorType::Bear => {
                        item.attrib[core::constants::AT_STREN as usize][0] += 4 * mul;
                        " of the Bear"
                    }
                    MagicArmorType::Magic => {
                        item.mana[0] += 10 * mul;
                        " of Magic"
                    }
                    MagicArmorType::Life => {
                        item.hp[0] += 10 * mul;
                        " of Life"
                    }
                    MagicArmorType::Defence => {
                        item.armor[0] += (2 * mul) as i8;
                        " of Defence"
                    }
                };

                let spr: i16 = match temp {
                    57 => 840,    // Bronze Helmet
                    59 => 845,    // Bronze Armor
                    63 => 830,    // Steel Helmet
                    65 => 835,    // Steel Armor
                    69 => 870,    // Golden Helmet
                    71 => 875,    // Golden Armor
                    75 => 850,    // Crystal Helmet
                    76 => 855,    // Crystal Armor
                    94 => 860,    // Titanium Helmet
                    95 => 865,    // Titanium Armor
                    981 => 16860, // Emerald Helmet
                    982 => 16865, // Emerald Armor
                    _ => item.sprite[0],
                };
                item.sprite[0] = spr;

                item.max_damage = 0;

                let base_name = c_string_to_str(&item.name);
                let combined = format!("{}{}{}", pref, base_name, suffix);

                helpers::write_c_string(&mut item.name, &combined);
                // Match C: titlecase first letter of *name* only.
                if let Some(b0) = item.name.first_mut() {
                    *b0 = b0.to_ascii_uppercase();
                }

                helpers::write_c_string(&mut item.reference, &combined);
                helpers::write_c_string(&mut item.description, &format!("A {}.", combined));
            }
        }

        // Deliver both items (and roll back cleanly if we can't give the full pair).
        if !Self::give_character_item(gs, cn, created[0]) {
            gs.items[created[0]].used = core::constants::USE_EMPTY;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Your inventory is full!\n",
            );
            return;
        }
        if !Self::give_character_item(gs, cn, created[1]) {
            // Remove the first item again to keep behavior consistent (we create a pair).
            let _ = Self::remove_item(&mut gs.items, &mut gs.characters, cn, created[0]);
            gs.items[created[0]].used = core::constants::USE_EMPTY;
            gs.items[created[1]].used = core::constants::USE_EMPTY;
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Your inventory is full!\n",
            );
            return;
        }

        let helmet_name = gs.items[created[0]].get_name().to_owned();
        let armor_name = gs.items[created[1]].get_name().to_owned();

        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Created special items: {}, {}.\n", helmet_name, armor_name),
        );
        chlog!(
            cn,
            "IMP: created special items: {}, {}.",
            helmet_name,
            armor_name
        );
    }

    /// Find the next living character after `start_after` whose name or
    /// reference contains both `spec1` and `spec2` (case-insensitive).
    ///
    /// Port of the legacy `find_next_char(startafter, ...)`; the search is
    /// exclusive of `start_after` so callers can iterate by feeding the last
    /// hit back in (pass `0` to start from the first slot).
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `start_after` - Slot after which to begin searching.
    /// * `spec1`, `spec2` - Substrings that must both match (empty = any).
    ///
    /// # Returns
    ///
    /// * Matching character id, or `0` when no further match exists.
    fn find_next_char(
        characters: &[core::types::Character],
        start_after: usize,
        spec1: &str,
        spec2: &str,
    ) -> i32 {
        let spec1_lower = spec1.to_lowercase();
        let spec2_lower = spec2.to_lowercase();

        for i in (start_after + 1)..core::constants::MAXCHARS {
            let c = &characters[i];
            if !c.is_living_character(i) {
                continue;
            }

            let name = c.get_name().to_lowercase();
            let reference = &c.get_reference().to_lowercase();

            if !spec1.is_empty()
                && !name.contains(&spec1_lower)
                && !reference.contains(&spec1_lower)
            {
                continue;
            }

            if !spec2.is_empty()
                && !name.contains(&spec2_lower)
                && !reference.contains(&spec2_lower)
            {
                continue;
            }

            return i as i32;
        }
        0
    }

    /// Returns whether `target` is hidden from `looker` for god commands.
    ///
    /// Port of the legacy `invis()` helper: a target is hidden only when it
    /// is flagged invisible *and* outranks the looker's privilege level (see
    /// [`helpers::invis_level`]). Gods can therefore always find invisible
    /// mortals, while greater-invisible gods stay hidden from lesser gods.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `looker` - Character performing the check
    /// * `target` - Target character
    ///
    /// # Returns
    ///
    /// * `true` if `looker` must not be able to find `target`.
    fn invis(characters: &[core::types::Character], looker: usize, target: usize) -> bool {
        if !Character::is_sane_character(looker) || !Character::is_sane_character(target) {
            return true;
        }

        let target_char = &characters[target];
        if target_char.flags & CharacterFlags::Invisible.bits() == 0 {
            return false;
        }

        helpers::invis_level(&characters[looker]) < helpers::invis_level(target_char)
    }

    /// Summon another character to the caller's location.
    ///
    /// Supports direct numeric summon or name/rank based lookup.
    ///
    /// # Arguments
    /// * `cn` - Summoning character
    /// * `spec1`, `spec2`, `spec3` - Summon parameters
    pub fn summon(gs: &mut GameState, cn: usize, spec1: &str, spec2: &str, spec3: &str) {
        if !Character::is_sane_character(cn) {
            return;
        }

        if spec1.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "summon whom?\n",
            );
            return;
        }

        // Two modes: single-arg numeric (direct char id) or name/rank search (spec2 present)
        let mut co: usize = 0;

        if spec2.is_empty() {
            // single-arg: a character number, or a (partial) character name.
            let Some(found) = resolve_char_target(
                &gs.characters,
                &mut gs.outbox,
                cn,
                spec1,
                CharTargetKind::Any,
            ) else {
                return;
            };
            co = found;

            if Self::invis(&gs.characters, cn, co) {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "No such character.\n",
                );
                return;
            }

            // check for recently-dead/corpse
            let corpse_owner = if (gs.characters[co].flags & CharacterFlags::Body.bits()) != 0 {
                Some(gs.characters[co].data[core::constants::CHD_CORPSEOWNER])
            } else {
                None
            };

            if let Some(owner) = corpse_owner {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Character recently deceased; try {}.\n", owner),
                );
                return;
            }

            if co == cn {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "You can't summon yourself!\n",
                );
                return;
            }
        } else {
            // at least 2 args: find by name/rank, support spec3 (which)
            let mut count = 0usize;

            // validate numeric rank if spec2 starts with digit
            if spec2
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
                && let Ok(rank) = spec2.parse::<usize>()
                && rank >= ranks::TOTAL_RANKS
            {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("No such rank: {}\n", spec2),
                );
                return;
            }

            let which = spec3.parse::<usize>().unwrap_or(1).max(1);
            let mut cursor = 0usize;

            while count < which {
                let found = Self::find_next_char(&gs.characters, cursor, spec1, spec2) as usize;
                if found == 0 {
                    break;
                }
                cursor = found;

                // ignore self
                if found == cn {
                    continue;
                }

                // ignore bodies
                let is_body = (gs.characters[found].flags & CharacterFlags::Body.bits()) != 0;
                if is_body {
                    continue;
                }

                // ignore sleeping players
                let skip_sleeping = gs.characters[found].is_player()
                    && gs.characters[found].used != core::constants::USE_ACTIVE;
                if skip_sleeping {
                    continue;
                }

                // invisibility check: ignore whom we can't see
                if Self::invis(&gs.characters, cn, found) {
                    continue;
                }

                count += 1;
                if count == which {
                    co = found;
                }
            }

            if co == 0 {
                // Not found — produce message similar to original C++ but simpler here
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Couldn't find a {} {}.\n", spec1, spec2),
                );
                return;
            }
        }

        // At this point we have a target `co` to summon
        let (x, y, xo, yo) = {
            let summoner = &gs.characters[cn];
            let mut target_x = i32::from(summoner.x);
            let mut target_y = i32::from(summoner.y);

            // position in front of summoner based on direction
            match summoner.dir {
                DX_RIGHT => target_x += 1,
                DX_RIGHTUP => {
                    target_x += 1;
                    target_y -= 1;
                }
                DX_UP => target_y -= 1,
                DX_LEFTUP => {
                    target_x -= 1;
                    target_y -= 1;
                }
                DX_LEFT => target_x -= 1,
                DX_LEFTDOWN => {
                    target_x -= 1;
                    target_y += 1;
                }
                DX_DOWN => target_y += 1,
                DX_RIGHTDOWN => {
                    target_x += 1;
                    target_y += 1;
                }
                _ => {}
            }

            let tx = (target_x).clamp(1, core::constants::SERVER_MAPX - 2) as usize;
            let ty = (target_y).clamp(1, core::constants::SERVER_MAPY - 2) as usize;

            let xo = i32::from(gs.characters[co].x);
            let yo = i32::from(gs.characters[co].y);

            (tx, ty, xo, yo)
        };

        if !Self::transfer_char(gs, co, x, y) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "god_transfer_char() failed.\n",
            );

            // show effects at original and current position
            EffectManager::fx_add_effect(&mut gs.effects, 12, 0, xo, yo, 0);
            EffectManager::fx_add_effect(&mut gs.effects, 12, 0, xo, yo, 0);

            return;
        }

        let character_name = gs.characters[co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("{} was summoned.\n", character_name),
        );

        log::info!("IMP: summoned character {}.", co);
    }

    /// Create a temporary mirror copy of a target character for inspection.
    ///
    /// Duplicates attributes into a new temporary character instance.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `spec1`, `spec2` - Mirror parameters
    pub fn mirror(gs: &mut GameState, cn: usize, spec1: &str, spec2: &str) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Parse bonus from spec2
        let bonus = if !spec2.is_empty() {
            spec2.parse::<i32>().unwrap_or(0)
        } else {
            0
        };

        // Parse character number or find by name
        if spec1.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "create mirror-enemy of whom?\n",
            );
            return;
        }
        let Some(co) = resolve_char_target(
            &gs.characters,
            &mut gs.outbox,
            cn,
            spec1,
            CharTargetKind::Player,
        ) else {
            return;
        };

        if gs.characters[co].flags & CharacterFlags::Body.bits() != 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Character recently deceased.\n",
            );
            return;
        }

        if !gs.characters[co].is_player() {
            let target_name = gs.characters[co].get_name().to_owned();
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "{} is not a player, and you can't mirror monsters!\n",
                    target_name
                ),
            );
            return;
        }

        if co == cn {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                "You want an enemy? Here it is...!\n",
            );
        }

        // Create mirror character with template 968
        let cc = match Self::create_char(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &gs.character_templates,
            968,
            false,
        ) {
            Some(cc) => cc as usize,
            None => {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "god_create_char() failed.\n",
                );
                return;
            }
        };

        // Copy attributes from target to mirror
        {
            let target_name_bytes = gs.characters[co].name;
            let target_sprite = gs.characters[co].sprite;
            let target_attrib = gs.characters[co].attrib;
            let target_hp = gs.characters[co].hp;
            let target_end = gs.characters[co].end;
            let target_mana = gs.characters[co].mana;
            let target_skill = gs.characters[co].skill;
            let target_kindred = gs.characters[co].kindred as u32;
            let caster_weapon = gs.characters[cn].weapon;
            let caster_armor = gs.characters[cn].armor;
            let caster_x = gs.characters[cn].x;
            let caster_y = gs.characters[cn].y;

            let mirror = &mut gs.characters[cc];
            mirror.name = target_name_bytes;
            mirror.sprite = target_sprite;

            // Copy attributes
            for (i, src) in target_attrib[..5].iter().enumerate() {
                mirror.attrib[i][0] = src[0];
            }

            // Copy max HP/END/MANA
            mirror.hp[0] = target_hp[0];
            mirror.end[0] = target_end[0];
            mirror.mana[0] = target_mana[0];

            // Copy skills
            for (dst, src) in mirror.skill[1..35]
                .iter_mut()
                .zip(target_skill[1..35].iter())
            {
                dst[0] = src[0];
            }

            // Calculate hand-to-hand skill based on kindred
            if target_kindred
                & (traits::KIN_TEMPLAR | traits::KIN_ARCHTEMPLAR | traits::KIN_SEYAN_DU)
                != 0
            {
                // TH -> hand2hand (str,str,agi)
                mirror.skill[0][0] = (i32::from(target_skill[skills::SK_WEAPON][0])
                    + bonus
                    + (i32::from(target_attrib[4][0]) - i32::from(target_attrib[0][0])) / 5)
                    .clamp(0, 65535) as u16;
            } else if target_kindred & (traits::KIN_HARAKIM | traits::KIN_ARCHHARAKIM) != 0 {
                // Dag-> hand2hand (wil,agi,int)
                mirror.skill[0][0] = (i32::from(target_skill[skills::SK_WEAPON][0])
                    + bonus
                    + (i32::from(target_attrib[2][0]) - i32::from(target_attrib[4][0])) / 5)
                    .clamp(0, 65535) as u16;
            } else if target_kindred
                & (traits::KIN_MERCENARY | traits::KIN_SORCERER | traits::KIN_WARRIOR)
                != 0
            {
                // Swo-> hand2hand (wil,agi,str)
                mirror.skill[0][0] =
                    (i32::from(target_skill[skills::SK_WEAPON][0]) + bonus).clamp(0, 65535) as u16;
            }

            mirror.weapon = caster_weapon;
            mirror.armor = caster_armor;
            mirror.set_do_update_flags();

            // Drop the mirror at caster's position
            Self::drop_char_fuzzy(gs, cc, caster_x as usize, caster_y as usize);

            // Add target as enemy
            driver::npc_add_enemy(&mut gs.characters, &gs.globals, cc, co, true);

            let target_name = c_string_to_str(&target_name_bytes);
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Mirror of {} active (bonus: {})\n", target_name, bonus),
            );
        }
    }

    /// Create a thrall (controlled NPC) bound to the caller.
    ///
    /// Returns the thrall character index or 0 on failure.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `spec1`, `spec2` - Target and options
    ///
    /// # Returns
    ///
    /// * Value returned by `thrall`.
    pub fn thrall(gs: &mut GameState, cn: usize, spec1: &str, spec2: &str) -> i32 {
        if !Character::is_sane_character(cn) {
            return 0;
        }

        // Check for arguments
        if spec1.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "enthrall whom?\n",
            );
            return 0;
        }

        let co = if spec2.is_empty() {
            // Only one argument - a character number or (partial) NPC name
            let Some(co) = resolve_char_target(
                &gs.characters,
                &mut gs.outbox,
                cn,
                spec1,
                CharTargetKind::Npc,
            ) else {
                return 0;
            };

            if gs.characters[co].flags & CharacterFlags::Body.bits() != 0 {
                let corpse_owner = gs.characters[co].data[core::constants::CHD_COMPANION];
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Character recently deceased; try {}.\n", corpse_owner),
                );
                return 0;
            }

            if co == cn {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "You can't enthrall yourself!\n",
                );
                return 0;
            }

            co
        } else {
            // At least 2 arguments - find character by name/rank
            let mut co = 0usize;
            loop {
                co = Self::find_next_char(&gs.characters, co, spec1, spec2) as usize;
                if co == 0 {
                    break;
                }
                if co == cn {
                    continue; // ignore self
                }
                let should_continue = gs.characters[co].flags & CharacterFlags::Body.bits() != 0;
                if should_continue {
                    continue; // ignore bodies
                }
                break;
            }

            if co == 0 {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Couldn't find a {} {}.\n", spec1, spec2),
                );
                return 0;
            }
            co
        };

        // Validate target
        let validation_failed = {
            if gs.characters[co].is_player() {
                let target_name = gs.characters[co].get_name().to_owned();
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!(
                        "{} is a player, and you can't enthrall players!\n",
                        target_name
                    ),
                );
                true
            } else if gs.characters[co].data[42] > 65536 {
                // Check if already a companion/thrall (data[42] is group, companions have group 65536+cn)
                let target_name = gs.characters[co].get_name().to_owned();
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!(
                        "{} is a companion/thrall, and you can't enthrall them!\n",
                        target_name
                    ),
                );
                true
            } else {
                false
            }
        };

        if validation_failed {
            return 0;
        }

        // Calculate position in front of summoner
        let (x, y) = {
            let summoner = &gs.characters[cn];
            let mut x = i32::from(summoner.x);
            let mut y = i32::from(summoner.y);

            match summoner.dir {
                DX_RIGHT => x += 1,
                DX_RIGHTUP => {
                    x += 1;
                    y -= 1;
                }
                DX_UP => y -= 1,
                DX_LEFTUP => {
                    x -= 1;
                    y -= 1;
                }
                DX_LEFT => x -= 1,
                DX_LEFTDOWN => {
                    x -= 1;
                    y += 1;
                }
                DX_DOWN => y += 1,
                DX_RIGHTDOWN => {
                    x += 1;
                    y += 1;
                }
                _ => {}
            }

            (x as usize, y as usize)
        };

        // Get target template and create thrall
        let target_template = gs.characters[co].temp;

        let ct = match Self::create_char(
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &gs.character_templates,
            target_template as usize,
            true,
        ) {
            Some(ct) => ct as usize,
            None => {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    "god_create_char() failed.\n",
                );
                return 0;
            }
        };

        // Configure the thrall
        {
            let target_name_bytes = gs.characters[co].name;
            let target_reference = gs.characters[co].reference;
            let target_description = gs.characters[co].description;

            gs.characters[ct].name = target_name_bytes;
            gs.characters[ct].reference = target_reference;
            gs.characters[ct].description = target_description;

            // Make thrall act like a ghost companion
            gs.characters[ct].temp = core::constants::CT_COMPANION as u16;
            let ticker = gs.globals.ticker;
            gs.characters[ct].data[64] = ticker + 7 * 24 * 3600 * core::constants::TICKS; // die in one week
            gs.characters[ct].data[42] = (65536 + cn) as i32; // set group
            gs.characters[ct].data[59] = (65536 + cn) as i32; // protect all other members of this group

            // Make thrall harmless
            gs.characters[ct].data[24] = 0; // do not interfere in fights
            gs.characters[ct].data[36] = 0; // no walking around
            gs.characters[ct].data[43] = 0; // don't attack anyone
            gs.characters[ct].data[80] = 0; // no enemies
            gs.characters[ct].data[63] = cn as i32; // obey and protect enthraller

            gs.characters[ct].flags |=
                CharacterFlags::ShutUp.bits() | CharacterFlags::Thrall.bits();

            // Remove labyrinth items from worn slots
            for n in 0..20 {
                let item_id = gs.characters[ct].worn[n] as usize;
                if item_id != 0
                    && gs.items[item_id].flags & core::constants::ItemFlags::IF_LABYDESTROY.bits()
                        != 0
                {
                    gs.items[item_id].used = 0;
                    gs.characters[ct].worn[n] = 0;
                }
            }

            // Remove labyrinth items from inventory
            for n in 0..40 {
                let item_id = gs.characters[ct].item[n] as usize;
                if item_id != 0
                    && gs.items[item_id].flags & core::constants::ItemFlags::IF_LABYDESTROY.bits()
                        != 0
                {
                    gs.items[item_id].used = 0;
                    gs.characters[ct].item[n] = 0;
                }
            }

            // Remove labyrinth item from carried item
            let citem = gs.characters[ct].citem as usize;
            if citem != 0
                && gs.items[citem].flags & core::constants::ItemFlags::IF_LABYDESTROY.bits() != 0
            {
                gs.items[citem].used = 0;
                gs.characters[ct].citem = 0;
            }

            target_name_bytes
        };

        // Drop thrall at calculated position
        if !Self::drop_char_fuzzy(gs, ct, x, y) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "god_drop_char_fuzzy() called from god_thrall() failed.\n",
            );
            Self::destroy_items(&mut gs.items, &mut gs.characters, ct);
            gs.characters[ct].used = core::constants::USE_EMPTY;
            return 0;
        }

        let target_name_bytes = gs.characters[ct].name;
        let target_name = c_string_to_str(&target_name_bytes);
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("{} was enthralled.\n", target_name),
        );

        ct as i32
    }

    /// Logs out the player when they walk into a tavern.
    ///
    /// # Arguments
    /// * `cn` - Target character
    pub fn tavern(gs: &mut GameState, cn: usize) {
        if !Character::is_sane_character(cn) {
            log::error!("god_tavern() called with invalid character number: {}", cn);
            return;
        }

        if gs.characters[cn].is_usurp_or_thrall() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "NPCs cannot use the tavern.\n",
            );
            return;
        }

        gs.characters[cn].tavern_x = gs.characters[cn].x as u16;
        gs.characters[cn].tavern_y = gs.characters[cn].y as u16;
        let player_id = gs.characters[cn].player as usize;

        chlog!(cn, "Entered tavern and will be logged out.");
        player::connection::plr_logout(gs, cn, player_id, LogoutReason::Tavern);
    }

    /// Admin command used to adjust a character's experience. Only
    /// dispatched from administrative commands in-game.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `arg1` - Target character or can be the amount if arg2 is empty (apply to self)
    /// * `arg2` - Increase amount
    pub fn raise_char(gs: &mut GameState, cn: usize, arg1: &str, arg2: &str) {
        log::debug!(
            "god_raise_char() called with arg1='{}', arg2='{}'",
            arg1,
            arg2
        );

        if !Character::is_sane_character(cn) {
            log::error!(
                "god_raise_char() called with invalid character number: {}",
                cn
            );
            return;
        }

        let target_arg_storage;
        let (target_arg, value_arg) = if arg2.is_empty() {
            log::debug!(
                "god_raise_char(): single-argument mode, applying to self: {}",
                cn
            );
            target_arg_storage = cn.to_string();
            (target_arg_storage.as_str(), arg1)
        } else {
            (arg1, arg2)
        };

        let Some(co) = resolve_char_target(
            &gs.characters,
            &mut gs.outbox,
            cn,
            target_arg,
            CharTargetKind::Any,
        ) else {
            return;
        };
        let name = gs.characters[co].get_name().to_owned();

        let value = match value_arg.parse::<i32>() {
            Ok(v) => v,
            Err(_) => {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Invalid raise value: {}\n", value_arg),
                );
                return;
            }
        };

        if !Character::is_sane_character(co) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid character number: {}\n", co),
            );
            return;
        }

        if value < 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid raise value - must be positive: {}\n", value),
            );
            return;
        }

        // We intentionally do not use the EXP bonuses here,
        // as this is a direct admin command to adjust experience.
        gs.characters[co].points += value;
        gs.characters[co].points_tot += value;

        chlog!(cn, "Raised character {} experience by {}\n", name, value);

        gs.do_check_new_level(co);
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            co,
            core::types::FontColor::Green,
            format!(
                "You have been rewarded by the gods. You receive {} experience points.\n",
                value
            )
            .as_str(),
        );
    }

    /// Admin command used to adjust character experience downward.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    /// * `arg1` - Target character or can be the amount of arg2 isn't provided.
    /// * `arg2` - Decrease amount
    pub fn lower_char(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        arg1: &str,
        arg2: &str,
    ) {
        log::debug!(
            "god_lower_char() called with arg1='{}', arg2='{}'",
            arg1,
            arg2
        );

        if !Character::is_sane_character(cn) {
            log::error!(
                "god_lower_char() called with invalid character number: {}",
                cn
            );
            return;
        }

        let target_arg_storage;
        let (target_arg, value_arg) = if arg2.is_empty() {
            log::debug!(
                "god_lower_char(): single-argument mode, applying to self: {}",
                cn
            );
            target_arg_storage = cn.to_string();
            (target_arg_storage.as_str(), arg1)
        } else {
            (arg1, arg2)
        };

        let Some(co) = resolve_char_target(characters, outbox, cn, target_arg, CharTargetKind::Any)
        else {
            return;
        };
        let name = characters[co].get_name().to_owned();

        let value = match value_arg.parse::<i32>() {
            Ok(v) => v,
            Err(_) => {
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Invalid lower value: {}\n", value_arg),
                );
                return;
            }
        };

        if !Character::is_sane_character(co) {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid character number: {}\n", co),
            );
            return;
        }

        if value < 0 {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid lower value - must be positive: {}\n", value),
            );
            return;
        }

        characters[co].points -= value;
        characters[co].points_tot -= value;

        chlog!(cn, "Lowered character {} experience by {}\n", name, value);

        do_character_log(
            characters,
            outbox,
            co,
            core::types::FontColor::Red,
            format!(
                "You have been punished by the gods. You lose {} experience points.\n",
                value
            )
            .as_str(),
        );
    }

    /// Add gold/silver to a character's coin purse.
    ///
    /// `value` is the gold amount; `silver` can add extra silver pieces.
    ///
    /// # Arguments
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Requesting character
    /// * `arg` - Recipient character or empty (if self)
    /// * `value` - Gold amount
    /// * `silver` - Silver amount
    pub fn gold_char(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        arg: &str,
        gold: u32,
        silver: u32,
    ) {
        log::debug!(
            "gold_char() called with arg='{}', gold='{}', silver='{}'",
            arg,
            gold,
            silver
        );

        if !Character::is_sane_character(cn) {
            log::error!("gold_char() called with invalid character number: {}", cn);
            return;
        }

        let total_silver = gold * 100 + silver;

        let target_arg_storage;
        let target_arg = if arg.is_empty() {
            log::debug!(
                "gold_char(): single-argument mode, applying to self: {}",
                cn
            );
            target_arg_storage = cn.to_string();
            target_arg_storage.as_str()
        } else {
            arg
        };

        let Some(co) = resolve_char_target(characters, outbox, cn, target_arg, CharTargetKind::Any)
        else {
            return;
        };
        let name = characters[co].get_name().to_owned();

        let target = &mut characters[co];
        target.gold = (target.gold + total_silver as i32).max(0);
        target.set_do_update_flags();
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Gave {} silver to character {}\n", total_silver, name),
        );
    }

    /// Permanently erase a character or NPC from the world.
    ///
    /// With `erase_player` set, player accounts may be removed; safety
    /// checks prevent accidental deletion of important characters.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - Target character
    /// * `erase_player` - If non-zero, allow player erasure
    pub fn erase(gs: &mut GameState, cn: usize, co: usize, erase_player: i32) {
        if co == 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "No such character.\n",
            );
            return;
        }

        // Check if character is sane
        if !Character::is_sane_character(co) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Bad character number: {}\n", co),
            );
            return;
        }

        // Check if character is used
        let is_used = gs.characters[co].used != core::constants::USE_EMPTY;
        let is_player_or_usurp = (gs.characters[co].flags
            & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
            != 0;
        let character_name = gs.characters[co].name;

        if !is_used {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Character {} is unused anyway.\n", co),
            );
            return;
        }

        // Check if player/QM but erase_player is false
        if is_player_or_usurp && erase_player == 0 {
            let name_str = c_string_to_str(&character_name);
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "{} is a player or QM; use #PERASE if you insist.\n",
                    name_str
                ),
            );
            return;
        }

        // Check if erase_player is true but character is not player/usurp
        if erase_player != 0 && !is_player_or_usurp {
            let name_str = c_string_to_str(&character_name);
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("{} is not a player; use #ERASE for NPCs.\n", name_str),
            );
            return;
        }

        if erase_player != 0 {
            // Erasing a player
            let name_str = c_string_to_str(&character_name);
            let player_id = gs.characters[co].player as usize;

            player::connection::plr_logout(gs, co, player_id, LogoutReason::Shutdown);

            gs.erase_api_character_slot(co);
            gs.characters[co].used = core::constants::USE_EMPTY;

            chlog!(cn, "IMP: Erased player {} ({}).", co, name_str);

            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("Player {} ({}) is no more.\n", co, name_str),
            );
        } else {
            // Erasing an NPC
            let name_str = c_string_to_str(&character_name);

            // Call do_char_killed(0, co)
            gs.do_character_killed(co, 0, false);

            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("NPC {} ({}) is no more.\n", co, name_str),
            );
        }
    }

    /// Kick a character from the server (mark as kicked and perform cleanup).
    ///
    /// Administrative action that ensures the target is disconnected and
    /// flagged appropriately.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - Target character to kick
    pub fn kick(gs: &mut GameState, cn: usize, co: usize) {
        // Check co == 0
        if co == 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "No such character.\n",
            );
            return;
        }

        // Check if character is sane and used
        if !Character::is_sane_character(co) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Bad character number: {}\n", co),
            );
            return;
        }

        let is_used = gs.characters[co].used != core::constants::USE_EMPTY;
        let character_name = gs.characters[co].name;

        if !is_used {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Character {} is unused anyway.\n", co),
            );
            return;
        }

        let name_str = c_string_to_str(&character_name);
        let player_id = gs.characters[co].player as usize;

        player::connection::plr_logout(gs, co, player_id, LogoutReason::IdleTooLong);

        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!("Kicked {}.\n", name_str),
        );

        chlog!(cn, "IMP: Kicked {} ({}).", name_str, co);

        // Set CF_KICKED flag
        gs.characters[co].flags |= CharacterFlags::Kicked.bits();
    }

    /// Set a specific skill value for target character `co`.
    ///
    /// Validates the skill index and clamps the value before assignment.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - Target character
    /// * `n` - Skill index
    /// * `val` - New skill value
    pub fn skill(gs: &mut GameState, cn: usize, co: usize, n: i32, val: i32) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        if !(0..core::skills::MAX_SKILLS as i32).contains(&n) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid skill number: {}\n", n),
            );
            return;
        }

        let val = val.clamp(0, 65535);

        let skill_name = core::skills::get_skill_name(n as usize);

        let target_name = gs.characters[co].get_name().to_owned();
        let target = &mut gs.characters[co];
        target.skill[n as usize][0] = val as u16;
        target.skill[n as usize][1] = val as u16;
        target.set_do_update_flags();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Set skill {} ({}) to {} for character {}\n",
                n, skill_name, val, target_name
            ),
        );
    }

    /// Donate an item to one of the server's donation locations.
    ///
    /// Drops the item at the configured temple coordinates; `place` selects
    /// which temple to use.
    ///
    /// # Arguments
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    /// * `see_map` - Per-character visibility caches.
    /// * `vis` - Global visibility scratch state.
    /// * `item_id` - Item instance index
    /// * `place` - Donation site selector
    pub fn donate_item(
        map: &mut [core::types::Map],
        items: &mut [core::types::Item],
        characters: &[core::types::Character],
        globals: &core::types::Global,
        see_map: &mut [core::types::SeeMap],
        vis: &mut crate::state::visibility::VisScratch,
        item_id: usize,
        place: i32,
    ) {
        // Donation locations:
        // Temple of Skua: (497, 512)
        // Temple of the Purple One: (560, 542)
        const DON_X: [usize; 2] = [497, 560];
        const DON_Y: [usize; 2] = [512, 542];

        if !core::types::Item::is_sane_item(item_id) {
            log::warn!("Attempt to god_donate_item {}", item_id);
            return;
        }

        // If place is not 1 or 2, pick randomly
        let place = if !(1..=2).contains(&place) {
            1 + helpers::random_mod_i32(2)
        } else {
            place
        };

        let x = DON_X[(place - 1) as usize];
        let y = DON_Y[(place - 1) as usize];

        // Try to drop the item at the donation location
        if !Self::drop_item_fuzzy(map, items, characters, globals, see_map, vis, item_id, x, y) {
            // If drop fails, destroy the item. Clear carried field to prevent
            // stale references (though drop_item_fuzzy should have already done this).
            items[item_id].carried = 0;
            items[item_id].x = 0;
            items[item_id].y = 0;
            items[item_id].used = core::constants::USE_EMPTY;
        }
    }

    /// Set raw flag bits on a target character. These are only dispatched
    /// via administrative commands in-game.
    ///
    /// Administrative helper to OR the provided `flag` into the target's
    /// flag field.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `effects` - Effect table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `arg1` - Value passed to `set_flag`.
    /// * `flag` - Value passed to `set_flag`.
    pub fn set_flag(
        characters: &mut [core::types::Character],
        effects: &mut [core::types::Effect],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        arg1: &str,
        flag: u64,
    ) {
        log::debug!(
            "god_set_flag() called with arg1='{}', flag={:x}",
            arg1,
            flag
        );
        if !Character::is_sane_character(cn) {
            return;
        }

        // Ensure we have an owned string in case we need to use the numeric id as a name
        let query = if arg1.is_empty() {
            // Default to own character if argument wasn't provided
            cn.to_string()
        } else {
            arg1.to_owned()
        };

        if let Some(co) = resolve_char_target(characters, outbox, cn, &query, CharTargetKind::Any) {
            let name = characters[co].get_name().to_owned();
            // Toggle the flag
            if characters[co].flags & flag != 0 {
                characters[co].flags &= !flag;
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Green,
                    &format!(
                        "Removed flag {} ({:x}) from character {}\n",
                        character_flags_name(CharacterFlags::from_bits_truncate(flag)),
                        flag,
                        name
                    ),
                );
            } else {
                characters[co].flags |= flag;
                do_character_log(
                    characters,
                    outbox,
                    cn,
                    core::types::FontColor::Green,
                    &format!(
                        "Added flag {} ({:x}) to character '{}'\n",
                        character_flags_name(CharacterFlags::from_bits_truncate(flag)),
                        flag,
                        name
                    ),
                );
            }

            characters[co].set_do_update_flags();

            if flag == CharacterFlags::Invisible.bits() {
                let x = i32::from(characters[co].x);
                let y = i32::from(characters[co].y);
                EffectManager::fx_add_effect(effects, 12, 0, x, y, 0);
            }
        }
    }

    /// Toggle the purple (privileged) status for a character.
    ///
    /// Grants or removes purple display/privileges from `co`.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    pub fn set_purple(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        // Toggle purple (PK) status
        // Assuming there's a PK flag in constants
        let pk_flag = 0x1000000u64; // Example PK flag
        let target_name = characters[co].get_name().to_owned();

        if characters[co].flags & pk_flag != 0 {
            characters[co].flags &= !pk_flag;
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Removed PK status from character {}\n", target_name),
            );
        } else {
            characters[co].flags |= pk_flag;
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Green,
                &format!("Added PK status to character {}\n", target_name),
            );
        }

        characters[co].set_do_update_flags();
    }

    /// Change the race/template of character `co` to `temp`.
    ///
    /// Completely replaces the character with the template, preserving only
    /// essential account information like name, passwords, gold, and depot.
    /// This resets all stats, skills, and experience to template defaults.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    /// * `temp` - Value passed to `racechange`.
    pub fn racechange(gs: &mut GameState, co: usize, temp: i32) {
        if !Character::is_sane_character(co) {
            return;
        }

        // Only allow for players
        let is_player = gs.characters[co].is_player();
        if !is_player {
            return;
        }

        if temp < 0 || temp >= core::constants::MAXTCHARS as i32 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                core::types::FontColor::Red,
                &format!("Invalid character template: {}\n", temp),
            );
            log::error!("Invalid character template: {}", temp);
            return;
        }

        let template = gs.character_templates[temp as usize];

        if template.used == core::constants::USE_EMPTY {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                co,
                core::types::FontColor::Red,
                &format!("Template {} is not in use\n", temp),
            );
            log::error!("Template {} is not in use", temp);
            return;
        }

        // First destroy all items
        Self::destroy_items(&mut gs.items, &mut gs.characters, co);

        // A full race change rebuilds the character from scratch, so every
        // talent effect, talent-granted skill and talent point is erased with
        // no experience or point payback. Must run while `kindred` still
        // names the *old* class so the right talent tree is consulted.
        player::talent_trees::wipe_talents(
            &mut gs.characters,
            &mut gs.talent_primary_hit_counts,
            co,
        );

        {
            let character = &mut gs.characters[co];

            // Preserve important data before replacing
            let old_pass1 = character.pass1;
            let old_pass2 = character.pass2;
            let old_gold = character.gold;
            let old_name = character.name;
            let old_reference = character.reference;
            let old_description = character.description;
            let old_dir = character.dir;
            let old_creation_date = character.creation_date;
            let old_login_date = character.login_date;
            let old_flags = character.flags;
            let old_kindred = character.kindred;
            let old_total_online_time = character.total_online_time;
            let old_current_online_time = character.current_online_time;
            let old_comp_volume = character.comp_volume;
            let old_raw_volume = character.raw_volume;
            let old_idle = character.idle;
            let old_x = character.x;
            let old_y = character.y;
            let old_tox = character.tox;
            let old_toy = character.toy;
            let old_frx = character.frx;
            let old_fry = character.fry;
            let old_mode = character.mode;
            let old_player = character.player;
            let old_luck = character.luck;
            let old_light = character.light;
            let old_status = character.status;
            let old_status2 = character.status2;
            let old_data = character.data;
            let old_depot = character.depot;
            // future3[0]/[1] are pentagram-solve/quest-completion progress
            // and [7]/[8]/[9] quest started/item/sub-item progress, which must
            // survive a race change; the rest of future3 (incl.
            // the Seyan'Du rune slots) comes fresh from the template below,
            // since character_templates carry stale/garbage values there
            // (never zeroed, previously harmless unused padding).
            let old_pentagram_solves = character.future3[0];
            let old_quest_completion_bits = character.future3[1];
            let old_quest_started_bits =
                character.future3[crate::quest_completion::QUEST_STARTED_IDX];
            let old_quest_item_obtained_bits =
                character.future3[crate::quest_completion::QUEST_ITEM_OBTAINED_IDX];
            let old_quest_subitem_bits =
                character.future3[crate::quest_completion::QUEST_SUBITEM_OBTAINED_IDX];

            // Replace character with template
            *character = template;

            // Restore preserved fields
            character.temp = temp as u16;
            character.pass1 = old_pass1;
            character.pass2 = old_pass2;
            character.gold = old_gold;
            character.name = old_name;
            character.reference = old_reference;
            character.description = old_description;
            character.dir = old_dir;

            // Set temple/tavern to mercenary home by default
            character.temple_x = 512;
            character.temple_y = 512;
            character.tavern_x = 512;
            character.tavern_y = 512;

            character.creation_date = old_creation_date;
            character.login_date = old_login_date;
            character.flags = old_flags;

            // Preserve purple kindred if they had it
            if (old_kindred & traits::KIN_PURPLE as i32) != 0 {
                character.kindred |= traits::KIN_PURPLE as i32;
                character.temple_x = 558;
                character.temple_y = 542;
            }

            character.total_online_time = old_total_online_time;
            character.current_online_time = old_current_online_time;
            character.comp_volume = old_comp_volume;
            character.raw_volume = old_raw_volume;
            character.idle = old_idle;

            // Set action times to max (full health/mana/endurance)
            character.a_end = 1000000;
            character.a_hp = 1000000;
            character.a_mana = 1000000;

            // Restore position
            character.x = old_x;
            character.y = old_y;
            character.tox = old_tox;
            character.toy = old_toy;
            character.frx = old_frx;
            character.fry = old_fry;

            character.mode = old_mode;
            character.used = core::constants::USE_ACTIVE;
            character.player = old_player;
            character.alignment = 0;
            character.luck = old_luck;
            character.light = old_light;
            character.status = old_status;
            character.status2 = old_status2;

            // Clear inventory, worn, and spell arrays (already done by destroy_items)
            for n in 0..40 {
                character.item[n] = 0;
            }
            for n in 0..20 {
                character.worn[n] = 0;
                character.spell[n] = 0;
            }

            // Restore data array but reset specific fields
            character.data = old_data;
            character.data[18] = 0; // pentagram experience
            character.data[20] = 0; // highest gorge solved
            character.data[21] = 0; // seyan'du sword bits
            character.data[22] = 0; // arena monster reset
            character.data[45] = 0; // current rank

            // Restore depot
            character.depot = old_depot;

            character.future3[0] = old_pentagram_solves;
            character.future3[1] = old_quest_completion_bits;
            character.future3[crate::quest_completion::QUEST_STARTED_IDX] = old_quest_started_bits;
            character.future3[crate::quest_completion::QUEST_ITEM_OBTAINED_IDX] =
                old_quest_item_obtained_bits;
            character.future3[crate::quest_completion::QUEST_SUBITEM_OBTAINED_IDX] =
                old_quest_subitem_bits;
            // Reset the Seyan'Du rune loadout so a fresh class never starts
            // out with a bogus swap cooldown inherited from template garbage.
            character.future3[3] = 0;
            character.future3[4] = 0;

            character.set_do_update_flags();

            log::info!(
                "Changed race of character {} to template {}",
                character.get_name(),
                temp
            );
        }

        do_update_char(&mut gs.characters, co);

        // The talent snapshot is otherwise only pushed on login and rank-up,
        // so without this the client would keep rendering the talents the
        // character had before the rebuild.
        let player_id = gs.characters[co].player as usize;
        if player_id > 0 && player_id < gs.players.len() && gs.players[player_id].usnr == co {
            crate::player::commands::send_set_char_talents(gs, player_id);
            crate::player::commands::send_set_char_rune_state(gs, player_id);
        }

        gs.sync_character_selection_metadata(co);
    }

    /// Save character `co` to persistent storage.
    ///
    /// Returns `1` on success and performs necessary write operations.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    ///
    /// # Returns
    ///
    /// * `true` when `save` succeeds or the condition is met, otherwise `false`.
    pub fn save(gs: &mut GameState, cn: usize, co: usize) -> bool {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return false;
        }

        if !gs.characters[co].is_player() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Cannot save non-player character\n",
            );
            return false;
        }

        let target_name = gs.characters[co].get_name().to_owned();
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Saving character {}\n", target_name),
        );
        // TODO: Actual save logic would write to disk

        true
    }

    /// Command to make `co` perform a slap animation (cosmetic/admin).
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    pub fn slap(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let (damage, target_name) = {
            let target = &mut characters[co];

            let damage = (target.hp[0] / 10).max(1);
            target.hp[5] = (i32::from(target.hp[5]) - i32::from(damage)).max(1) as u16;
            target.set_do_update_flags();

            (damage, target.get_name().to_owned())
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Slapped character {} for {} damage\n", target_name, damage),
        );
    }

    /// Change a character's sprite id.
    ///
    /// Performs validation of the sprite id before updating the character.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    /// * `sprite` - Value passed to `spritechange`.
    pub fn spritechange(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
        sprite: i32,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        if !(0..=10000).contains(&sprite) {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid sprite number: {}\n", sprite),
            );
            return;
        }

        let target_name = {
            let target = &mut characters[co];
            target.sprite = sprite as u16;
            target.set_do_update_flags();
            target.get_name().to_owned()
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Changed sprite of character {} to {}\n",
                target_name, sprite
            ),
        );
    }

    /// Adjust the `luck` stat for a character.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    /// * `value` - Value used by this function.
    pub fn luck(gs: &mut GameState, cn: usize, co: usize, value: i32) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let value = value.clamp(-10000, 10000);

        let target_name = {
            let target = &mut gs.characters[co];
            target.luck = value;
            target.set_do_update_flags();
            target.get_name().to_owned()
        };

        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Set luck of character {} to {}\n", target_name, value),
        );
    }

    /// Reset a character's description to a blank/default value.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    pub fn reset_description(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let target_name = {
            let target = &mut characters[co];

            let default_desc = format!(
                "{} is a character. They look somewhat nondescript.",
                target.get_name()
            );
            target.description = default_desc
                .bytes()
                .take(200)
                .collect::<Vec<u8>>()
                .try_into()
                .unwrap_or([0; 200]);
            target.set_do_update_flags();
            target.get_name().to_owned()
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Reset description for character {}\n", target_name),
        );
    }

    /// Set or change the visible name of a character, with validation.
    ///
    /// Ensures the new name meets length and character constraints.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    /// * `name` - Name used by this function.
    pub fn set_name(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
        name: &str,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        if name.len() > 16 || name.is_empty() {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid name length: {}\n", name.len()),
            );
            return;
        }

        let old_name = {
            let target = &mut characters[co];
            let old_name = target.get_name().to_owned();
            target.name = name
                .bytes()
                .take(40)
                .collect::<Vec<u8>>()
                .try_into()
                .unwrap_or([0; 40]);
            target.set_do_update_flags();
            old_name
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Changed name of character from {} to {}\n", old_name, name),
        );
    }

    /// Usurp an NPC: take control of its slot as an admin operation.
    ///
    /// Transfers the caller into the NPC slot and preserves relevant state.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `co` - NPC to usurp
    pub fn usurp(gs: &mut GameState, cn: usize, co: usize) {
        // Check co == 0
        if co == 0 {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "No such character.\n",
            );
            return;
        }

        // Check if character is sane
        if !Character::is_sane_character(co) {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Bad character number: {}\n", co),
            );
            return;
        }

        // Check if character is used and is an NPC (not a player)
        let is_used = gs.characters[co].used != core::constants::USE_EMPTY;
        let is_player_or_usurp = (gs.characters[co].flags
            & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
            != 0;
        let character_name = gs.characters[co].name;
        let co_temp = gs.characters[co].temp;

        if !is_used || is_player_or_usurp {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Character {} is not an NPC.\n", co),
            );
            return;
        }

        let name_str = c_string_to_str(&character_name);

        log::info!("Usurping {} ({} , t={})", name_str, co, co_temp);

        // Get player number from cn
        let nr = gs.characters[cn].player;
        let was_already_usurping = gs.characters[cn].flags & CharacterFlags::Usurp.bits() != 0;
        let caller_is_player = gs.characters[cn].flags & CharacterFlags::Player.bits() != 0;
        let should_set_afk =
            caller_is_player && gs.characters[cn].data[core::constants::CHD_AFK] == 0;

        gs.characters[co].flags |= CharacterFlags::Usurp.bits();
        gs.characters[co].player = nr;

        gs.flush_outbox();
        if let Some(player) = gs.players.get_mut(nr as usize) {
            player.usnr = co;
        }

        if was_already_usurping {
            gs.characters[co].data[97] = gs.characters[cn].data[97];
            gs.characters[cn].data[97] = 0;
        } else {
            gs.characters[co].data[97] = cn as i32;
            gs.characters[cn].flags |= CharacterFlags::ComputerControlledPlayer.bits();
        }

        if caller_is_player {
            gs.characters[cn].tavern_x = gs.characters[cn].x as u16;
            gs.characters[cn].tavern_y = gs.characters[cn].y as u16;
            God::transfer_char(gs, cn, 10, 10);
            if should_set_afk {
                do_afk(&mut gs.characters, &mut gs.outbox, cn, "");
            }
        }

        player::connection::plr_logout(gs, cn, nr as usize, LogoutReason::Usurp);
        gs.characters[co].set_do_update_flags();
    }

    /// Exit usurpation mode and restore the original player character.
    ///
    /// # Arguments
    /// * `cn` - Character exiting usurp mode
    pub fn exit_usurp(gs: &mut GameState, cn: usize) {
        if !Character::is_sane_character(cn) {
            return;
        }

        gs.characters[cn].flags &= !(CharacterFlags::Usurp.bits()
            | CharacterFlags::Staff.bits()
            | CharacterFlags::Immortal.bits()
            | CharacterFlags::God.bits()
            | CharacterFlags::Creator.bits());
        let co = gs.characters[cn].data[97] as usize;

        if Character::is_sane_character(co) {
            gs.characters[co].flags &= !CharacterFlags::ComputerControlledPlayer.bits();
            let nr = gs.characters[cn].player;
            gs.characters[co].player = nr;

            gs.flush_outbox();
            if let Some(player) = gs.players.get_mut(nr as usize) {
                player.usnr = co;
            }

            God::transfer_char(gs, co, 512, 512);
            do_afk(&mut gs.characters, &mut gs.outbox, co, "");
            gs.characters[cn].set_do_update_flags();
        }
    }

    /// Spawn a Grolm NPC near the caller for testing or event purposes.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    pub fn grolm(gs: &mut GameState, cn: usize) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Create character from template 386 with items
        if let Some(co) = populate::pop_create_char(gs, 386, true) {
            let character_name = gs.characters[co].name;

            let name_str = c_string_to_str(&character_name);

            log::info!("IMP: {} is now playing {} ({})", cn, name_str, co);

            Self::usurp(gs, cn, co);
        }
    }

    /// Show internal debug/state information for the Grolm NPC.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    pub fn grolm_info(
        characters: &[core::types::Character],
        globals: &core::types::Global,
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Find character with template 498 (Grolmy)
        let co = {
            let mut found = core::constants::MAXCHARS;
            for idx in 1..core::constants::MAXCHARS {
                if characters[idx].temp == 498 {
                    found = idx;
                    break;
                }
            }
            found
        };

        // Check if found, active, and not a corpse
        let (is_valid, data_22, data_40, data_23) = if co == core::constants::MAXCHARS {
            (false, 0, 0, 0)
        } else {
            let character = &characters[co];
            let is_valid = character.used == core::constants::USE_ACTIVE
                && (character.flags & CharacterFlags::Body.bits()) == 0;
            (
                is_valid,
                character.data[22],
                character.data[40],
                character.data[23],
            )
        };

        if !is_valid || co == core::constants::MAXCHARS {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                "Grolmy is dead.\n",
            );
            return;
        }

        // Display state info
        let state_name = match data_22 {
            0 => "at_home",
            1 => "moving_out",
            2 => "moving_in",
            _ => "unknown",
        };

        let ticker = globals.ticker;
        let timer_minutes =
            f64::from(ticker - data_23) / (f64::from(core::constants::TICKS) * 60.0);

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Current state={}, runs={}, timer={:.2}m, id={}.\n",
                state_name, data_40, timer_minutes, co
            ),
        );
    }

    /// Start scripted movement or behaviour for the Grolm NPC.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    pub fn grolm_start(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Find character with template 498 (Grolmy)
        let co = {
            let mut found = core::constants::MAXCHARS;
            for idx in 1..core::constants::MAXCHARS {
                if characters[idx].temp == 498 {
                    found = idx;
                    break;
                }
            }
            found
        };

        // Check if found, active, and not a corpse
        let (is_valid, data_22) = if co == core::constants::MAXCHARS {
            (false, 0)
        } else {
            let character = &characters[co];
            let is_valid = character.used == core::constants::USE_ACTIVE
                && (character.flags & CharacterFlags::Body.bits()) == 0;
            (is_valid, character.data[22])
        };

        if !is_valid || co == core::constants::MAXCHARS {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                "Grolmy is dead.\n",
            );
            return;
        }

        // Check if already moving
        if data_22 != 0 {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                "Grolmy is already moving.\n",
            );
            return;
        }

        // Start movement
        characters[co].data[22] = 1;
    }

    /// Spawn a Gargoyle NPC near the caller for testing or event purposes.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    pub fn gargoyle(gs: &mut GameState, cn: usize) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Create character from template 495 with items
        if let Some(co) = populate::pop_create_char(gs, 495, true) {
            let character_name = gs.characters[co].name;

            let name_str = c_string_to_str(&character_name);

            log::info!("IMP: {} is now playing {} ({})", cn, name_str, co);

            Self::usurp(gs, cn, co);
        }
    }

    /// Perform a minor race/template change on the caller while preserving
    /// key attributes.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    /// * `temp` - Value passed to `minor_racechange`.
    pub fn minor_racechange(gs: &mut GameState, cn: usize, temp: i32) {
        if !Character::is_sane_character(cn) {
            return;
        }

        if temp < 0 || temp >= core::constants::MAXTCHARS as i32 {
            log::error!("Invalid character template: {}", temp);
            return;
        }

        let template = gs.character_templates[temp as usize];

        if template.used == core::constants::USE_EMPTY {
            log::error!("Template {} is not in use", temp);
            return;
        }

        {
            let character = &mut gs.characters[cn];

            character.hp[1] = template.hp[1];
            character.hp[2] = template.hp[2];
            character.hp[3] = template.hp[3];
            character.end[1] = template.end[1];
            character.end[2] = template.end[2];
            character.end[3] = template.end[3];
            character.mana[1] = template.mana[1];
            character.mana[2] = template.mana[2];
            character.mana[3] = template.mana[3];
            character.sprite = template.sprite;

            if character.kindred & (traits::KIN_PURPLE as i32) != 0 {
                character.kindred = template.kindred | (traits::KIN_PURPLE as i32);
            } else {
                character.kindred = template.kindred;
            }

            character.temp = temp as u16;
            character.weapon_bonus = template.weapon_bonus;
            character.armor_bonus = template.armor_bonus;
            character.gethit_bonus = template.gethit_bonus;

            for n in 0..5 {
                character.attrib[n][1] = template.attrib[n][1];
                character.attrib[n][2] = template.attrib[n][2];
                character.attrib[n][3] = template.attrib[n][3];
            }

            // Must run after `kindred` is updated so the talent tree of the
            // new class is consulted; talent-owned skill rows are preserved
            // instead of being zeroed by the template.
            player::talent_trees::apply_template_skills(character, &template.skill, false);

            character.data[45] = 0;
            character.set_do_update_flags();
        }

        gs.do_check_new_level(cn);
        gs.sync_character_selection_metadata(cn);
    }

    /// Force a target to say text as if they had typed it.
    ///
    /// Administrative command used to make NPCs or players speak.
    ///
    /// # Arguments
    /// * `cn` - Requesting character
    /// * `whom` - Target specification
    /// * `text` - Text to force
    pub fn force(gs: &mut GameState, cn: usize, whom: &str, text: &str) {
        // Check cn <= 0
        if cn == 0 {
            return;
        }

        // Check if whom is empty
        if whom.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "#FORCE whom?\n",
            );
            return;
        }

        // Find the character
        let Some(co_usize) = resolve_char_target(
            &gs.characters,
            &mut gs.outbox,
            cn,
            whom,
            CharTargetKind::Any,
        ) else {
            return;
        };

        // Check if character is used
        let is_used = gs.characters[co_usize].used == core::constants::USE_ACTIVE;
        let is_player = gs.characters[co_usize].flags & CharacterFlags::Player.bits() != 0;
        let character_name = gs.characters[co_usize].name;

        if !is_used {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Character is not active.\n",
            );
            return;
        }

        // Check if trying to force a player when not a god
        let is_cn_god = gs.characters[cn].flags & CharacterFlags::God.bits() != 0;

        if is_player && !is_cn_god {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Not allowed to #FORCE players.\n",
            );
            return;
        }

        // Check if text is empty
        if text.is_empty() {
            let name_str = c_string_to_str(&character_name);

            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("#FORCE {} to what?\n", name_str),
            );
            return;
        }

        let name_str = c_string_to_str(&character_name);

        log::info!(
            "IMP: {} forced {} ({}) to \"{}\"",
            cn,
            name_str,
            co_usize,
            text
        );

        // Make the character say the text
        do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, co_usize, text);

        // Show success message
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!("{} was forced.\n", name_str),
        );
    }

    /// Check whether an IP address is present in the ban list.
    ///
    /// # Arguments
    /// * `ban_list` - Runtime ban list.
    /// * `addr` - IPv4 address as integer
    ///
    /// # Returns
    ///
    /// * `true` when `is_banned` succeeds or the condition is met, otherwise `false`.
    pub fn is_banned(ban_list: &[core::types::Ban], addr: i32) -> bool {
        let addr = addr as u32;

        for ban in ban_list.iter() {
            if ban.address() == addr {
                return true;
            }
        }

        false
    }

    /// Add a single ban entry for a specific address.
    ///
    /// Records the issuer `cn` and optionally the victim `co`.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `ban_list` - Runtime ban list.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    /// * `addr` - Value passed to `add_single_ban`.
    pub fn add_single_ban(
        characters: &[core::types::Character],
        ban_list: &mut Vec<core::types::Ban>,
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
        addr: u32,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let creator_name = characters[cn].get_name().to_owned();
        let victim_name = characters[co].get_name().to_owned();

        if ban_list.len() >= 250 {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                "Ban list is full\n",
            );
            return;
        }

        let mut ban = core::types::Ban::new();
        ban.set_address(addr);
        ban.set_creator(&creator_name);
        ban.set_victim(&victim_name);

        ban_list.push(ban);

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Added ban for address {} by {}\n", addr, creator_name),
        );
    }

    /// Ban the current address of the target character `co`.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    pub fn add_ban(gs: &mut GameState, cn: usize, co: usize) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let Some(addr) = Self::online_ip_for_character(&gs.characters, &gs.players, co) else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Target is not online.\n",
            );
            return;
        };

        Self::add_single_ban(
            &gs.characters,
            &mut gs.ban_list,
            &mut gs.outbox,
            cn,
            co,
            addr,
        );
        Self::persist_ban_and_kick(gs, cn, BanTarget::Ipv4 { address: addr }, None);
    }

    /// Add a durable account, character, or IPv4 ban from an in-game god command.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state.
    /// * `cn` - Issuing character id.
    /// * `scope` - Target scope: `account`, `character`, or `ip`.
    /// * `target` - Scope-specific target value.
    /// * `reason` - Optional remainder text used as the ban reason.
    pub fn ban(gs: &mut GameState, cn: usize, scope: &str, target: &str, reason: &str) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let Some(target) = Self::parse_ban_target(
            &gs.characters,
            &gs.players,
            &mut gs.outbox,
            cn,
            scope,
            target,
        ) else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Usage: /ban <account|character|ip> <id|online character|ipv4> [reason]\n",
            );
            return;
        };

        let reason = reason.trim();
        let reason = if reason.is_empty() {
            None
        } else {
            Some(reason.to_owned())
        };
        Self::persist_ban_and_kick(gs, cn, target, reason);
    }

    /// Remove a durable account, character, or IPv4 ban from an in-game god command.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state.
    /// * `cn` - Issuing character id.
    /// * `scope` - Target scope: `account`, `character`, or `ip`.
    /// * `target` - Scope-specific target value.
    pub fn unban(gs: &mut GameState, cn: usize, scope: &str, target: &str) {
        if !Character::is_sane_character(cn) {
            return;
        }

        let Some(target) = Self::parse_ban_target(
            &gs.characters,
            &gs.players,
            &mut gs.outbox,
            cn,
            scope,
            target,
        ) else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Usage: /unban <account|character|ip> <id|online character|ipv4>\n",
            );
            return;
        };

        let request = BanWriteRequest {
            issuer_character: cn,
            action: BanWriteAction::Remove(target.clone()),
        };
        if gs.submit_ban_write(request).is_ok() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!(
                    "Removing {} ban for {}...\n",
                    target.scope(),
                    target.value()
                ),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Unable to queue ban removal: Valkey worker unavailable.\n",
            );
        }
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    fn parse_ban_target(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        scope: &str,
        target: &str,
    ) -> Option<BanTarget> {
        let scope = scope.trim().to_ascii_lowercase();
        let target = target.trim();
        if target.is_empty() {
            return None;
        }

        let co = if target.bytes().all(|b| b.is_ascii_digit()) {
            Self::online_character_from_text(target)
        } else if parse_ipv4(target).is_ok() {
            None
        } else {
            Some(resolve_char_target(
                characters,
                outbox,
                cn,
                target,
                CharTargetKind::Player,
            )?)
        };

        match scope.as_str() {
            "account" | "acct" => co
                .and_then(|co| Self::online_account_for_character(characters, players, co))
                .or_else(|| target.parse::<u64>().ok())
                .map(|account_id| BanTarget::Account { account_id }),
            "character" | "char" => co
                .and_then(|co| Self::online_api_character_for_character(characters, players, co))
                .or_else(|| target.parse::<u64>().ok())
                .map(|character_id| BanTarget::Character { character_id }),
            "ip" | "ipv4" | "addr" | "address" => co
                .and_then(|co| Self::online_ip_for_character(characters, players, co))
                .or_else(|| parse_ipv4(target).ok())
                .map(|address| BanTarget::Ipv4 { address }),
            _ => None,
        }
    }

    fn online_character_from_text(value: &str) -> Option<usize> {
        value
            .parse::<usize>()
            .ok()
            .filter(|co| Character::is_sane_character(*co))
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    fn online_player_id_for_character(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        co: usize,
    ) -> Option<usize> {
        if !Character::is_sane_character(co) {
            return None;
        }
        let player_id = characters[co].player;
        if player_id <= 0 {
            return None;
        }
        let player_id = player_id as usize;
        (player_id < players.len() && players[player_id].sock.is_some()).then_some(player_id)
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    fn online_account_for_character(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        co: usize,
    ) -> Option<u64> {
        let player_id = Self::online_player_id_for_character(characters, players, co)?;
        let account_id = players[player_id].api_account_id;
        (account_id > 0).then_some(account_id)
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    fn online_api_character_for_character(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        co: usize,
    ) -> Option<u64> {
        let player_id = Self::online_player_id_for_character(characters, players, co)?;
        let character_id = players[player_id].api_character_id;
        (character_id > 0).then_some(character_id)
    }

    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    fn online_ip_for_character(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        co: usize,
    ) -> Option<u32> {
        let player_id = Self::online_player_id_for_character(characters, players, co)?;
        let addr = players[player_id].addr;
        (addr != 0).then_some(addr)
    }

    fn persist_ban_and_kick(
        gs: &mut GameState,
        cn: usize,
        target: BanTarget,
        reason: Option<String>,
    ) {
        let created_by = gs.characters[cn].get_name().to_owned();
        let now = valkey_ban::now_secs();
        let record = BanRecord {
            id: format!("game-{}-{}-{}", now, target.scope(), target.value()),
            target: target.clone(),
            reason: reason.unwrap_or_default(),
            created_by,
            created_at: now,
            expires_at: None,
            source: "game_command".to_owned(),
        };

        let request = BanWriteRequest {
            issuer_character: cn,
            action: BanWriteAction::Upsert(record),
        };
        if gs.submit_ban_write(request).is_ok() {
            let target_value = match &target {
                BanTarget::Ipv4 { address } => ipv4_to_string(*address),
                _ => target.value(),
            };
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("Adding {} ban for {}...\n", target.scope(), target_value),
            );
        } else {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Unable to queue ban: Valkey worker unavailable.\n",
            );
        }
    }

    /// Delete a ban list entry by its index `nr`.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `ban_list` - Runtime ban list.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `nr` - Numeric identifier used by this function.
    pub fn del_ban(
        characters: &[core::types::Character],
        ban_list: &mut Vec<core::types::Ban>,
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        nr: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        if nr >= ban_list.len() {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("Invalid ban number: {}\n", nr),
            );
            return;
        }

        ban_list.remove(nr);

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Removed ban entry {}\n", nr),
        );
    }

    /// List all active ban entries to the requesting character.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `ban_list` - Runtime ban list.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    pub fn list_ban(
        characters: &[core::types::Character],
        ban_list: &[core::types::Ban],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            &format!("Ban list ({} entries):\n", ban_list.len()),
        );
        let entries: Vec<String> = ban_list
            .iter()
            .enumerate()
            .map(|(i, ban)| {
                format!(
                    "  {}: Address={}, Creator={}, Victim={}\n",
                    i,
                    ban.address(),
                    ban.creator(),
                    ban.victim()
                )
            })
            .collect();

        for entry in entries {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Green,
                &entry,
            );
        }
    }

    /// Mute a character `co` so they cannot speak publicly.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `co` - Target or counterpart character index used by this function.
    pub fn shutup(
        characters: &mut [core::types::Character],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        co: usize,
    ) {
        if !Character::is_sane_character(cn) || !Character::is_sane_character(co) {
            return;
        }

        let (target_name, was_shut_up) = {
            let target = &mut characters[co];
            let was_shut_up = target.flags & CharacterFlags::ShutUp.bits() != 0;
            if was_shut_up {
                target.flags &= !CharacterFlags::ShutUp.bits();
            } else {
                target.flags |= CharacterFlags::ShutUp.bits();
            }
            target.set_do_update_flags();
            (target.get_name().to_owned(), was_shut_up)
        };

        let msg = if was_shut_up {
            format!("Removed shutup from character {}\n", target_name)
        } else {
            format!("Added shutup to character {}\n", target_name)
        };
        do_character_log(characters, outbox, cn, core::types::FontColor::Green, &msg);
    }

    /// Display basic network timing for a character.
    ///
    /// Note: the current protocol does not provide a true RTT measurement.
    /// The client periodically sends its own tick counter (`CL_CMD_CTICK`),
    /// and the server maintains a per-connection tick counter (`ltick`).
    /// The difference `ltick - rtick` is a *tick lag* / backlog indicator
    /// (how far behind the client is), which we report as an approximate
    /// latency in milliseconds.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    /// * `target` - Value passed to `show_network_info`.
    pub fn show_network_info(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
        target: &str,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Determine target character (self when omitted)
        let target_cn = if target.is_empty() {
            cn
        } else {
            match resolve_char_target(characters, outbox, cn, target, CharTargetKind::Player) {
                Some(co) => co,
                None => return,
            }
        };

        let target_name = characters[target_cn].get_name().to_owned();
        let player_id = characters[target_cn].player;
        let is_player = (characters[target_cn].flags & CharacterFlags::Player.bits()) != 0;

        if !is_player {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                "Target is not a player character.\n",
            );
            return;
        }

        if player_id <= 0 || player_id >= core::constants::MAXPLAYER as i32 {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                "Character has no active player connection.\n",
            );
            return;
        }

        let player_id = player_id as usize;

        // Get timing counters from the player slot.
        // - `ltick` is server-maintained (increments each server tick)
        // - `rtick` is client-maintained (sent via CL_CMD_CTICK)
        let (ltick, rtick) = (players[player_id].ltick, players[player_id].rtick);

        // `rtick` starts at 0 and only updates when we receive CTICK.
        // Until then, we can't compute a meaningful lag.
        let lag_ms: Option<f64> = if rtick == 0 {
            None
        } else {
            let lag_ticks = ltick.wrapping_sub(rtick);
            Some((f64::from(lag_ticks) * 1000.0) / f64::from(core::constants::TICKS))
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "Name               Lag(ms)\n",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "-------------------------\n",
        );

        let lag_str = match lag_ms {
            Some(ms) => format!("{ms:>7.0}"),
            None => "   n/a".to_owned(),
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!("{:<18} {}\n", target_name, lag_str),
        );
    }

    /// Display basic network timing for all connected player characters.
    ///
    /// This is intended for god/imp usage; it enumerates active player
    /// connections and prints the same columns as `show_network_info`.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    /// * `outbox` - Queue for outgoing player chat and sounds.
    /// * `cn` - Character index used by this function.
    pub fn show_network_info_all(
        characters: &[core::types::Character],
        players: &[crate::server::ServerPlayer],
        outbox: &mut crate::outbox::Outbox,
        cn: usize,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        // Snapshot active player slots first, then resolve character names.
        // We treat a slot as "connected" when it has an open socket and a
        // sane controlled character (`usnr`).
        let connected: Vec<(usize, usize, u32, u32)> = {
            let mut v = Vec::new();
            for player_id in 1..core::constants::MAXPLAYER {
                if players[player_id].sock.is_none() {
                    continue;
                }
                let usnr = players[player_id].usnr;
                if usnr == 0 || !Character::is_sane_character(usnr) {
                    continue;
                }
                v.push((
                    player_id,
                    usnr,
                    players[player_id].ltick,
                    players[player_id].rtick,
                ));
            }
            v
        };

        let rows: Vec<(String, Option<f64>)> = {
            let mut out = Vec::new();
            for (_player_id, usnr, ltick, rtick) in connected.iter().copied() {
                if characters[usnr].used == core::constants::USE_EMPTY {
                    continue;
                }
                if (characters[usnr].flags & CharacterFlags::Player.bits()) == 0 {
                    continue;
                }

                let lag_ms: Option<f64> = if rtick == 0 {
                    None
                } else {
                    let lag_ticks = ltick.wrapping_sub(rtick);
                    Some((f64::from(lag_ticks) * 1000.0) / f64::from(core::constants::TICKS))
                };

                out.push((characters[usnr].get_name().to_owned(), lag_ms));
            }
            out
        };

        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "Name               Lag(ms)\n",
        );
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            "-------------------------\n",
        );

        for (name, lag_ms) in rows {
            let lag_str = match lag_ms {
                Some(ms) => format!("{ms:>7.0}"),
                None => "   n/a".to_owned(),
            };
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("{:<18} {}\n", name, lag_str),
            );
        }
    }

    /// Admin: trigger a weather / ambient effect on one or more players.
    ///
    /// Syntax: `weather <kind> [intensity=128] [duration_secs=60] [target=self]`
    ///
    /// `kind` accepts names from [`core::weather::parse_weather_name`] (e.g.
    /// `rain`, `snow`, `fire`, `fireflies`, `bloodmoon`, `none`). `target`
    /// is `self`, `all`, or a character name. Sets the override flag so the
    /// area-tick driver does not immediately replace the override.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable game state.
    /// * `cn` - Calling character (used for feedback messages).
    /// * `kind_arg` - Raw kind argument from the command line.
    /// * `intensity_arg` - Raw intensity argument (defaults to `128`).
    /// * `duration_arg` - Raw duration in seconds (defaults to `60`; `0` =
    ///   persistent until cleared).
    /// * `target_arg` - Raw target argument (defaults to `self`).
    pub fn weather_cmd(
        gs: &mut GameState,
        cn: usize,
        kind_arg: &str,
        intensity_arg: &str,
        duration_arg: &str,
        target_arg: &str,
    ) {
        if !Character::is_sane_character(cn) {
            return;
        }

        if kind_arg.is_empty() {
            do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                core::types::FontColor::Red,
                "Usage: weather <kind> [intensity=128] [duration_secs=60] [target=self]\n",
            );
            return;
        }

        let kind = match core::weather::parse_weather_name(kind_arg) {
            Some(k) => k,
            None => {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    core::types::FontColor::Red,
                    &format!("Unknown weather kind '{}'.\n", kind_arg),
                );
                return;
            }
        };

        let intensity: u8 = if intensity_arg.is_empty() {
            128
        } else {
            intensity_arg.parse::<i32>().unwrap_or(128).clamp(0, 255) as u8
        };

        let duration_secs: i64 = if duration_arg.is_empty() {
            60
        } else {
            duration_arg.parse::<i64>().unwrap_or(60).max(0)
        };
        // Cap to u16 ticks at 36 TPS (~30 minutes).
        let duration_ticks: u16 =
            (duration_secs.saturating_mul(36)).min(i64::from(u16::MAX)) as u16;

        let target = if target_arg.is_empty() {
            "self"
        } else {
            target_arg
        };
        let flags = core::weather::WeatherFlags::Override.bits();

        let mut targets: Vec<usize> = Vec::new();
        match target {
            "self" => {
                let pid = gs.characters[cn].player as usize;
                if pid != 0 {
                    targets.push(pid);
                }
            }
            "all" => {
                for i in 1..gs.players.len() {
                    if gs.players[i].sock.is_some()
                        && gs.players[i].state == core::constants::ST_NORMAL
                    {
                        targets.push(i);
                    }
                }
            }
            other => {
                let Some(co) = resolve_char_target(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    other,
                    CharTargetKind::Player,
                ) else {
                    return;
                };
                let pid = gs.characters[co].player as usize;
                if pid != 0 {
                    targets.push(pid);
                } else {
                    do_character_log(
                        &gs.characters,
                        &mut gs.outbox,
                        cn,
                        core::types::FontColor::Red,
                        &format!("Target '{}' has no player connection.\n", other),
                    );
                    return;
                }
            }
        }

        for pid in &targets {
            crate::state::weather::send_weather(
                gs,
                *pid,
                kind as u8,
                intensity,
                duration_ticks,
                [0; 4],
                flags,
            );
        }

        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            core::types::FontColor::Green,
            &format!(
                "Weather '{}' (intensity={}, {} ticks) sent to {} player(s).\n",
                kind_arg,
                intensity,
                duration_ticks,
                targets.len()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::God;
    use crate::test_helpers::{add_test_player, with_test_gs};

    #[test]
    fn goto_cardinal_north_clamps_to_one() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 90;
            gs.characters[cn].y = 110;

            let target = God::goto_cardinal_length(&gs.characters, &mut gs.outbox, cn, "n", "100");
            assert_eq!(target, Some((1, 110)));
        });
    }

    #[test]
    fn goto_cardinal_south_clamps_to_map_max() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 90;
            gs.characters[cn].y = 110;

            let target =
                God::goto_cardinal_length(&gs.characters, &mut gs.outbox, cn, "s", "2147483647");
            assert_eq!(
                target,
                Some(((core::constants::SERVER_MAPX - 2) as usize, 110))
            );
        });
    }

    #[test]
    fn goto_cardinal_east_clamps_to_map_max() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 90;
            gs.characters[cn].y = 110;

            let target =
                God::goto_cardinal_length(&gs.characters, &mut gs.outbox, cn, "e", "2147483647");
            assert_eq!(
                target,
                Some((90, (core::constants::SERVER_MAPY - 2) as usize))
            );
        });
    }

    #[test]
    fn goto_cardinal_west_clamps_to_one() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 90;
            gs.characters[cn].y = 110;

            let target =
                God::goto_cardinal_length(&gs.characters, &mut gs.outbox, cn, "w", "2147483647");
            assert_eq!(target, Some((90, 1)));
        });
    }

    #[test]
    fn transfer_char_does_not_panic_near_map_edge() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 2;
            gs.characters[cn].y = 100;

            let _ = God::transfer_char(gs, cn, 1, 100);
        });
    }

    /// Regression test: `character_templates` loaded from a world snapshot
    /// carry stale/garbage `future3` values (never zeroed, previously
    /// harmless unused padding). A freshly created character must not
    /// inherit that garbage as a bogus Seyan'Du rune-swap cooldown or
    /// phantom pentagram/quest progress.
    #[test]
    fn create_char_zeroes_template_future3_garbage() {
        with_test_gs(|gs| {
            let template_id = 900;
            gs.character_templates[template_id] = core::types::Character::default();
            gs.character_templates[template_id].used = core::constants::USE_ACTIVE;
            gs.character_templates[template_id].future3 = [
                83_886_080,
                67_108_864,
                50_331_648,
                2_113_929_216,
                2_113_932_801,
                2_113_932_801,
                318_770_689,
                318_767_104,
                67_108_864,
                16_777_216,
                16_777_216,
                0,
            ];

            let cn = God::create_char(
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &gs.character_templates,
                template_id,
                false,
            )
            .expect("create_char") as usize;

            assert_eq!(gs.characters[cn].future3, [0; 12]);
        });
    }

    /// Sets up a companion character at `cc` owned by `owner`, filling in both
    /// the `CHD_COMPANION`/`CHD_COMPANION2` slot on the owner and the
    /// back-reference (`data[63]`) on the companion.
    fn make_companion(gs: &mut super::GameState, owner: usize, cc: usize, slot: usize) {
        use core::constants::{CT_COMPANION, USE_ACTIVE};

        let (owner_x, owner_y) = (gs.characters[owner].x, gs.characters[owner].y);
        let ch = &mut gs.characters[cc];
        *ch = core::types::Character::default();
        ch.used = USE_ACTIVE;
        ch.temp = CT_COMPANION as u16;
        ch.x = owner_x;
        ch.y = owner_y;
        ch.data[63] = owner as i32;

        gs.characters[owner].data[slot] = cc as i32;
    }

    #[test]
    fn transfer_char_brings_both_ghost_companions_along() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;

            make_companion(gs, cn, 2, core::constants::CHD_COMPANION);
            make_companion(gs, cn, 3, core::constants::CHD_COMPANION2);

            assert!(God::transfer_char(gs, cn, 50, 60));

            let (owner_x, owner_y) = (
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );

            for &cc in &[2usize, 3usize] {
                let (cc_x, cc_y) = (
                    i32::from(gs.characters[cc].x),
                    i32::from(gs.characters[cc].y),
                );
                assert!(
                    (cc_x - owner_x).abs() <= 3 && (cc_y - owner_y).abs() <= 3,
                    "companion {} at ({}, {}) not near owner at ({}, {})",
                    cc,
                    cc_x,
                    cc_y,
                    owner_x,
                    owner_y
                );
            }
        });
    }

    #[test]
    fn transfer_char_does_not_move_companion_when_transferring_the_companion_itself() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;

            make_companion(gs, cn, 2, core::constants::CHD_COMPANION);

            // Transferring the companion directly must not recurse back into
            // moving the owner (companions never own companions).
            assert!(God::transfer_char(gs, 2, 200, 200));
            assert_ne!(
                (gs.characters[cn].x, gs.characters[cn].y),
                (gs.characters[2].x, gs.characters[2].y)
            );
        });
    }
}
