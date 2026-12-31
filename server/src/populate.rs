use core::{
    constants::{
        AT_AGIL, AT_BRAVE, AT_INT, AT_STREN, AT_WILL, DX_DOWN, MAXCHARS, MAXEFFECT, MAXITEM,
        MAXTCHARS, MAXTITEM, MF_INDOORS, MF_MOVEBLOCK, MF_SIGHTBLOCK, SERVER_MAPX, SERVER_MAPY,
        TICKS, USE_ACTIVE, USE_EMPTY,
    },
    skills,
    world_action_store::WorldActionKind,
};

use {core::constants::CharacterFlags, core::constants::ItemFlags};

use crate::{
    driver::use_item, effect::EffectManager, game_state::GameState, god::God, helpers, player,
    points,
};

/// Result summary returned after a world admin action executes.
pub struct WorldActionOutcome {
    /// Human-readable completion detail.
    pub message: String,
}

/// Execute a world admin action against the live game state.
///
/// # Arguments
///
/// * `gs`     - Mutable game state.
/// * `action` - Action requested by an authenticated admin.
///
/// # Returns
///
/// * `Ok(outcome)` when the action completed.
/// * `Err(message)` when the action is invalid or failed before completion.
pub fn execute_world_action(
    gs: &mut GameState,
    action: &WorldActionKind,
) -> Result<WorldActionOutcome, String> {
    let message = match action {
        WorldActionKind::PopulateMissing => {
            populate(gs);
            "populate completed".to_owned()
        }
        WorldActionKind::WipeRuntime => {
            pop_wipe(gs);
            "runtime world state wiped".to_owned()
        }
        WorldActionKind::RebuildLights => {
            init_lights(gs);
            "map lighting rebuilt".to_owned()
        }
        WorldActionKind::SyncPlayerSkills => {
            pop_skill(gs);
            "player skills synchronized".to_owned()
        }
        WorldActionKind::PlaceMapItemFromTemplate { x, y, template_id } => {
            place_map_item_from_template(gs, *x, *y, *template_id)?
        }
        WorldActionKind::ClearMapItem { x, y } => clear_map_item(gs, *x, *y)?,
        WorldActionKind::ResetChar { template_id } => {
            if !(1..MAXTCHARS).contains(template_id) {
                return Err(format!("character template {} out of range", template_id));
            }
            reset_char(gs, *template_id);
            format!("character template {} reset", template_id)
        }
        WorldActionKind::ResetItem { template_id } => {
            if !(2..MAXTITEM).contains(template_id) {
                return Err(format!("item template {} out of range", template_id));
            }
            reset_item(gs, *template_id);
            format!("item template {} reset", template_id)
        }
        WorldActionKind::ResetAll => {
            pop_reset_all(gs);
            "all templates reset".to_owned()
        }
        WorldActionKind::Shutdown { .. }
        | WorldActionKind::Restart { .. }
        | WorldActionKind::CancelShutdown
        | WorldActionKind::Announce { .. } => {
            return Err(format!(
                "{} is handled by the shutdown module",
                action.name()
            ));
        }
    };

    Ok(WorldActionOutcome { message })
}

/// Place one map item by cloning a template into a free runtime item slot.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `x` - Tile X coordinate.
/// * `y` - Tile Y coordinate.
/// * `template_id` - Item template id to instantiate.
///
/// # Returns
///
/// * `Ok(message)` when the item is created and placed successfully.
/// * `Err(message)` when validation, allocation, or placement fails.
fn place_map_item_from_template(
    gs: &mut GameState,
    x: usize,
    y: usize,
    template_id: usize,
) -> Result<String, String> {
    if x >= SERVER_MAPX as usize || y >= SERVER_MAPY as usize {
        return Err(format!("map coordinates ({x},{y}) out of range"));
    }

    if !(1..MAXTITEM).contains(&template_id) {
        return Err(format!("item template {} out of range", template_id));
    }
    if gs.item_templates[template_id].used == USE_EMPTY {
        return Err(format!("item template {} is unused", template_id));
    }

    let map_index = x + y * SERVER_MAPX as usize;
    let tile = gs.map[map_index];
    let replaced_item_id = if tile.it != 0 { Some(tile.it) } else { None };
    if tile.ch != 0 || tile.to_ch != 0 {
        return Err(format!("tile ({x},{y}) is occupied by a character"));
    }
    if (tile.flags & u64::from(MF_MOVEBLOCK | core::constants::MF_DEATHTRAP)) != 0 {
        return Err(format!("tile ({x},{y}) blocks item placement"));
    }
    if tile.fsprite != 0 {
        return Err(format!("tile ({x},{y}) has a foreground sprite"));
    }

    // Placing over an existing item replaces it rather than erroring.
    if replaced_item_id.is_some() {
        free_map_item(gs, x, y);
    }

    let Some(item_id) = God::create_item(gs, template_id) else {
        return Err("no free runtime item slots available".to_owned());
    };

    if !God::drop_item(gs, item_id, x, y) {
        gs.items[item_id] = core::types::Item::default();
        return Err(format!(
            "failed to place allocated item {} at ({x},{y})",
            item_id
        ));
    }

    Ok(match replaced_item_id {
        Some(old_id) => format!(
            "replaced item {} with template {} at ({}, {}) as item {}",
            old_id, template_id, x, y, item_id
        ),
        None => format!(
            "placed template {} at ({}, {}) as item {}",
            template_id, x, y, item_id
        ),
    })
}

/// Free the runtime item slot referenced by a tile's map item, if any.
///
/// No-op when the tile has no item. Also clears the tile's `it` field and
/// removes lights sourced from the freed item.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `x` - Tile X coordinate.
/// * `y` - Tile Y coordinate.
fn free_map_item(gs: &mut GameState, x: usize, y: usize) {
    let map_index = x + y * SERVER_MAPX as usize;
    let item_id = gs.map[map_index].it as usize;
    if item_id == 0 || item_id >= gs.items.len() {
        return;
    }
    gs.remove_lights(x as i32, y as i32);
    gs.map[map_index].it = 0;
    gs.items[item_id] = core::types::Item::default();
}

/// Clear one map item and free its runtime item slot.
///
/// # Arguments
///
/// * `gs` - Mutable game state.
/// * `x` - Tile X coordinate.
/// * `y` - Tile Y coordinate.
///
/// # Returns
///
/// * `Ok(message)` when the map item is cleared successfully.
/// * `Err(message)` when coordinates are invalid or no item is present.
fn clear_map_item(gs: &mut GameState, x: usize, y: usize) -> Result<String, String> {
    if x >= SERVER_MAPX as usize || y >= SERVER_MAPY as usize {
        return Err(format!("map coordinates ({x},{y}) out of range"));
    }

    let map_index = x + y * SERVER_MAPX as usize;
    let item_id = gs.map[map_index].it as usize;
    if item_id == 0 {
        return Err(format!("tile ({x},{y}) has no item"));
    }
    if item_id >= gs.items.len() {
        return Err(format!(
            "tile ({x},{y}) references out-of-range item {}",
            item_id
        ));
    }

    free_map_item(gs, x, y);

    Ok(format!("cleared item {} from ({}, {})", item_id, x, y))
}

/// Port of `init_lights` from `populate.cpp`
/// Initialize lighting on the map
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn init_lights(gs: &mut GameState) {
    let mut cnt1 = 0;
    let mut cnt2 = 0;

    // First pass: clear all light and dlight values
    for y in 0..SERVER_MAPY as usize {
        for x in 0..SERVER_MAPX as usize {
            let m = x + y * SERVER_MAPX as usize;
            gs.map[m].light = 0;
            gs.map[m].dlight = 0;
        }
    }

    // Second pass: compute dlight for indoor tiles, then add lights from items
    for y in 0..SERVER_MAPY as usize {
        for x in 0..SERVER_MAPX as usize {
            let m = x + y * SERVER_MAPX as usize;

            // Compute daylight for indoor tiles first
            let is_indoors = gs.map[m].flags & u64::from(MF_INDOORS) != 0;

            if is_indoors {
                gs.compute_dlight(x as i32, y as i32);
                cnt2 += 1;
            }

            // Then add light from items
            let in_id = gs.map[m].it;

            if in_id == 0 {
                continue;
            }

            let active = gs.items[in_id as usize].active;
            let light_active = gs.items[in_id as usize].light[1];
            let light_inactive = gs.items[in_id as usize].light[0];

            if active != 0 {
                if light_active != 0 {
                    gs.do_add_light(x as i32, y as i32, i32::from(light_active));
                    cnt1 += 1;
                }
            } else {
                if light_inactive != 0 {
                    gs.do_add_light(x as i32, y as i32, i32::from(light_inactive));
                    cnt1 += 1;
                }
            }
        }
    }

    log::info!("Initialized lights: {} items, {} indoor tiles", cnt1, cnt2);
}

