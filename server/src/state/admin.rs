use crate::state::commerce::do_depot_cost;
use crate::state::communication::resolve_char_target;
use crate::state::logging::do_character_log;
use core::{
    constants::CharacterFlags, server_commands::ServerCommandType,
    string_operations::c_string_to_str, types::FontColor,
};

use crate::{
    game_state::GameState, god::God, helpers, network_manager, state::communication::CharTargetKind,
};

impl GameState {
    /// Port of `do_look_depot(int cn, int co)` from `svr_do.cpp`
    ///
    /// Displays the depot (bank storage) interface to a character.
    /// This sends binary packets to the client showing:
    /// - Character stats and sprite
    /// - Depot storage slots (62 slots)
    /// - Storage costs for each item
    /// - Cost for depositing carried item (if any)
    ///
    /// The display uses a special flag (0x8000) in the character ID to indicate depot view.
    ///
    /// # Arguments
    /// * `cn` - Character viewing the depot
    /// * `co` - Target character (must be same as cn)
    pub(crate) fn do_look_depot(&mut self, cn: usize, co: usize) {
        // Validate parameters
        if co == 0 || co >= core::constants::MAXCHARS {
            return;
        }

        // Can only view own depot
        if cn != co {
            return;
        }

        // Check if in a bank or is god
        let char_x = self.characters[cn].x;
        let char_y = self.characters[cn].y;
        let is_god = self.characters[cn].flags & CharacterFlags::God.bits() != 0;
        let player_id = self.characters[cn].player;

        if player_id == 0 {
            return;
        }

        if !is_god {
            let map_idx = char_x as usize + char_y as usize * core::constants::SERVER_MAPX as usize;
            let in_bank = self.map[map_idx].flags & u64::from(core::constants::MF_BANK) != 0;

            if !in_bank {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "You cannot access your depot outside a bank.\n",
                );
                return;
            }
        }

        let mut buf = [0u8; 16];

        // Send SV_LOOK1 packet - all equipment slots obscured (sprite 35)
        buf[0] = ServerCommandType::Look1 as u8;
        for i in 0..7 {
            let offset = 1 + i * 2;
            buf[offset] = 35;
            buf[offset + 1] = 0;
        }
        buf[15] = 0;

        network_manager::xsend(self, player_id as usize, &buf, 16);

        // Send SV_LOOK2 packet
        buf[0] = ServerCommandType::Look2 as u8;

        let sprite = self.characters[co].sprite;
        let points_tot = self.characters[co].points_tot;
        let hp5 = self.characters[co].hp[5];

        buf[1] = 35;
        buf[2] = 0;
        buf[13] = 35;
        buf[14] = 0;

        buf[3] = (sprite & 0xFF) as u8;
        buf[4] = (sprite >> 8) as u8;

        let points_bytes = points_tot.to_le_bytes();
        buf[5..9].copy_from_slice(&points_bytes);

        let hp_bytes = u32::from(hp5).to_le_bytes();
        buf[9..13].copy_from_slice(&hp_bytes);

        network_manager::xsend(self, player_id as usize, &buf, 16);

        // Send SV_LOOK3 packet
        buf[0] = ServerCommandType::Look3 as u8;

        let end5 = self.characters[co].end[5];
        let a_hp = self.characters[co].a_hp;
        let a_end = self.characters[co].a_end;
        let mana5 = self.characters[co].mana[5];
        let a_mana = self.characters[co].a_mana;
        let co_id = helpers::char_id(&self.characters[co]);

        buf[1] = (end5 & 0xFF) as u8;
        buf[2] = (end5 >> 8) as u8;

        let ahp_display = ((a_hp + 500) / 1000) as u16;
        buf[3] = (ahp_display & 0xFF) as u8;
        buf[4] = (ahp_display >> 8) as u8;

        let aend_display = ((a_end + 500) / 1000) as u16;
        buf[5] = (aend_display & 0xFF) as u8;
        buf[6] = (aend_display >> 8) as u8;

        // Special flag: co | 0x8000 indicates depot view
        let co_with_flag = (co as u16) | 0x8000;
        buf[7] = (co_with_flag & 0xFF) as u8;
        buf[8] = (co_with_flag >> 8) as u8;

        let co_id_u16 = co_id as u16;
        buf[9] = (co_id_u16 & 0xFF) as u8;
        buf[10] = (co_id_u16 >> 8) as u8;

        buf[11] = (mana5 & 0xFF) as u8;
        buf[12] = (mana5 >> 8) as u8;

        let amana_display = ((a_mana + 500) / 1000) as u16;
        buf[13] = (amana_display & 0xFF) as u8;
        buf[14] = (amana_display >> 8) as u8;

        network_manager::xsend(self, player_id as usize, &buf, 16);

        // Send SV_LOOK4 packet
        buf[0] = ServerCommandType::Look4 as u8;