/// Create an item for a character using an explicit game-state borrow.
///
/// # Arguments
/// * `gs` - Mutable game state.
/// * `temp` - Item template id.
/// * `cn` - Character receiving or influencing the item roll.
///
/// # Returns
///
/// * Value returned by `pop_create_item`.
pub fn pop_create_item(gs: &mut GameState, temp: usize, cn: usize) -> usize {
    let mut in_id = 0;
    let alignment = gs.characters[cn].alignment;

    // First check: Gorn uniques (1/150 chance)
    if in_id == 0 && alignment < 0 && helpers::random_mod(150) == 0 {
        in_id = match temp {
            27 => God::create_item(gs, 542),  // bronze dagger
            28 => God::create_item(gs, 543),  // steel dagger
            29 => God::create_item(gs, 544),  // gold dagger
            30 => God::create_item(gs, 545),  // crystal dagger
            523 => God::create_item(gs, 546), // titan dagger
            31 => God::create_item(gs, 547),  // bronze sword
            32 => God::create_item(gs, 548),  // steel sword
            33 => God::create_item(gs, 549),  // gold sword
            34 => God::create_item(gs, 550),  // crystal sword
            524 => God::create_item(gs, 551), // titan sword
            35 => God::create_item(gs, 552),  // bronze two
            36 => God::create_item(gs, 553),  // steel two
            37 => God::create_item(gs, 554),  // gold two
            38 => God::create_item(gs, 555),  // crystal two
            125 => God::create_item(gs, 556), // titan two
            _ => None,
        }
        .unwrap_or(0);
    }

    // Second check: Kwai uniques (1/150 chance)
    if in_id == 0 && alignment < 0 && helpers::random_mod(150) == 0 {
        in_id = match temp {
            27 => God::create_item(gs, 527),  // bronze dagger
            28 => God::create_item(gs, 528),  // steel dagger
            29 => God::create_item(gs, 529),  // gold dagger
            30 => God::create_item(gs, 530),  // crystal dagger
            523 => God::create_item(gs, 531), // titan dagger
            31 => God::create_item(gs, 532),  // bronze sword
            32 => God::create_item(gs, 533),  // steel sword
            33 => God::create_item(gs, 534),  // gold sword
            34 => God::create_item(gs, 535),  // crystal sword
            524 => God::create_item(gs, 536), // titan sword
            35 => God::create_item(gs, 537),  // bronze two
            36 => God::create_item(gs, 538),  // steel two
            37 => God::create_item(gs, 539),  // gold two
            38 => God::create_item(gs, 540),  // crystal two
            125 => God::create_item(gs, 541), // titan two
            _ => None,
        }
        .unwrap_or(0);
    }

    // Third check: Purple One uniques (1/150 chance)
    if in_id == 0 && alignment < 0 && helpers::random_mod(150) == 0 {
        in_id = match temp {
            27 => God::create_item(gs, 572),  // bronze dagger
            28 => God::create_item(gs, 573),  // steel dagger
            29 => God::create_item(gs, 574),  // gold dagger
            30 => God::create_item(gs, 575),  // crystal dagger
            523 => God::create_item(gs, 576), // titan dagger
            31 => God::create_item(gs, 577),  // bronze sword
            32 => God::create_item(gs, 578),  // steel sword
            33 => God::create_item(gs, 579),  // gold sword
            34 => God::create_item(gs, 580),  // crystal sword
            524 => God::create_item(gs, 581), // titan sword
            35 => God::create_item(gs, 582),  // bronze two
            36 => God::create_item(gs, 583),  // steel two
            37 => God::create_item(gs, 584),  // gold two
            38 => God::create_item(gs, 585),  // crystal two
            125 => God::create_item(gs, 586), // titan two
            _ => None,
        }
        .unwrap_or(0);
    }

    // Fourth check: Skua uniques (1/150 chance)
    if in_id == 0 && alignment < 0 && helpers::random_mod(150) == 0 {
        in_id = match temp {
            27 => God::create_item(gs, 280),  // bronze dagger
            28 => God::create_item(gs, 281),  // steel dagger
            29 => God::create_item(gs, 282),  // gold dagger
            30 => God::create_item(gs, 283),  // crystal dagger
            523 => God::create_item(gs, 525), // titan dagger
            31 => God::create_item(gs, 284),  // bronze sword
            32 => God::create_item(gs, 285),  // steel sword
            33 => God::create_item(gs, 286),  // gold sword
            34 => God::create_item(gs, 287),  // crystal sword
            524 => God::create_item(gs, 526), // titan sword
            35 => God::create_item(gs, 288),  // bronze two
            36 => God::create_item(gs, 289),  // steel two
            37 => God::create_item(gs, 290),  // gold two
            38 => God::create_item(gs, 291),  // crystal two
            125 => God::create_item(gs, 292), // titan two
            _ => None,
        }
        .unwrap_or(0);
    }

    // Default: create item from template
    if in_id == 0 {
        in_id = God::create_item(gs, temp).unwrap_or(0);

        // Apply item damage for regular items
        if in_id != 0 {
            let max_damage = gs.items[in_id].max_damage;
            if max_damage > 0 {
                // 50% chance to age the item first
                if helpers::random_mod(2) == 0 {
                    gs.items[in_id].current_damage = max_damage + 1;
                    use_item::item_age(gs, in_id);
                }
                // Set random damage
                gs.items[in_id].current_damage = helpers::random_mod(max_damage);
            }
        }
    } else {
        let char_name = gs.characters[cn].get_name().to_owned();
        let item_name = gs.items[in_id].get_name().to_owned();
        log::info!("{} got unique item {}.", char_name, item_name);
    }

    in_id
}

/// Port of `pop_create_bonus` from `populate.c`
/// Creates bonus items based on character rank (points_tot)
/// Create a bonus item using an explicit game-state borrow.
///
/// # Arguments
/// * `gs` - Mutable game state.
/// * `cn` - Character receiving the bonus.
/// * `_chance` - Legacy chance parameter retained for parity.
///
/// # Returns
///
/// * Value returned by `pop_create_bonus`.
pub fn pop_create_bonus(gs: &mut GameState, cn: usize, _chance: i32) -> i32 {
    let points_tot = gs.characters[cn].points_tot;

    let template = if points_tot > 20000000 {
        // Very high rank items
        const GOOD_ITEMS: [usize; 2] = [273, 274];
        const GREAT_ITEMS: [usize; 32] = [
            273, 274, 693, 273, 274, 694, 273, 274, 695, 273, 274, 696, 273, 274, 697, 273, 274,
            698, 361, 360, 487, 361, 360, 488, 361, 360, 489, 337, 361, 292, 525, 526,
        ];

        if helpers::random_mod(5) != 0 {
            GOOD_ITEMS[helpers::random_mod_usize(GOOD_ITEMS.len())]
        } else {
            GREAT_ITEMS[helpers::random_mod_usize(GREAT_ITEMS.len())]
        }
    } else if points_tot > 1500000 {
        // High rank items
        const GOOD_ITEMS: [usize; 2] = [273, 274];
        const GREAT_ITEMS: [usize; 31] = [
            273, 274, 699, 273, 274, 700, 273, 274, 701, 273, 274, 702, 273, 274, 703, 273, 274,
            704, 361, 360, 347, 361, 360, 344, 361, 360, 341, 337, 283, 287, 291,
        ];

        if helpers::random_mod(5) != 0 {
            GOOD_ITEMS[helpers::random_mod_usize(GOOD_ITEMS.len())]
        } else {
            GREAT_ITEMS[helpers::random_mod_usize(GREAT_ITEMS.len())]
        }
    } else if points_tot > 125000 {
        // Medium rank items
        const GOOD_ITEMS: [usize; 2] = [101, 102];
        const GREAT_ITEMS: [usize; 29] = [
            101, 102, 705, 101, 102, 706, 101, 102, 707, 101, 102, 708, 101, 102, 709, 101, 102,
            710, 360, 338, 361, 340, 361, 343, 361, 346, 282, 286, 290,
        ];

        if helpers::random_mod(5) != 0 {
            GOOD_ITEMS[helpers::random_mod_usize(GOOD_ITEMS.len())]
        } else {
            GREAT_ITEMS[helpers::random_mod_usize(GREAT_ITEMS.len())]
        }
    } else if points_tot > 11250 {
        // Low rank items
        const GOOD_ITEMS: [usize; 3] = [18, 46, 100];
        const GREAT_ITEMS: [usize; 29] = [
            18, 46, 711, 18, 46, 712, 18, 46, 713, 18, 46, 714, 18, 46, 715, 18, 46, 716, 360, 338,
            361, 339, 361, 342, 361, 345, 281, 285, 289,
        ];

        if helpers::random_mod(5) != 0 {
            GOOD_ITEMS[helpers::random_mod_usize(GOOD_ITEMS.len())]
        } else {
            GREAT_ITEMS[helpers::random_mod_usize(GREAT_ITEMS.len())]
        }
    } else {
        // Lowest rank items
        const GOOD_ITEMS: [usize; 3] = [18, 46, 100];
        const GREAT_ITEMS: [usize; 15] = [
            18, 46, 361, 348, 18, 46, 351, 18, 46, 354, 361, 338, 280, 284, 288,
        ];

        if helpers::random_mod(5) != 0 {
            GOOD_ITEMS[helpers::random_mod_usize(GOOD_ITEMS.len())]
        } else {
            GREAT_ITEMS[helpers::random_mod_usize(GREAT_ITEMS.len())]
        }
    };

    let in_id = God::create_item(gs, template);

    if let Some(in_id) = in_id {
        let char_name = gs.characters[cn].get_name().to_owned();
        let item_name = gs.items[in_id].get_name().to_owned();
        log::info!("{} got {} (template={})", char_name, item_name, template);
        in_id as i32
    } else {
        0
    }
}

/// Port of `pop_create_bonus_belt` from `populate.cpp`
/// Creates special rainbow belts with random skills
/// Create a randomized rainbow belt using an explicit game-state borrow.
///
/// # Arguments
/// * `gs` - Mutable game state.
/// * `cn` - Character receiving the belt.
///
/// # Returns
///
/// * Value returned by `pop_create_bonus_belt`.
pub fn pop_create_bonus_belt(gs: &mut GameState, cn: usize) -> i32 {
    let points_tot = gs.characters[cn].points_tot;

    // Calculate rank (from points2rank - needs to be implemented elsewhere)
    let rank = if points_tot < 1000 {
        0
    } else {
        (f64::from(points_tot).ln() / 10.0) as i32
    };

    if rank == 0 {
        return 0;
    }

    let in_id = God::create_item(gs, 1106); // Rainbow belt template
    if in_id.is_none() {
        return 0;
    }
    let in_id = in_id.unwrap();

    // Customize the belt item (clear template and set sprite/name/description)
    {
        let item = &mut gs.items[in_id];
        item.temp = 0; // Clear template
        item.sprite[0] = 16964;
        let name_bytes = b"Rainbow Belt";
        item.name[..name_bytes.len()].copy_from_slice(name_bytes);
        item.name[name_bytes.len()..].fill(0);
        let desc_bytes = b"An ancient belt. It seems to be highly magical";
        item.description[..desc_bytes.len()].copy_from_slice(desc_bytes);
        item.description[desc_bytes.len()..].fill(0);
        let ref_bytes = b"rainbow belt";
        item.reference[..ref_bytes.len()].copy_from_slice(ref_bytes);
        item.reference[ref_bytes.len()..].fill(0);
    }

    log::info!(
        "Character {} with rank {} got Rainbow Belt (t={})",
        cn,
        rank,
        0
    );

    let mut num_skills = helpers::random_mod(rank as u32);
    if num_skills == 0 {
        num_skills = 1; // Ensure at least 1 skill
    }

    // Update item properties
    {
        let item = &mut gs.items[in_id];
        item.power += 5 * num_skills;
        item.value += 10000 * num_skills;
    }

    // Add random skills to belt
    for _ in 0..num_skills {
        let skill_number = helpers::random_mod(40); // 0-39
        let mut skill_value = helpers::random_mod(rank as u32);
        skill_value >>= 1; // Divide by 2, max is rank/2 (max 12)
        if skill_value == 0 {
            skill_value = 1; // Ensure at least 1
        }

        {
            let item = &mut gs.items[in_id];
            match skill_number {
                // Attributes
                0 => {
                    // Bravery (AT_BRAVE)
                    item.attrib[AT_BRAVE as usize][0] += skill_value as i16;
                    if item.attrib[AT_BRAVE as usize][0] > 12 {
                        item.attrib[AT_BRAVE as usize][0] = 12;
                    }
                    item.attrib[AT_BRAVE as usize][2] = (10
                        + (item.attrib[AT_BRAVE as usize][0] as u32 * helpers::random_mod(7)))
                        as i16;
                }
                1 => {
                    // Willpower (AT_WILL)
                    item.attrib[AT_WILL as usize][0] += skill_value as i16;
                    if item.attrib[AT_WILL as usize][0] > 12 {
                        item.attrib[AT_WILL as usize][0] = 12;
                    }
                    item.attrib[AT_WILL as usize][2] = (10
                        + (item.attrib[AT_WILL as usize][0] as u32 * helpers::random_mod(7)))
                        as i16;
                }
                2 => {
                    // Intuition (AT_INT)
                    item.attrib[AT_INT as usize][0] += skill_value as i16;
                    if item.attrib[AT_INT as usize][0] > 12 {
                        item.attrib[AT_INT as usize][0] = 12;
                    }
                    item.attrib[AT_INT as usize][2] = (10
                        + (item.attrib[AT_INT as usize][0] as u32 * helpers::random_mod(7)))
                        as i16;
                }
                3 => {
                    // Agility (AT_AGIL)
                    item.attrib[AT_AGIL as usize][0] += skill_value as i16;
                    if item.attrib[AT_AGIL as usize][0] > 12 {
                        item.attrib[AT_AGIL as usize][0] = 12;
                    }
                    item.attrib[AT_AGIL as usize][2] = (10
                        + (item.attrib[AT_AGIL as usize][0] as u32 * helpers::random_mod(7)))
                        as i16;
                }
                4 => {
                    // Strength (AT_STREN)
                    item.attrib[AT_STREN as usize][0] += skill_value as i16;
                    if item.attrib[AT_STREN as usize][0] > 12 {
                        item.attrib[AT_STREN as usize][0] = 12;
                    }
                    item.attrib[AT_STREN as usize][2] = (10
                        + (item.attrib[AT_STREN as usize][0] as u32 * helpers::random_mod(7)))
                        as i16;
                }
                // HP
                5 => {
                    item.hp[0] += (skill_value * 5) as i16;
                    if item.hp[0] > 60 {
                        item.hp[0] = 60;
                    }
                    item.hp[2] = (50 + (item.hp[0] as u32 * helpers::random_mod(7))) as i16;
                }
                // Endurance
                6 => {
                    item.end[0] += (skill_value * 5) as i16;
                    if item.end[0] > 60 {
                        item.end[0] = 60;
                    }
                    item.end[2] = (50 + (item.end[0] as u32 * helpers::random_mod(7))) as i16;
                }
                // Mana
                7 => {
                    item.mana[0] += (skill_value * 5) as i16;
                    if item.mana[0] > 60 {
                        item.mana[0] = 60;
                    }
                    item.mana[2] = (50 + (item.mana[0] as u32 * helpers::random_mod(7))) as i16;
                }
                // Armor
                8 => {
                    item.armor[0] += skill_value as i8;
                    if item.armor[0] > 12 {
                        item.armor[0] = 12;
                    }
                }
                // Warcry
                9 => {
                    item.skill[skills::SK_WARCRY][0] += skill_value as i16;
                    if item.skill[skills::SK_WARCRY][0] > 12 {
                        item.skill[skills::SK_WARCRY][0] = 12;
                    }
                }
                // Weapon Skill
                10 => {
                    item.skill[skills::SK_WEAPON][0] += skill_value as i16;
                    if item.skill[skills::SK_WEAPON][0] > 12 {
                        item.skill[skills::SK_WEAPON][0] = 12;
                    }
                    item.skill[skills::SK_WEAPON][2] =
                        (item.skill[skills::SK_WEAPON][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Weapon Skill
                11 => {
                    item.skill[skills::SK_WEAPON][0] += skill_value as i16;
                    if item.skill[skills::SK_WEAPON][0] > 12 {
                        item.skill[skills::SK_WEAPON][0] = 12;
                    }
                }
                // Weapon Skill
                12 => {
                    item.skill[skills::SK_WEAPON][0] += skill_value as i16;
                    if item.skill[skills::SK_WEAPON][0] > 12 {
                        item.skill[skills::SK_WEAPON][0] = 12;
                    }
                }
                // Weapon Skill
                13 => {
                    item.skill[skills::SK_WEAPON][0] += skill_value as i16;
                    if item.skill[skills::SK_WEAPON][0] > 12 {
                        item.skill[skills::SK_WEAPON][0] = 12;
                    }
                }
                // Lockpick
                14 => {
                    item.skill[skills::SK_LOCK][0] += skill_value as i16;
                    if item.skill[skills::SK_LOCK][0] > 12 {
                        item.skill[skills::SK_LOCK][0] = 12;
                    }
                    item.skill[skills::SK_LOCK][2] =
                        (item.skill[skills::SK_LOCK][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Stealth
                15 => {
                    item.skill[skills::SK_STEALTH][0] += skill_value as i16;
                    if item.skill[skills::SK_STEALTH][0] > 12 {
                        item.skill[skills::SK_STEALTH][0] = 12;
                    }
                }
                // Perception
                16 => {
                    item.skill[skills::SK_PERCEPT][0] += skill_value as i16;
                    if item.skill[skills::SK_PERCEPT][0] > 12 {
                        item.skill[skills::SK_PERCEPT][0] = 12;
                    }
                    item.skill[skills::SK_PERCEPT][2] =
                        (item.skill[skills::SK_PERCEPT][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Magic Shield
                17 => {
                    item.skill[skills::SK_MSHIELD][0] += skill_value as i16;
                    if item.skill[skills::SK_MSHIELD][0] > 12 {
                        item.skill[skills::SK_MSHIELD][0] = 12;
                    }
                }
                // Barter
                18 => {
                    item.skill[skills::SK_BARTER][0] += skill_value as i16;
                    if item.skill[skills::SK_BARTER][0] > 12 {
                        item.skill[skills::SK_BARTER][0] = 12;
                    }
                    item.skill[skills::SK_BARTER][2] =
                        (item.skill[skills::SK_BARTER][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Repair
                19 => {
                    item.skill[skills::SK_REPAIR][0] += skill_value as i16;
                    if item.skill[skills::SK_REPAIR][0] > 12 {
                        item.skill[skills::SK_REPAIR][0] = 12;
                    }
                    item.skill[skills::SK_REPAIR][2] =
                        (item.skill[skills::SK_REPAIR][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Light
                20 => {
                    item.skill[skills::SK_LIGHT][0] += skill_value as i16;
                    if item.skill[skills::SK_LIGHT][0] > 12 {
                        item.skill[skills::SK_LIGHT][0] = 12;
                    }
                    item.skill[skills::SK_LIGHT][2] =
                        (item.skill[skills::SK_LIGHT][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Recall
                21 => {
                    item.skill[skills::SK_RECALL][0] += skill_value as i16;
                    if item.skill[skills::SK_RECALL][0] > 12 {
                        item.skill[skills::SK_RECALL][0] = 12;
                    }
                    item.skill[skills::SK_RECALL][2] =
                        (item.skill[skills::SK_RECALL][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Protect
                22 => {
                    item.skill[skills::SK_PROTECT][0] += skill_value as i16;
                    if item.skill[skills::SK_PROTECT][0] > 12 {
                        item.skill[skills::SK_PROTECT][0] = 12;
                    }
                    item.skill[skills::SK_PROTECT][2] =
                        (item.skill[skills::SK_PROTECT][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Enhance
                23 => {
                    item.skill[skills::SK_ENHANCE][0] += skill_value as i16;
                    if item.skill[skills::SK_ENHANCE][0] > 12 {
                        item.skill[skills::SK_ENHANCE][0] = 12;
                    }
                    item.skill[skills::SK_ENHANCE][2] =
                        (item.skill[skills::SK_ENHANCE][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Stun
                24 => {
                    item.skill[skills::SK_STUN][0] += skill_value as i16;
                    if item.skill[skills::SK_STUN][0] > 12 {
                        item.skill[skills::SK_STUN][0] = 12;
                    }
                }
                // Curse
                25 => {
                    item.skill[skills::SK_CURSE][0] += skill_value as i16;
                    if item.skill[skills::SK_CURSE][0] > 12 {
                        item.skill[skills::SK_CURSE][0] = 12;
                    }
                }
                // Bless
                26 => {
                    item.skill[skills::SK_BLESS][0] += skill_value as i16;
                    if item.skill[skills::SK_BLESS][0] > 12 {
                        item.skill[skills::SK_BLESS][0] = 12;
                    }
                    item.skill[skills::SK_BLESS][2] =
                        (item.skill[skills::SK_BLESS][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Identify
                27 => {
                    item.skill[skills::SK_IDENT][0] += skill_value as i16;
                    if item.skill[skills::SK_IDENT][0] > 12 {
                        item.skill[skills::SK_IDENT][0] = 12;
                    }
                    item.skill[skills::SK_IDENT][2] =
                        (item.skill[skills::SK_IDENT][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Resist
                28 => {
                    item.skill[skills::SK_RESIST][0] += skill_value as i16;
                    if item.skill[skills::SK_RESIST][0] > 12 {
                        item.skill[skills::SK_RESIST][0] = 12;
                    }
                    item.skill[skills::SK_RESIST][2] =
                        (item.skill[skills::SK_RESIST][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Blast
                29 => {
                    item.skill[skills::SK_BLAST][0] += skill_value as i16;
                    if item.skill[skills::SK_BLAST][0] > 12 {
                        item.skill[skills::SK_BLAST][0] = 12;
                    }
                }
                // Dispel
                30 => {
                    item.skill[skills::SK_DISPEL][0] += skill_value as i16;
                    if item.skill[skills::SK_DISPEL][0] > 12 {
                        item.skill[skills::SK_DISPEL][0] = 12;
                    }
                }
                // Heal
                31 => {
                    item.skill[skills::SK_HEAL][0] += skill_value as i16;
                    if item.skill[skills::SK_HEAL][0] > 12 {
                        item.skill[skills::SK_HEAL][0] = 12;
                    }
                    item.skill[skills::SK_HEAL][2] =
                        (item.skill[skills::SK_HEAL][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Ghost
                32 => {
                    item.skill[skills::SK_GHOST][0] += skill_value as i16;
                    if item.skill[skills::SK_GHOST][0] > 12 {
                        item.skill[skills::SK_GHOST][0] = 12;
                    }
                }
                // Regeneration
                33 => {
                    item.skill[skills::SK_REGEN][0] += skill_value as i16;
                    if item.skill[skills::SK_REGEN][0] > 12 {
                        item.skill[skills::SK_REGEN][0] = 12;
                    }
                }
                // Rest
                34 => {
                    item.skill[skills::SK_REST][0] += skill_value as i16;
                    if item.skill[skills::SK_REST][0] > 12 {
                        item.skill[skills::SK_REST][0] = 12;
                    }
                    item.skill[skills::SK_REST][2] =
                        (item.skill[skills::SK_REST][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Meditation
                35 => {
                    item.skill[skills::SK_MEDIT][0] += skill_value as i16;
                    if item.skill[skills::SK_MEDIT][0] > 12 {
                        item.skill[skills::SK_MEDIT][0] = 12;
                    }
                }
                // Sense
                36 => {
                    item.skill[skills::SK_SENSE][0] += skill_value as i16;
                    if item.skill[skills::SK_SENSE][0] > 12 {
                        item.skill[skills::SK_SENSE][0] = 12;
                    }
                    item.skill[skills::SK_SENSE][2] =
                        (item.skill[skills::SK_SENSE][0] as u32 * helpers::random_mod(7)) as i16;
                }
                // Immunity
                37 => {
                    item.skill[skills::SK_IMMUN][0] += skill_value as i16;
                    if item.skill[skills::SK_IMMUN][0] > 12 {
                        item.skill[skills::SK_IMMUN][0] = 12;
                    }
                }
                // Surround Hit
                38 => {
                    item.skill[skills::SK_SURROUND][0] += skill_value as i16;
                    if item.skill[skills::SK_SURROUND][0] > 12 {
                        item.skill[skills::SK_SURROUND][0] = 12;
                    }
                }
                // Concentration
                39 => {
                    item.skill[skills::SK_CONCEN][0] += skill_value as i16;
                    if item.skill[skills::SK_CONCEN][0] > 12 {
                        item.skill[skills::SK_CONCEN][0] = 12;
                    }
                }
                _ => {}
            }
        }
    }

    in_id as i32
}

/// Port of `pop_create_char` from `populate.cpp`
/// Creates a character from a template
/// Create a character from a template using an explicit game-state borrow.
///
/// # Arguments
/// * `gs` - Mutable game state.
/// * `template_id` - Character template id.
/// * `drop` - Whether to place the character on the map immediately.
///
/// # Returns
///
/// * `Some` value when `pop_create_char` produces one, otherwise `None`.
pub fn pop_create_char(gs: &mut GameState, template_id: usize, drop: bool) -> Option<usize> {
    // Find a free character slot.
    let cn = match (1..MAXCHARS).find(|&i| gs.characters[i].used == USE_EMPTY) {
        Some(index) => index,
        None => {
            log::error!("MAXCHARS reached!");
            return None;
        }
    };

    // Copy template and set initial fields (matches C++: ch[cn] = ch_temp[n]).
    {
        gs.characters[cn] = gs.character_templates[template_id];
        gs.characters[cn].pass1 = helpers::random_mod(0x3fffffff);
        gs.characters[cn].pass2 = helpers::random_mod(0x3fffffff);
        gs.characters[cn].temp = template_id as u16;
    }

    let mut flag = false;
    let mut hasitems = false;

    // Create inventory items from template.
    for m in 0..40usize {
        let tmp_template = gs.characters[cn].item[m];
        if tmp_template == 0 {
            continue;
        }

        let tmp_instance = God::create_item(gs, tmp_template as usize).unwrap_or(0);
        if tmp_instance == 0 {
            flag = true;
            gs.characters[cn].item[m] = 0;
        } else {
            gs.items[tmp_instance].carried = cn as u16;
            gs.characters[cn].item[m] = tmp_instance as u32;
            hasitems = true;
        }
    }

    // Create worn items from template (uses pop_create_item to preserve unique logic).
    for m in 0..20usize {
        let tmp_template = gs.characters[cn].worn[m];
        if tmp_template == 0 {
            continue;
        }

        let tmp_instance = pop_create_item(gs, tmp_template as usize, cn);
        if tmp_instance == 0 {
            flag = true;
            gs.characters[cn].worn[m] = 0;
        } else {
            gs.items[tmp_instance].carried = cn as u16;
            gs.characters[cn].worn[m] = tmp_instance as u32;
            hasitems = true;
        }
    }

    // Clear spells from template.
    for m in 0..20usize {
        gs.characters[cn].spell[m] = 0;
    }

    // Create carried item (citem) from template.
    let tmp_template = gs.characters[cn].citem;
    if tmp_template != 0 {
        let tmp_instance = God::create_item(gs, tmp_template as usize).unwrap_or(0);
        if tmp_instance == 0 {
            flag = true;
            gs.characters[cn].citem = 0;
        } else {
            gs.items[tmp_instance].carried = cn as u16;
            gs.characters[cn].citem = tmp_instance as u32;
            hasitems = true;
        }
    }

    // Roll back if any item creation failed.
    if flag {
        God::destroy_items(gs, cn);
        gs.characters[cn].used = USE_EMPTY;
        return None;
    }

    // Finalize stats (mana logic matches C++).
    {
        let characters = &mut gs.characters;
        characters[cn].a_end = 1000000;
        characters[cn].a_hp = 1000000;

        if characters[cn].skill[skills::SK_MEDIT][0] != 0 {
            characters[cn].a_mana = 1000000;
        } else {
            let r1 = helpers::random_mod(8) as i32;
            let r2 = helpers::random_mod(8) as i32;
            let r3 = helpers::random_mod(8) as i32;
            let r4 = helpers::random_mod(8) as i32;
            characters[cn].a_mana = r1 * r2 * r3 * r4 * 100;
        }

        characters[cn].dir = DX_DOWN;
        characters[cn].data[92] = TICKS * 60;
    }

    // Bonus item / belt logic (matches C++: only if evil and hasitems; only first free slot).
    let has_meditation = gs.characters[cn].skill[skills::SK_MEDIT][0] != 0;
    let a_mana = gs.characters[cn].a_mana;
    let alignment = gs.characters[cn].alignment;

    let mut chance: i32 = 25;
    if !has_meditation && a_mana > 15 * 100 {
        chance -= 6;
    }
    if !has_meditation && a_mana > 30 * 100 {
        chance -= 6;
    }
    if !has_meditation && a_mana > 65 * 100 {
        chance -= 6;
    }

    if alignment < 0 && hasitems {
        // Bonus item: at most one, attempt on first empty slot.
        let first_empty_slot = {
            let items = gs.characters[cn].item;
            items.iter().position(|&it| it == 0)
        };
        if let Some(slot) = first_empty_slot
            && chance > 0
            && helpers::random_mod(chance as u32) == 0
        {
            let tmp = pop_create_bonus(gs, cn, chance);
            if tmp != 0 {
                let tmp = tmp as usize;
                gs.items[tmp].carried = cn as u16;
                gs.characters[cn].item[slot] = tmp as u32;
            }
        }

        // Rainbow belt: at most one, attempt on (new) first empty slot.
        let first_empty_slot = {
            let items = gs.characters[cn].item;
            items.iter().position(|&it| it == 0)
        };
        if let Some(slot) = first_empty_slot
            && helpers::random_mod(10000) == 0
        {
            let tmp = pop_create_bonus_belt(gs, cn);
            if tmp != 0 {
                let tmp = tmp as usize;
                gs.items[tmp].carried = cn as u16;
                gs.characters[cn].item[slot] = tmp as u32;
            }
        }
    }

    // Drop character on map if requested (matches C++: exact coords, cleanup on failure).
    if drop {
        let (x, y) = {
            let ch = gs.characters[cn];
            (ch.x, ch.y)
        };

        if x < 0 || y < 0 || !God::drop_char(gs, cn, x as usize, y as usize) {
            log::error!("Could not drop char template {}", template_id);
            God::destroy_items(gs, cn);
            gs.characters[cn].used = USE_EMPTY;
            return None;
        }
    }

    gs.do_update_char(cn);
    gs.globals.npcs_created += 1;

    Some(cn)
}

/// Port of `reset_char` from `populate.cpp`
/// Resets a character template and all instances
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `n` - Value passed to `reset_char`.
pub fn reset_char(gs: &mut GameState, n: usize) {
    if !(1..MAXTCHARS).contains(&n) {
        log::warn!("reset_char: invalid template {}", n);
        return;
    }

    let used = gs.character_templates[n].used;
    let has_respawn = (gs.character_templates[n].flags & CharacterFlags::Respawn.bits()) != 0;

    if used == USE_EMPTY || !has_respawn {
        log::debug!(
            "reset_char: template {} is not in use or does not have respawn flag",
            n
        );
        return;
    }

    let name = gs.character_templates[n].get_name().to_owned();
    log::info!("Resetting char {} ({})", n, name);

    let points_tot = points::calculate_points_tot(&gs.character_templates[n]);
    gs.character_templates[n].points_tot = points_tot;

    let mut cnt = 0;

    // Destroy all instances of this template (they will be respawned)
    for cn in 1..MAXCHARS {
        let temp = gs.characters[cn].temp;
        let used = gs.characters[cn].used;
        let char_name = gs.characters[cn].get_name().to_owned();
        let x = gs.characters[cn].x;
        let y = gs.characters[cn].y;

        if temp as usize == n && used == USE_ACTIVE {
            log::info!(" --> {} ({}) ({},{})", char_name, cn, x, y);

            // Destroy items and remove from map
            God::destroy_items(gs, cn);
            player::map::plr_map_remove(gs, cn);

            // Mark character as unused
            gs.characters[cn].used = USE_EMPTY;

            cnt += 1;
        }
    }

    // Clean up effects referencing this template (type 2 = respawn timer)
    for m in 0..MAXEFFECT {
        let effect_used = gs.effects[m].used;
        let effect_type = gs.effects[m].effect_type;
        let data2 = gs.effects[m].data[2];

        if effect_used == USE_ACTIVE && effect_type == 2 && data2 == n as u32 {
            log::info!(" --> effect {}", m);
            gs.effects[m].used = USE_EMPTY;
            cnt += 1;
        }
    }

    // Clean up graves that still point at a corpse/body for this template.
    for m in 0..MAXITEM {
        let item_used = gs.items[m].used;
        let driver = gs.items[m].driver;
        let corpse_cn = gs.items[m].data[0] as usize;

        if item_used == USE_ACTIVE
            && driver == 7
            && corpse_cn != 0
            && corpse_cn < MAXCHARS
            && gs.characters[corpse_cn].temp as usize == n
        {
            log::info!(" --> grave {}", m);
            God::destroy_items(gs, corpse_cn);
            gs.characters[corpse_cn].used = USE_EMPTY;
            gs.items[m].data[0] = 0;
            cnt += 1;
        }
    }

    if cnt != 1 {
        log::warn!("AUTO-RESPAWN: Found {} instances of {} ({})", cnt, name, n);
    }

    // Schedule respawn if template is still active
    let template_used = gs.character_templates[n].used;
    if template_used == USE_ACTIVE {
        let template_x = gs.character_templates[n].x;
        let template_y = gs.character_templates[n].y;

        EffectManager::fx_add_effect(
            gs,
            2,          // Effect type 2 = respawn timer
            TICKS * 10, // 10 seconds delay
            i32::from(template_x),
            i32::from(template_y),
            n as i32,
        );
        log::info!("Scheduled respawn for template {}", n);
    }
}

/// Port of `skillcost` from `populate.cpp`
/// Calculates the cost of raising a skill
///
/// # Arguments
///
/// * `val` - Value passed to `skillcost`.
/// * `dif` - Value passed to `skillcost`.
/// * `start` - Value passed to `skillcost`.
///
/// # Returns
///
/// * Value returned by `skillcost`.
pub fn skillcost(val: i32, dif: i32, start: i32) -> i32 {
    let mut p = 0;
    for n in start..val {
        p += n / 10 + 1 + dif;
    }
    p
}

/// Port of `pop_skill` from `populate.cpp`
/// Updates skills for all characters
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn pop_skill(gs: &mut GameState) {
    for cn in 1..MAXCHARS {
        let is_player = (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0
            && gs.characters[cn].used == USE_ACTIVE;
        if !is_player {
            continue;
        }

        let t = gs.characters[cn].temp as usize;

        let template_skills = gs.character_templates[t].skill;

        player::talent_trees::apply_template_skills(&mut gs.characters[cn], &template_skills, true);
    }
    log::info!("Changed Skills.");
}

/// Port of `reset_item` from `populate.cpp`
/// Resets an item template and all instances
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
/// * `n` - Value passed to `reset_item`.
pub fn reset_item(gs: &mut GameState, n: usize) {
    if !(2..MAXTITEM).contains(&n) {
        return; // Never reset blank template (1)
    }

    let name = gs.item_templates[n].get_name().to_owned();
    log::info!("Resetting item {} ({})", n, name);

    for in_id in 1..MAXITEM {
        let used = gs.items[in_id].used;
        let item_temp = gs.items[in_id].temp;
        let is_spell = (gs.items[in_id].flags & ItemFlags::IF_SPELL.bits()) != 0;

        if used != USE_ACTIVE {
            continue;
        }

        // Skip spell items
        if is_spell {
            continue;
        }

        if item_temp as usize != n {
            continue;
        }

        let item_name = gs.items[in_id].get_name().to_owned();
        let carried = gs.items[in_id].carried;
        let x = gs.items[in_id].x;
        let y = gs.items[in_id].y;

        log::info!(" --> {} ({}) ({}, {},{})", item_name, in_id, carried, x, y);

        // Check if item should be reset or removed
        let template_flags = gs.item_templates[n].flags;
        let template_sprite = gs.item_templates[n].sprite[0];

        let should_reset = (template_flags
            & (ItemFlags::IF_TAKE.bits()
                | ItemFlags::IF_LOOK.bits()
                | ItemFlags::IF_LOOKSPECIAL.bits()
                | ItemFlags::IF_USE.bits()
                | ItemFlags::IF_USESPECIAL.bits()))
            != 0
            || carried != 0;

        if should_reset {
            // Reset item from template (for takeable/interactive items or carried items)
            let item_template = gs.item_templates[n];

            let x = gs.items[in_id].x;
            let y = gs.items[in_id].y;
            let carried = gs.items[in_id].carried;

            gs.items[in_id] = item_template;
            gs.items[in_id].x = x;
            gs.items[in_id].y = y;
            gs.items[in_id].carried = carried;
            gs.items[in_id].temp = n as u16;
        } else {
            // Remove item and place floor sprite (for non-interactive map items)
            let map_index = x as usize + y as usize * SERVER_MAPX as usize;

            gs.map[map_index].it = 0;
            gs.map[map_index].fsprite = template_sprite as u16;

            if (template_flags & ItemFlags::IF_MOVEBLOCK.bits()) != 0 {
                gs.map[map_index].flags |= u64::from(MF_MOVEBLOCK);
            }
            if (template_flags & ItemFlags::IF_SIGHTBLOCK.bits()) != 0 {
                gs.map[map_index].flags |= u64::from(MF_SIGHTBLOCK);
            }

            gs.items[in_id].used = USE_EMPTY;
        }
    }
}

/// Port of `reset_changed_items` from `populate.cpp`
/// Resets a predefined list of changed items
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn reset_changed_items(gs: &mut GameState) {
    let changelist: Vec<usize> = vec![];

    for n in changelist {
        reset_item(gs, n);
    }
}

/// Port of `pop_tick` from `populate.cpp`
/// Handles population ticking and resets
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn pop_tick(gs: &mut GameState) {
    const RESETTICKER: u32 = TICKS as u32 * 60;

    let ticker = gs.globals.ticker as u32;

    if ticker.saturating_sub(gs.last_population_reset_tick) >= RESETTICKER {
        let nr = ((ticker / RESETTICKER) as usize) % MAXTCHARS;
        if nr > 0 && nr < MAXTCHARS {
            reset_char(gs, nr);
        }
        gs.last_population_reset_tick = ticker;
    }

    // Check for character reset
    let reset_char_id = gs.globals.reset_char;
    if reset_char_id != 0 {
        reset_char(gs, reset_char_id as usize);
        gs.globals.reset_char = 0;
    }

    // Check for item reset
    let reset_item_id = gs.globals.reset_item;
    if reset_item_id != 0 {
        reset_item(gs, reset_item_id as usize);
        gs.globals.reset_item = 0;
    }
}

/// Despawns live pentagram-quest enemies; the pentagram driver respawns them on its own.
///
/// Driven from the pentagram items (driver 33, `data[1..=3]`) and confirmed via the
/// enemy's `data[0]` back-link, because `data[0]` is overloaded on other characters.
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
///
/// # Returns
///
/// * Number of enemies removed.
fn despawn_pentagram_enemies(gs: &mut GameState) -> usize {
    let mut count = 0;
    for item_idx in 1..MAXITEM {
        if gs.items[item_idx].used == USE_EMPTY || gs.items[item_idx].driver != 33 {
            continue;
        }
        for slot in 1..4 {
            let cn = gs.items[item_idx].data[slot] as usize;
            if cn == 0 || cn >= MAXCHARS {
                continue;
            }
            let ch = &gs.characters[cn];
            let linked = ch.used == USE_ACTIVE
                && ch.data[0] == item_idx as i32
                && (ch.flags & (CharacterFlags::Body.bits() | CharacterFlags::Player.bits())) == 0;
            if linked {
                God::destroy_items(gs, cn);
                player::map::plr_map_remove(gs, cn);
                gs.characters[cn].used = USE_EMPTY;
                count += 1;
            }
            // Clear stale links too so a recycled slot is never misread later.
            gs.items[item_idx].data[slot] = 0;
        }
    }
    count
}

/// Resets every respawnable character template immediately.
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
///
/// # Returns
///
/// * Number of templates that were reset.
pub fn reset_all_char_templates(gs: &mut GameState) -> usize {
    let mut count = 0;
    for n in 1..MAXTCHARS {
        let used = gs.character_templates[n].used;
        let has_respawn = (gs.character_templates[n].flags & CharacterFlags::Respawn.bits()) != 0;
        if used != USE_EMPTY && has_respawn {
            reset_char(gs, n);
            count += 1;
        }
    }
    let penta = despawn_pentagram_enemies(gs);
    log::info!("Despawned {} pentagram enemies", penta);
    count
}

/// Port of `pop_reset_all` from `populate.cpp`
/// Resets all character and item templates
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn pop_reset_all(gs: &mut GameState) {
    for n in 1..MAXTCHARS {
        let used = gs.character_templates[n].used;
        let has_respawn = (gs.character_templates[n].flags & CharacterFlags::Respawn.bits()) != 0;
        if used != USE_EMPTY && has_respawn {
            reset_char(gs, n);
        }
    }
    for n in 1..MAXTITEM {
        let used = gs.item_templates[n].used;
        let driver = gs.item_templates[n].driver;
        if used != USE_EMPTY && driver != 36 && driver != 38 {
            reset_item(gs, n);
        }
    }
    log::info!("Reset all templates");
}

/// Port of `pop_wipe` from `populate.cpp`
/// Wipes all dynamic game data
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn pop_wipe(gs: &mut GameState) {
    // Clear all characters
    for n in 1..MAXCHARS {
        let is_player = (gs.characters[n].flags & CharacterFlags::Player.bits()) != 0;

        if !is_player {
            gs.characters[n].used = USE_EMPTY;
        }
    }

    // Clear all items
    for n in 1..MAXITEM {
        gs.items[n].used = USE_EMPTY;
    }

    // Clear all effects
    for n in 1..MAXEFFECT {
        gs.effects[n].used = USE_EMPTY;
    }

    // Reset global statistics
    gs.globals.players_created = 0;
    gs.globals.npcs_created = 0;
    gs.globals.players_died = 0;
    gs.globals.npcs_died = 0;
    gs.globals.expire_cnt = 0;
    gs.globals.expire_run = 0;
    gs.globals.gc_cnt = 0;
    gs.globals.gc_run = 0;
    gs.globals.lost_cnt = 0;
    gs.globals.lost_run = 0;
    gs.globals.reset_char = 0;
    gs.globals.reset_item = 0;
    gs.globals.total_online_time = 0;
    gs.globals.uptime = 0;

    log::info!("Wiped all dynamic game data");
}

/// Port of `populate` from `populate.cpp`
/// Populates the world with NPCs
///
/// # Arguments
///
/// * `gs` - Active game state used by this function.
pub fn populate(gs: &mut GameState) {
    log::info!("Populating world...");

    // Iterate through templates and reset only those with no live instance.
    for n in 1..MAXTCHARS {
        let used = gs.character_templates[n].used;
        if used == USE_EMPTY {
            continue;
        }

        let has_instance = (1..MAXCHARS).any(|m| {
            gs.characters[m].used == USE_ACTIVE
                && (gs.characters[m].flags & CharacterFlags::Body.bits()) == 0
                && gs.characters[m].temp as usize == n
        });
        if !has_instance {
            reset_char(gs, n);
        }
    }

    log::info!("World populated");
}

/// Summary returned by [`populate_initial_world`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitialPopulationStats {
    /// Total number of respawnable NPCs spawned and placed on the map
    /// (including those placed via fuzzy fallback).
    pub spawned: usize,
    /// Subset of `spawned` placed onto an adjacent free tile because their
    /// exact spawn tile was occupied by another character.
    pub fuzzy_spawned: usize,
    /// Number of templates that could not be placed immediately and were
    /// scheduled for a timed respawn retry (`effect_type = 2`).
    pub scheduled_retries: usize,
    /// Number of templates that could not be placed or scheduled (e.g. their
    /// spawn tile is permanently blocked or out of bounds).
    pub failed: usize,
}

/// Returns whether any live or inactive character occupies slots `1..MAXCHARS`.
///
/// Slot `0` is ignored because it is reserved/sentinel. Used during server
/// startup to detect a freshly seeded, character-free world that needs
/// one-time initial lighting rebuild and NPC population.
///
/// # Arguments
///
/// * `gs` - Game state to inspect.
///
/// # Returns
///
/// * `true` if at least one slot in `1..MAXCHARS` has `used != USE_EMPTY`.
#[allow(dead_code)]
pub fn has_any_characters(gs: &GameState) -> bool {
    gs.characters[1..MAXCHARS]
        .iter()
        .any(|ch| ch.used != USE_EMPTY)
}

/// Returns whether any non-player character (NPC/monster) occupies slots `1..MAXCHARS`.
///
/// Used during server startup so pre-seeded offline player characters (e.g.
/// load-test bots created via `world-snapshot seed-bots`) do not suppress
/// first-boot static lighting rebuild and initial NPC population.
///
/// # Arguments
///
/// * `gs` - Game state to inspect.
///
/// # Returns
///
/// * `true` if at least one slot in `1..MAXCHARS` holds a non-empty, non-player character.
pub fn has_any_non_player_characters(gs: &GameState) -> bool {
    gs.characters[1..MAXCHARS]
        .iter()
        .any(|ch| ch.used != USE_EMPTY && !ch.is_player())
}

/// Rebuilds map lighting and synchronously spawns every respawnable NPC template.
///
/// Intended for first-boot initialization when the loaded world has zero
/// characters (e.g., freshly imported from a `prepare-seed` snapshot). Running
/// [`init_lights`] before spawning ensures static indoor daylight and map-item
/// lights are computed cleanly, after which each spawned NPC computes its
/// derived stats and adds its own light on top via `really_update_char`.
///
/// # Arguments
///
/// * `gs` - Active game state to populate.
///
/// # Returns
///
/// * An [`InitialPopulationStats`] count of spawned and unplaceable templates.
pub fn populate_initial_world(gs: &mut GameState) -> InitialPopulationStats {
    // 1. Rebuild static map lighting (indoor dlight + map item lights) before
    //    placing any characters so NPC-contributed lights are layered cleanly on top.
    init_lights(gs);

    // 2. Synchronously spawn every active respawnable character template.
    let mut spawned = 0usize;
    let mut fuzzy_spawned = 0usize;
    let mut scheduled_retries = 0usize;
    let mut failed = 0usize;

    for n in 1..MAXTCHARS {
        let used = gs.character_templates[n].used;
        let has_respawn = (gs.character_templates[n].flags & CharacterFlags::Respawn.bits()) != 0;
        if used != USE_ACTIVE || !has_respawn {
            continue;
        }

        let points_tot = points::calculate_points_tot(&gs.character_templates[n]);
        gs.character_templates[n].points_tot = points_tot;

        if let Some(cn) = pop_create_char(gs, n, true) {
            gs.really_update_char(cn);
            gs.characters[cn].flags &= !CharacterFlags::Update.bits();
            spawned += 1;
            continue;
        }

        let tx = gs.character_templates[n].x;
        let ty = gs.character_templates[n].y;
        let name = gs.character_templates[n].get_name().to_owned();

        let (permanently_blocked, tile_occupied) =
            if tx < 0 || ty < 0 || !core::types::Map::is_sane_coordinates(tx as usize, ty as usize)
            {
                (true, false)
            } else {
                let m = tx as usize + ty as usize * SERVER_MAPX as usize;
                let tile = &gs.map[m];
                let item_blocks = tile.it != 0
                    && (gs.items[tile.it as usize].flags & ItemFlags::IF_MOVEBLOCK.bits()) != 0;
                let static_block = (tile.flags
                    & u64::from(
                        MF_MOVEBLOCK | core::constants::MF_TAVERN | core::constants::MF_DEATHTRAP,
                    ))
                    != 0
                    || item_blocks;
                (static_block, tile.ch != 0)
            };

        if permanently_blocked {
            log::warn!(
                "Initial population: skipping template {} ({}) at ({},{}): spawn tile is permanently blocked or out of bounds",
                n,
                name,
                tx,
                ty
            );
            failed += 1;
            continue;
        }

        // If another character occupies the exact spawn tile, try placing on a
        // nearby free tile immediately.
        if tile_occupied && let Some(cn) = pop_create_char(gs, n, false) {
            if God::drop_char_fuzzy(gs, cn, tx as usize, ty as usize) {
                gs.really_update_char(cn);
                gs.characters[cn].flags &= !CharacterFlags::Update.bits();
                log::info!(
                    "Initial population: placed template {} ({}) near occupied ({},{}) at ({},{})",
                    n,
                    name,
                    tx,
                    ty,
                    gs.characters[cn].x,
                    gs.characters[cn].y
                );
                spawned += 1;
                fuzzy_spawned += 1;
                continue;
            }
            God::destroy_items(gs, cn);
            gs.characters[cn].used = USE_EMPTY;
            gs.globals.npcs_created = gs.globals.npcs_created.saturating_sub(1);
        }

        // Schedule a standard respawn timer so transient collisions/blockers
        // can still place the template once the tile clears.
        if EffectManager::fx_add_effect(gs, 2, TICKS * 10, i32::from(tx), i32::from(ty), n as i32)
            .is_some()
        {
            log::warn!(
                "Initial population: scheduled respawn retry for template {} ({}) at ({},{})",
                n,
                name,
                tx,
                ty
            );
            scheduled_retries += 1;
        } else {
            log::warn!(
                "Initial population: failed to place or schedule retry for template {} ({}) at ({},{})",
                n,
                name,
                tx,
                ty
            );
            failed += 1;
        }
    }

    gs.globals.character_cnt = gs.characters[1..MAXCHARS]
        .iter()
        .filter(|ch| ch.used != USE_EMPTY)
        .count() as i32;
    gs.globals.item_cnt = gs.items[1..MAXITEM]
        .iter()
        .filter(|it| it.used != USE_EMPTY)
        .count() as i32;
    gs.globals.effect_cnt = gs.effects[1..MAXEFFECT]
        .iter()
        .filter(|fx| fx.used != USE_EMPTY)
        .count() as i32;

    InitialPopulationStats {
        spawned,
        fuzzy_spawned,
        scheduled_retries,
        failed,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clear_map_item, despawn_pentagram_enemies, has_any_characters,
        has_any_non_player_characters, place_map_item_from_template, populate_initial_world,
    };
    use crate::test_helpers::with_test_gs;
    use core::constants::{
        CharacterFlags, MAXCHARS, SERVER_MAPX, USE_ACTIVE, USE_EMPTY, USE_NONACTIVE,
    };

    #[test]
    fn despawn_pentagram_enemies_only_removes_linked_enemies() {
        with_test_gs(|gs| {
            let pent = 700;
            gs.items[pent].used = USE_ACTIVE;
            gs.items[pent].driver = 33;

            // Linked enemy, a stale slot reused by an unrelated NPC, and a player.
            let (enemy, other, player) = (100, 101, 102);
            for cn in [enemy, other, player] {
                gs.characters[cn].used = USE_ACTIVE;
            }
            gs.characters[enemy].data[0] = pent as i32;
            gs.characters[other].data[0] = 5;
            gs.characters[player].data[0] = pent as i32;
            gs.characters[player].flags |= CharacterFlags::Player.bits();
            gs.items[pent].data[1] = enemy as u32;
            gs.items[pent].data[2] = other as u32;
            gs.items[pent].data[3] = player as u32;

            assert_eq!(despawn_pentagram_enemies(gs), 1);
            assert_eq!(gs.characters[enemy].used, USE_EMPTY);
            assert_eq!(gs.characters[other].used, USE_ACTIVE);
            assert_eq!(gs.characters[player].used, USE_ACTIVE);
            assert_eq!(&gs.items[pent].data[1..4], &[0, 0, 0]);
        });
    }

    #[test]
    fn place_map_item_from_template_replaces_existing_item_instead_of_erroring() {
        with_test_gs(|gs| {
            let template_id = 900;
            gs.item_templates[template_id].used = USE_ACTIVE;

            let (x, y) = (50, 60);
            place_map_item_from_template(gs, x, y, template_id).expect("first placement");

            let map_index = x + y * SERVER_MAPX as usize;
            let old_item_id = gs.map[map_index].it as usize;
            assert_ne!(old_item_id, 0);

            let message = place_map_item_from_template(gs, x, y, template_id)
                .expect("placing over an occupied tile should replace, not error");
            assert!(message.contains("replaced"));

            // The tile now references exactly one, freshly-created item instance
            // (the allocator may or may not reuse the freed slot number).
            let new_item_id = gs.map[map_index].it as usize;
            assert_ne!(new_item_id, 0);
            assert_eq!(gs.items[new_item_id].used, USE_ACTIVE);
            assert_eq!(gs.items[new_item_id].temp, template_id as u16);
        });
    }

    #[test]
    fn clear_map_item_frees_the_item_slot() {
        with_test_gs(|gs| {
            let template_id = 900;
            gs.item_templates[template_id].used = USE_ACTIVE;

            let (x, y) = (20, 30);
            place_map_item_from_template(gs, x, y, template_id).expect("placement");

            let map_index = x + y * SERVER_MAPX as usize;
            let item_id = gs.map[map_index].it as usize;
            assert_ne!(item_id, 0);

            clear_map_item(gs, x, y).expect("clear");

            assert_eq!(gs.map[map_index].it, 0);
            assert_eq!(gs.items[item_id].used, USE_EMPTY);
        });
    }

    #[test]
    fn has_any_characters_ignores_slot_zero_and_detects_active_or_inactive() {
        with_test_gs(|gs| {
            assert!(!has_any_characters(gs));

            gs.characters[0].used = USE_ACTIVE;
            assert!(!has_any_characters(gs));

            gs.characters[42].used = USE_NONACTIVE;
            assert!(has_any_characters(gs));

            gs.characters[42].used = USE_EMPTY;
            gs.characters[MAXCHARS - 1].used = USE_ACTIVE;
            assert!(has_any_characters(gs));
        });
    }

    #[test]
    fn has_any_non_player_characters_ignores_preseeded_players() {
        with_test_gs(|gs| {
            assert!(!has_any_non_player_characters(gs));

            gs.characters[1].used = USE_NONACTIVE;
            gs.characters[1].flags = CharacterFlags::Player.bits();
            assert!(!has_any_non_player_characters(gs));

            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].flags = 0;
            assert!(has_any_non_player_characters(gs));
        });
    }

    #[test]
    fn populate_initial_world_rebuilds_lights_and_spawns_respawnable_templates() {
        with_test_gs(|gs| {
            let mapx = SERVER_MAPX as usize;

            // Place a light-emitting map item to verify init_lights runs.
            let lamp_x = 12;
            let lamp_y = 12;
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].x = lamp_x as u16;
            gs.items[1].y = lamp_y as u16;
            gs.items[1].light[0] = 64;
            gs.map[lamp_x + lamp_y * mapx].it = 1;

            // Stale light on an unlit tile should be cleared by init_lights.
            let stale_tile = 200 + 200 * mapx;
            gs.map[stale_tile].light = 99;

            // Template 10: active + Respawn + worn torch item template 20.
            gs.item_templates[20].used = USE_ACTIVE;
            gs.item_templates[20].light[0] = 32;
            gs.character_templates[10].used = USE_ACTIVE;
            gs.character_templates[10].flags = CharacterFlags::Respawn.bits();
            gs.character_templates[10].x = 40;
            gs.character_templates[10].y = 40;
            gs.character_templates[10].worn[0] = 20;

            // Template 11: active without Respawn — must be skipped.
            gs.character_templates[11].used = USE_ACTIVE;
            gs.character_templates[11].flags = 0;
            gs.character_templates[11].x = 42;
            gs.character_templates[11].y = 40;

            // Template 12: active + Respawn sharing (40, 40) with template 10 —
            // should succeed via fuzzy fallback on an adjacent free tile.
            gs.character_templates[12].used = USE_ACTIVE;
            gs.character_templates[12].flags = CharacterFlags::Respawn.bits();
            gs.character_templates[12].x = 40;
            gs.character_templates[12].y = 40;

            // Template 13: active + Respawn on a permanently blocked tile —
            // skipped without leaking a stuck respawn effect.
            gs.map[60 + 60 * mapx].flags |= u64::from(core::constants::MF_MOVEBLOCK);
            gs.character_templates[13].used = USE_ACTIVE;
            gs.character_templates[13].flags = CharacterFlags::Respawn.bits();
            gs.character_templates[13].x = 60;
            gs.character_templates[13].y = 60;

            // Template 14: active + Respawn on an occupied tile whose entire
            // 5x5 fuzzy neighborhood is walled off — schedules a type-2 retry.
            let (rx, ry) = (80usize, 80usize);
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let mx = (rx as i32 + dx) as usize;
                    let my = (ry as i32 + dy) as usize;
                    gs.map[mx + my * mapx].flags |= u64::from(core::constants::MF_MOVEBLOCK);
                }
            }
            gs.character_templates[14].used = USE_ACTIVE;
            gs.character_templates[14].flags = CharacterFlags::Respawn.bits();
            gs.character_templates[14].x = rx as i16;
            gs.character_templates[14].y = ry as i16;
            gs.character_templates[15].used = USE_ACTIVE;
            gs.character_templates[15].flags = CharacterFlags::Respawn.bits();
            gs.character_templates[15].x = rx as i16;
            gs.character_templates[15].y = ry as i16;

            let stats = populate_initial_world(gs);

            assert_eq!(stats.spawned, 3); // templates 10, 12 (fuzzy), 14
            assert_eq!(stats.fuzzy_spawned, 1); // template 12
            assert_eq!(stats.scheduled_retries, 1); // template 15
            assert_eq!(stats.failed, 1); // template 13 (MF_MOVEBLOCK)
            assert!(has_any_characters(gs));
            assert_eq!(gs.globals.character_cnt, 3);
            assert_eq!(gs.globals.item_cnt, 2); // map lamp + template 10 worn torch
            assert_eq!(gs.globals.effect_cnt, 1); // retry effect for template 15 only
            assert!(
                gs.effects
                    .iter()
                    .any(|fx| { fx.used == USE_ACTIVE && fx.effect_type == 2 && fx.data[2] == 15 })
            );
            assert!(
                !gs.effects
                    .iter()
                    .any(|fx| { fx.used == USE_ACTIVE && fx.effect_type == 2 && fx.data[2] == 13 })
            );

            // Static map light rebuilt and stale light cleared.
            assert!(gs.map[lamp_x + lamp_y * mapx].light > 0);
            assert_eq!(gs.map[stale_tile].light, 0);

            // Spawned NPC 10 is on the exact tile with derived light applied and Update cleared.
            let npc_tile = 40 + 40 * mapx;
            let cn = gs.map[npc_tile].ch as usize;
            assert_ne!(cn, 0);
            assert_eq!(gs.characters[cn].temp, 10);
            assert_eq!(gs.characters[cn].flags & CharacterFlags::Update.bits(), 0);
            assert!(gs.characters[cn].light > 0);
            assert!(gs.map[npc_tile].light > 0);

            // Template 12 was fuzzy-placed adjacent to (40, 40).
            let cn12 = (1..MAXCHARS)
                .find(|&c| gs.characters[c].used == USE_ACTIVE && gs.characters[c].temp == 12)
                .expect("template 12 should be fuzzy-placed");
            assert_ne!((gs.characters[cn12].x, gs.characters[cn12].y), (40, 40));
            assert!((gs.characters[cn12].x - 40).abs() <= 2);
            assert!((gs.characters[cn12].y - 40).abs() <= 2);
        });
    }

    #[test]
    fn seed_world_starts_empty_and_populates_cleanly_on_first_boot() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/world_seed.wsnap");
        let seed = server::valkey::snapshot::WorldSnapshot::from_file(&path).unwrap();

        with_test_gs(|gs| {
            gs.map = seed.map;
            gs.items = seed.items;
            gs.item_templates = seed.item_templates;
            gs.characters = seed.characters;
            gs.character_templates = seed.character_templates;
            gs.effects = seed.effects;
            gs.globals = seed.globals;

            assert!(
                !has_any_characters(gs),
                "world_seed.wsnap should contain zero characters before first-boot population"
            );
            assert!(
                !gs.globals.is_dirty(),
                "world_seed.wsnap should not be dirty"
            );

            let stats = populate_initial_world(gs);

            assert!(
                stats.spawned >= 1072,
                "expected >=1072 respawnable NPCs spawned (including fuzzy fallback), got {:?}",
                stats
            );
            assert_eq!(stats.fuzzy_spawned, 1); // template 576 Knight beside 479 Knight
            assert_eq!(stats.scheduled_retries, 0);
            assert_eq!(stats.failed, 1); // template 1093 Barkeeper on MF_MOVEBLOCK tile
            assert!(has_any_characters(gs));
            assert_eq!(gs.globals.character_cnt, stats.spawned as i32);

            let mapx = SERVER_MAPX as usize;
            let mut active_chars = 0usize;
            let mut lit_npcs = 0usize;
            for cn in 1..MAXCHARS {
                if gs.characters[cn].used == USE_EMPTY {
                    continue;
                }
                active_chars += 1;
                assert_eq!(gs.characters[cn].used, USE_ACTIVE);
                let m = gs.characters[cn].x as usize + gs.characters[cn].y as usize * mapx;
                assert_eq!(gs.map[m].ch as usize, cn);
                if gs.characters[cn].light > 0 {
                    lit_npcs += 1;
                }
            }
            assert_eq!(active_chars as i32, gs.globals.character_cnt);
            assert!(lit_npcs > 0, "expected some spawned NPCs to emit light");
            assert!(
                gs.map.iter().any(|t| t.light > 0),
                "expected rebuilt map lighting to illuminate tiles"
            );
        });
    }
}