        // All equipment slots obscured
        buf[1] = 35;
        buf[2] = 0;
        buf[3] = 35;
        buf[4] = 0;
        buf[10] = 35;
        buf[11] = 0;
        buf[12] = 35;
        buf[13] = 0;
        buf[14] = 35;
        buf[15] = 0;

        // Show depot interface (flag = 1)
        buf[5] = 1;

        // Show cost for depositing carried item (if valid)
        let citem = self.characters[cn].citem;
        let deposit_cost = if citem > 0 && citem < core::constants::MAXITEM as u32 {
            let item_cost = do_depot_cost(&mut self.items, citem as usize);
            (core::constants::TICKS * item_cost) as u32
        } else {
            0
        };

        let cost_bytes = deposit_cost.to_le_bytes();
        buf[6..10].copy_from_slice(&cost_bytes);

        network_manager::xsend(self, player_id as usize, &buf, 16);

        // Send SV_LOOK5 packet (character name)
        buf[0] = ServerCommandType::Look5 as u8;

        let mut co_name = [0u8; 15];
        co_name.copy_from_slice(&self.characters[co].name[0..15]);

        buf[1..16].copy_from_slice(&co_name);

        network_manager::xsend(self, player_id as usize, &buf, 16);

        // Stack sizes must arrive before the final Look6, which commits the window.
        let stacks: Vec<(usize, u32)> = (0..62)
            .map(|m| (m, self.characters[co].depot[m] as usize))
            .filter(|&(_, idx)| core::types::Item::is_sane_item(idx))
            .map(|(m, idx)| (m, self.items[idx].stack_count()))
            .filter(|&(_, count)| count > 1)
            .collect();
        for (m, count) in stacks {
            let pkt = core::server_commands::encode_item_count(
                core::server_commands::ItemCountArea::Look,
                m as u8,
                count,
            );
            network_manager::xsend(self, player_id as usize, &pkt, pkt.len());
        }

        // Send SV_LOOK6 packets for all 62 depot slots in pairs
        for n in (0..62).step_by(2) {
            buf[0] = ServerCommandType::Look6 as u8;
            buf[1] = n as u8;

            for m in n..std::cmp::min(62, n + 2) {
                let item_idx = self.characters[co].depot[m];
                let (sprite, cost) = if item_idx != 0 {
                    let spr = self.items[item_idx as usize].sprite[0];
                    let item_cost = do_depot_cost(&mut self.items, item_idx as usize);
                    let total_cost = (core::constants::TICKS * item_cost) as u32;
                    (spr, total_cost)
                } else {
                    (0, 0)
                };

                let offset = 2 + (m - n) * 6;
                buf[offset] = (sprite & 0xFF) as u8;
                buf[offset + 1] = (sprite >> 8) as u8;

                let cost_bytes = cost.to_le_bytes();
                buf[offset + 2..offset + 6].copy_from_slice(&cost_bytes);
            }

            network_manager::xsend(self, player_id as usize, &buf, 16);
        }
    }

    /// Port of `do_steal_player(int cn, char* cv, char* ci)` from `svr_do.cpp`
    ///
    /// Debug/admin command to steal an item from a player.
    /// Searches through the target's inventory, depot, and worn equipment for the specified item.
    /// If found, transfers the item to the admin character using god_give_char.
    ///
    /// # Arguments
    /// * `cn` - Character issuing the command (admin/god)
    /// * `cv` - Character id or partial player name to steal from
    /// * `ci` - Item ID string to steal
    ///
    /// # Returns
    /// * `true` - Item was successfully stolen
    /// * `false` - Item not found or transfer failed
    pub fn do_steal_player(&mut self, cn: usize, cv: &str, ci: &str) -> bool {
        let Some(co) = resolve_char_target(
            &self.characters,
            &mut self.outbox,
            cn,
            cv,
            CharTargetKind::Player,
        ) else {
            return false;
        };

        // Parse item ID from string
        let item_id = match ci.trim().parse::<u32>() {
            Ok(id) => id,
            Err(_) => return false,
        };

        // Validate character ID
        if co == 0 || co >= core::constants::MAXCHARS {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                &format!("Bad character: {}!\n", cv),
            );
            return false;
        }

        if item_id == 0 {
            return false;
        }

        // Search through inventory (40 slots)
        let mut found_location: Option<(usize, &str)> = None;

        for n in 0..40 {
            if self.characters[co].item[n] == item_id {
                found_location = Some((n, "inventory"));
                break;
            }
        }

        // Search through depot (62 slots) if not found in inventory
        if found_location.is_none() {
            for n in 0..62 {
                if self.characters[co].depot[n] == item_id {
                    found_location = Some((n, "depot"));
                    break;
                }
            }
        }

        // Search through worn equipment (20 slots) if not found elsewhere
        if found_location.is_none() {
            for n in 0..20 {
                if self.characters[co].worn[n] == item_id {
                    found_location = Some((n, "worn"));
                    break;
                }
            }
        }

        if let Some((slot_index, location)) = found_location {
            // Try to give the item to the admin character
            if God::give_character_item(self, cn, item_id as usize) {
                // Remove item from target's slot
                match location {
                    "inventory" => self.characters[co].item[slot_index] = 0,
                    "depot" => self.characters[co].depot[slot_index] = 0,
                    "worn" => self.characters[co].worn[slot_index] = 0,
                    _ => {}
                }

                // Get item reference and character name for logging
                let item_reference =
                    c_string_to_str(&self.items[item_id as usize].reference).to_owned();
                let co_name = self.characters[co].get_name().to_owned();

                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Yellow,
                    &format!("You stole {} from {}.\n", item_reference, co_name),
                );
                true
            } else {
                // Inventory full
                let item_reference =
                    c_string_to_str(&self.items[item_id as usize].reference).to_owned();

                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    &format!(
                        "You cannot take the {} because your inventory is full.\n",
                        item_reference
                    ),
                );
                false
            }
        } else {
            // Item not found
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "Item not found.\n",
            );
            false
        }
    }
}
/// Port of `do_look_player_depot(int cn, char* cv)` from `svr_do.cpp`
///
/// Debug/admin command to view another player's depot contents.
/// Lists all items in the target character's depot with item IDs and names.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character issuing the command (admin/god)
/// * `co` - Character index to look up
pub(crate) fn do_look_player_depot(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    // Validate character ID
    if co == 0 || co >= core::constants::MAXCHARS {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("Bad character: {}!\n", co),
        );
        return;
    }

    let co_name = characters[co].get_name().to_owned();
    let mut depot_items = Vec::new();

    for m in 0..62 {
        let item_idx = characters[co].depot[m];
        if item_idx != 0 {
            let item_name = items[item_idx as usize].get_name().to_owned();
            depot_items.push((item_idx, item_name));
        }
    }

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Depot contents for : {}\n", co_name),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        "-----------------------------------\n",
    );

    for (item_idx, item_name) in &depot_items {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Yellow,
            &format!("{:6}: {}\n", item_idx, item_name),
        );
    }

    do_character_log(characters, outbox, cn, FontColor::Yellow, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Total : {} items.\n", depot_items.len()),
    );
}

/// Port of `do_look_player_inventory(int cn, char* cv)` from `svr_do.cpp`
///
/// Debug/admin command to view another player's inventory contents.
/// Lists all items in the target character's inventory (40 slots) with item IDs and names.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character issuing the command (admin/god)
/// * `co` - Character index to look up
pub fn do_look_player_inventory(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    // Validate character ID
    if co == 0 || co >= core::constants::MAXCHARS {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("Bad character: {}!\n", co),
        );
        return;
    }

    let co_name = characters[co].get_name().to_owned();
    let mut inventory_items = Vec::new();

    for n in 0..40 {
        let item_idx = characters[co].item[n];
        if item_idx != 0 {
            let item_name = items[item_idx as usize].get_name().to_owned();
            inventory_items.push((item_idx, item_name));
        }
    }

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Inventory contents for : {}\n", co_name),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        "-----------------------------------\n",
    );

    for (item_idx, item_name) in &inventory_items {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Yellow,
            &format!("{:6}: {}\n", item_idx, item_name),
        );
    }

    do_character_log(characters, outbox, cn, FontColor::Yellow, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Total : {} items.\n", inventory_items.len()),
    );
}

/// Port of `do_look_player_equipment(int cn, char* cv)` from `svr_do.cpp`
///
/// Debug/admin command to view another player's equipment.
/// Lists all items in the target character's worn equipment (20 slots) with item IDs and names.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character issuing the command (admin/god)
/// * `co` - Character index to look up
pub(crate) fn do_look_player_equipment(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    // Validate character ID
    if co == 0 || co >= core::constants::MAXCHARS {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("Bad character: {}!\n", co),
        );
        return;
    }

    let co_name = characters[co].get_name().to_owned();
    let mut equipment_items = Vec::new();

    for n in 0..20 {
        let item_idx = characters[co].worn[n];
        if item_idx != 0 {
            let item_name = items[item_idx as usize].get_name().to_owned();
            equipment_items.push((item_idx, item_name));
        }
    }

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Equipment for : {}\n", co_name),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        "-----------------------------------\n",
    );

    for (item_idx, item_name) in &equipment_items {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Yellow,
            &format!("{:6}: {}\n", item_idx, item_name),
        );
    }

    do_character_log(characters, outbox, cn, FontColor::Yellow, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("Total : {} items.\n", equipment_items.len()),
    );
}
