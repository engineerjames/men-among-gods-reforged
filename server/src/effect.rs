use crate::state::visibility::reset_go;
use core::{
    constants::{
        CharacterFlags, DX_RIGHTUP, MAXEFFECT, MF_DEATHTRAP, MF_GFX_CMAGIC, MF_GFX_DEATH,
        MF_GFX_EMAGIC, MF_GFX_GMAGIC, MF_GFX_INJURED, MF_GFX_INJURED1, MF_GFX_INJURED2,
        MF_GFX_TOMB, MF_MOVEBLOCK, SERVER_MAPX, TICKS, USE_ACTIVE, USE_EMPTY,
    },
    string_operations::c_string_to_str,
};

use crate::{game_state::GameState, god::God, helpers, player, populate};

pub struct EffectManager {}

impl EffectManager {
    // Animation duration constants - doubled for TICKS=36 (was designed for TICKS=18)
    // Each animation frame is displayed for 2 ticks to maintain original animation speed
    const EFFECT_DEATH_MIST_DURATION: u32 = 38; // 19 frames * 2 ticks per frame
    const EFFECT_DEATH_MIST_MIDPOINT: u32 = 18; // Midpoint at frame 9 * 2
    const EFFECT_TOMBSTONE_DURATION: u32 = 58; // 29 frames * 2 ticks per frame
    const EFFECT_MAGIC_DURATION: u32 = 16; // 8 frames * 2 ticks per frame
    /// Maximum number of times a blocked respawn slot (type 8/10) may
    /// reschedule itself before it is abandoned instead of retried forever.
    const MAX_RESPAWN_RETRIES: u32 = 20;

    /// Port of `can_drop(int m)` from `svr_effect.cpp`
    /// Checks if an item can be dropped at the given map index
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    fn can_drop(map: &[core::types::Map], map_index: usize) -> bool {
        let m = &map[map_index];
        !(m.ch != 0
            || m.to_ch != 0
            || m.it != 0
            || (m.flags & u64::from(MF_MOVEBLOCK)) != 0
            || (m.flags & u64::from(MF_DEATHTRAP)) != 0
            || m.fsprite != 0)
    }

    /// Port of `is_beam(int in)` from `svr_effect.cpp`
    /// Checks if an item is an active beam (template 453)
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    fn is_beam(items: &[core::types::Item], item_id: usize) -> bool {
        item_id != 0 && items[item_id].temp == 453 && items[item_id].active != 0
    }

    /// Port of `effect_tick(void)` from `svr_effect.cpp`
    /// Main effect processing function called every tick
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    pub fn effect_tick(gs: &mut GameState) {
        let mut cnt = 0;

        for n in 1..MAXEFFECT {
            let used = gs.effects[n].used;
            let effect_type = i32::from(gs.effects[n].effect_type);

            if used == USE_EMPTY {
                continue;
            }
            cnt += 1;

            if used != USE_ACTIVE {
                continue;
            }

            match effect_type {
                1 => Self::handle_effect_type_1(&mut gs.map, &mut gs.effects, n),
                2 => Self::handle_effect_type_2(&mut gs.map, &gs.items, &mut gs.effects, n),
                3 => Self::handle_effect_type_3(gs, n),
                4 => Self::handle_effect_type_4(gs, n),
                5 => Self::handle_effect_type_5(&mut gs.map, &mut gs.effects, n),
                6 => Self::handle_effect_type_6(&mut gs.map, &mut gs.effects, n),
                7 => Self::handle_effect_type_7(&mut gs.map, &mut gs.effects, n),
                8 => Self::handle_effect_type_8(gs, n),
                9 => Self::handle_effect_type_9(gs, n),
                10 => Self::handle_effect_type_10(gs, n),
                11 => Self::handle_effect_type_11(&mut gs.characters, &mut gs.effects, n),
                12 => Self::handle_effect_type_12(&mut gs.map, &mut gs.effects, n),
                _ => {}
            }
        }

        gs.globals.effect_cnt = cnt;
    }

    /// Type 1: Remove injury flag from map
    /// Handle effect type 1: remove map injury graphics and expire
    ///
    /// Internal helper invoked by `effect_tick` when processing effects of
    /// type 1. Decrements duration and clears map injury flags when expired.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `effects` - Effect table.
    fn handle_effect_type_1(
        map: &mut [core::types::Map],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration -= 1;

        if effects[n].duration == 0 {
            effects[n].used = USE_EMPTY;

            let map_index =
                effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

            map[map_index].flags &= !(MF_GFX_INJURED | MF_GFX_INJURED1 | MF_GFX_INJURED2);
        }
    }

    /// Type 2: Timer for character respawn
    /// Handle effect type 2: respawn timer
    ///
    /// Internal helper for timed respawn effects. When the timer reaches
    /// zero, it attempts to reserve the map tile and transitions the effect
    /// to type 8 (respawn mist) if successful.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `effects` - Effect table.
    fn handle_effect_type_2(
        map: &mut [core::types::Map],
        items: &[core::types::Item],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        if effects[n].duration > 0 {
            effects[n].duration -= 1;
        }
        let duration = effects[n].duration;
        let map_index =
            effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

        if duration == 0 {
            // Check if target position is clear
            if player::commands::plr_check_target(map, items, map_index) {
                map[map_index].flags |= u64::from(MF_MOVEBLOCK);
                effects[n].effect_type = 8;
            }
        }
    }

    /// Type 3: Death mist
    /// Handle effect type 3: death mist with optional grave placement.
    ///
    /// A zero character id is visual-only for player deaths. A nonzero id
    /// follows the corpse grave and NPC respawn flow at the midpoint.
    fn handle_effect_type_3(gs: &mut GameState, n: usize) {
        gs.effects[n].duration += 1;
        let duration = gs.effects[n].duration;
        let map_index =
            gs.effects[n].data[0] as usize + gs.effects[n].data[1] as usize * SERVER_MAPX as usize;
        let co = gs.effects[n].data[2] as usize;
        let killer = gs.effects[n].data[3] as i32;

        if duration == Self::EFFECT_DEATH_MIST_DURATION {
            gs.effects[n].used = USE_EMPTY;
            gs.map[map_index].flags &= !MF_GFX_DEATH;
        } else {
            gs.map[map_index].flags &= !MF_GFX_DEATH;
            gs.map[map_index].flags |= u64::from(duration / 2) << 40;

            if duration == Self::EFFECT_DEATH_MIST_MIDPOINT && co != 0 {
                Self::finalize_death_mist(gs, map_index, co, killer);
            }
        }
    }

    /// Removes a corpse from the map and either drops its grave or destroys it in place.
    ///
    /// Also used as an immediate fallback when the type-3 death-mist effect
    /// itself fails to allocate, so a killed NPC's corpse never sits on the
    /// map forever waiting on an effect slot that was never created.
    ///
    /// # Arguments
    ///
    /// * `gs` - Active game state used by this function.
    /// * `map_index` - Flat map index where the corpse died.
    /// * `co` - Corpse character id.
    /// * `killer` - Killer character id, or `0` if unknown.
    pub(crate) fn finalize_death_mist(
        gs: &mut GameState,
        map_index: usize,
        co: usize,
        killer: i32,
    ) {
        player::map::plr_map_remove(
            &mut gs.map,
            &mut gs.items,
            &mut gs.characters,
            &gs.globals,
            &mut gs.see_map,
            &mut gs.vis,
            co,
        );

        let m = Self::find_drop_position(&gs.map, map_index);

        if m == 0 {
            let temp = gs.characters[co].temp as usize;

            log::info!("Character {} could not drop grave", co);

            God::destroy_items(&mut gs.items, &mut gs.characters, co);

            gs.characters[co].used = USE_EMPTY;

            let flags = gs.characters[co].flags;
            if (flags & CharacterFlags::Respawn.bits()) != 0 {
                let tx = i32::from(gs.character_templates[temp].x);
                let ty = i32::from(gs.character_templates[temp].y);
                Self::fx_add_effect(
                    &mut gs.effects,
                    2,
                    (TICKS as u32 * 60 * 5 + helpers::random_mod(TICKS as u32 * 60 * 10)) as i32,
                    tx,
                    ty,
                    temp as i32,
                );
            }
        } else {
            Self::handle_grave_creation(
                &mut gs.map,
                &mut gs.items,
                &mut gs.characters,
                &gs.character_templates,
                &mut gs.effects,
                m,
                co,
                killer,
            );
        }
    }

    /// Type 4: Tombstone
    /// Handle effect type 4: tombstone completion
    ///
    /// Finalizes a tombstone/effect sequence, creating the tombstone item
    /// and placing it on the map when its duration completes.
    fn handle_effect_type_4(gs: &mut GameState, n: usize) {
        gs.effects[n].duration += 1;
        let duration = gs.effects[n].duration;
        let drop_x = gs.effects[n].data[0] as usize;
        let drop_y = gs.effects[n].data[1] as usize;
        let co = gs.effects[n].data[2] as usize;
        let killer = gs.effects[n].data[3] as usize;
        let map_index = drop_x + drop_y * SERVER_MAPX as usize;

        if duration == Self::EFFECT_TOMBSTONE_DURATION {
            gs.effects[n].used = USE_EMPTY;
            gs.map[map_index].flags &= !MF_GFX_TOMB;
            gs.map[map_index].flags &= !u64::from(MF_MOVEBLOCK);

            let in_id =
                God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 170);
            if let Some(in_id) = in_id {
                gs.items[in_id].data[0] = co as u32;
                Self::finalize_tombstone_item(
                    &mut gs.map,
                    &mut gs.items,
                    &mut gs.characters,
                    &gs.globals,
                    &mut gs.see_map,
                    &mut gs.vis,
                    in_id,
                    co,
                    killer,
                    drop_x,
                    drop_y,
                );
            } else {
                log::warn!(
                    "handle_effect_type_4: item table full, could not create tombstone for corpse {}; destroying items instead",
                    co
                );
                Self::finalize_corpse_without_grave(
                    &mut gs.items,
                    &mut gs.characters,
                    &gs.character_templates,
                    &mut gs.effects,
                    co,
                );
            }
        } else {
            gs.map[map_index].flags &= !MF_GFX_TOMB;
            gs.map[map_index].flags |= u64::from(duration / 2) << 35;
        }
    }

    /// Finishes populating and dropping the tombstone item for a finalized corpse.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    /// * `see_map` - Per-character visibility caches.
    /// * `vis` - Global visibility scratch state.
    /// * `in_id` - Newly created tombstone item id.
    /// * `co` - Corpse character id.
    /// * `killer` - Killer character id, or `0` if unknown.
    /// * `drop_x` - Map x coordinate to drop the tombstone at.
    /// * `drop_y` - Map y coordinate to drop the tombstone at.
    fn finalize_tombstone_item(
        map: &mut [core::types::Map],
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        globals: &core::types::Global,
        see_map: &mut [core::types::SeeMap],
        vis: &mut crate::state::visibility::VisScratch,
        in_id: usize,
        co: usize,
        killer: usize,
        drop_x: usize,
        drop_y: usize,
    ) {
        let char_data99 = characters[co].data[99];
        if char_data99 != 0 {
            items[in_id].max_age[0] *= 4;
        }

        let description_string = {
            let day_suffix = match globals.mdday {
                1 => "st",
                2 => "nd",
                3 => "rd",
                _ => "th",
            };

            let killer_name = if killer != 0 {
                c_string_to_str(&characters[killer].reference).to_owned()
            } else {
                "unknown causes".to_owned()
            };

            let character_name = c_string_to_str(&characters[co].reference).to_owned();

            format!(
                "Here rests {}, killed by {} on the {}{} day of the Year {}.",
                character_name, killer_name, globals.mdday, day_suffix, globals.mdyear
            )
        };

        let mut desc_bytes = [0u8; 200];
        let bytes_to_copy = description_string.len().min(199);
        desc_bytes[..bytes_to_copy]
            .copy_from_slice(&description_string.as_bytes()[..bytes_to_copy]);
        items[in_id].description = desc_bytes;

        God::drop_item(
            map, items, characters, globals, see_map, vis, in_id, drop_x, drop_y,
        );

        let item_x = items[in_id].x;
        let item_y = items[in_id].y;
        characters[co].x = item_x as i16;
        characters[co].y = item_y as i16;

        log::info!("Grave done for character {}", co);
    }

    /// Type 5: Evil magic
    /// Handle effect type 5: evil magic animation
    ///
    /// Updates evil-magic graphic flags and expires the effect after the
    /// configured duration.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `effects` - Effect table.
    fn handle_effect_type_5(
        map: &mut [core::types::Map],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration += 1;

        let map_index =
            effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

        if effects[n].duration == Self::EFFECT_MAGIC_DURATION {
            effects[n].used = USE_EMPTY;
            map[map_index].flags &= !MF_GFX_EMAGIC;
        } else {
            let duration = effects[n].duration;
            map[map_index].flags &= !MF_GFX_EMAGIC;
            map[map_index].flags |= u64::from(duration / 2) << 45;
        }
    }

    /// Type 6: Good magic
    /// Handle effect type 6: good magic animation
    ///
    /// Updates good-magic graphic flags and expires the effect after the
    /// configured duration.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `effects` - Effect table.
    fn handle_effect_type_6(
        map: &mut [core::types::Map],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration += 1;

        let map_index =
            effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

        if effects[n].duration == Self::EFFECT_MAGIC_DURATION {
            effects[n].used = USE_EMPTY;
            map[map_index].flags &= !MF_GFX_GMAGIC;
        } else {
            let duration = effects[n].duration;
            map[map_index].flags &= !MF_GFX_GMAGIC;
            map[map_index].flags |= u64::from(duration / 2) << 48;
        }
    }

    /// Type 7: Caster magic
    /// Handle effect type 7: caster magic animation
    ///
    /// Updates caster-magic graphic flags and expires the effect after the
    /// configured duration.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `effects` - Effect table.
    fn handle_effect_type_7(
        map: &mut [core::types::Map],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration += 1;

        let map_index =
            effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

        if effects[n].duration == Self::EFFECT_MAGIC_DURATION {
            effects[n].used = USE_EMPTY;
            map[map_index].flags &= !MF_GFX_CMAGIC;
        } else {
            let duration = effects[n].duration;
            map[map_index].flags &= !MF_GFX_CMAGIC;
            map[map_index].flags |= u64::from(duration / 2) << 51;
        }
    }

    /// Type 8: Respawn mist
    /// Handle effect type 8: respawn mist
    ///
    /// Handles the visual respawn mist effect and, at mid-life, may spawn
    /// the NPC via the populate helper when the tile becomes available.
    fn handle_effect_type_8(gs: &mut GameState, n: usize) {
        gs.effects[n].duration += 1;
        let duration = gs.effects[n].duration;
        let map_index =
            gs.effects[n].data[0] as usize + gs.effects[n].data[1] as usize * SERVER_MAPX as usize;

        if duration == Self::EFFECT_DEATH_MIST_DURATION {
            gs.effects[n].used = USE_EMPTY;
            gs.map[map_index].flags &= !MF_GFX_DEATH;
        } else {
            gs.map[map_index].flags &= !MF_GFX_DEATH;
            gs.map[map_index].flags |= u64::from(duration / 2) << 40;

            if duration == Self::EFFECT_DEATH_MIST_MIDPOINT {
                gs.map[map_index].flags &= !u64::from(MF_MOVEBLOCK);

                let char_template_idx = gs.effects[n].data[2] as usize;

                // Port of `svr_effect.c`: only reschedule the respawn timer if spawning
                // failed (e.g., tile became blocked again). If spawning succeeded, let
                // the mist animation finish and then expire normally.
                let spawned = populate::pop_create_char(gs, char_template_idx, true).is_some();

                if !spawned {
                    let respawn_flag = (gs.character_templates[char_template_idx].flags
                        & CharacterFlags::Respawn.bits())
                        != 0;

                    // `data[3]` tracks how many times this slot has been rescheduled
                    // (type 8 -> 2 -> 8 ...) because the spawn tile stayed blocked.
                    // Without a cap, a permanently-blocked tile holds this effect
                    // slot forever.
                    let retry_count = gs.effects[n].data[3] + 1;

                    if respawn_flag && retry_count <= Self::MAX_RESPAWN_RETRIES {
                        gs.effects[n].data[3] = retry_count;
                        gs.effects[n].effect_type = 2;
                        gs.effects[n].duration = (TICKS * 60 * 5) as u32;
                        gs.map[map_index].flags &= !MF_GFX_DEATH;
                    } else {
                        if respawn_flag {
                            log::warn!(
                                "handle_effect_type_8: giving up on respawn for template {} at ({},{}) after {} retries; tile stayed blocked",
                                char_template_idx,
                                gs.effects[n].data[0],
                                gs.effects[n].data[1],
                                retry_count - 1,
                            );
                        }
                        gs.effects[n].used = USE_EMPTY;
                    }
                }
            }
        }
    }

    /// Type 9: Controlled item animation with optional monster creation
    /// Handle effect type 9: controlled item animation / optional spawn
    ///
    /// Animates an item and, when complete, optionally creates a monster
    /// at the item's location and removes the item.
    fn handle_effect_type_9(gs: &mut GameState, n: usize) {
        gs.effects[n].duration -= 1;
        let in_id = gs.effects[n].data[0] as usize;
        let dur_even = (gs.effects[n].duration & 1) == 0;

        if dur_even {
            gs.items[in_id].status[1] += 1;
        }

        let duration_zero = gs.effects[n].duration == 0;
        if duration_zero {
            let x = gs.items[in_id].x;
            let y = gs.items[in_id].y;

            let map_index = x as usize + y as usize * SERVER_MAPX as usize;
            gs.map[map_index].it = 0;

            let spawn_template = gs.effects[n].data[1];
            if spawn_template != 0 {
                if let Some(cn) = populate::pop_create_char(gs, spawn_template as usize, false) {
                    God::drop_char(gs, cn, x as usize, y as usize);
                    gs.characters[cn].dir = DX_RIGHTUP;
                    player::commands::plr_reset_status(&mut gs.characters, cn);
                } else {
                    log::warn!(
                        "handle_effect_type_9: failed to spawn monster (template {}) at ({},{})",
                        spawn_template,
                        x,
                        y
                    );
                }
            }

            gs.effects[n].used = USE_EMPTY;
            gs.items[in_id].used = USE_EMPTY;
        }
    }

    /// Type 10: Respawn object
    /// Handle effect type 10: respawn object
    ///
    /// Attempts to respawn a map object (item) after a delay. If the tile is
    /// blocked (e.g. beams present) the respawn is rescheduled.
    fn handle_effect_type_10(gs: &mut GameState, n: usize) {
        let duration = gs.effects[n].duration;
        if duration > 0 {
            gs.effects[n].duration -= 1;
        } else {
            let drop_x = gs.effects[n].data[0] as usize;
            let drop_y = gs.effects[n].data[1] as usize;
            let map_index = drop_x + drop_y * SERVER_MAPX as usize;
            let item_template = gs.effects[n].data[2] as usize;
            // `data[3]` tracks retries so a permanently-blocked/beamed tile
            // (or a full item table) doesn't hold this slot forever.
            let retry_count = gs.effects[n].data[3];

            if retry_count >= Self::MAX_RESPAWN_RETRIES {
                log::warn!(
                    "handle_effect_type_10: giving up on object respawn (template {}) at ({},{}) after {} retries",
                    item_template,
                    drop_x,
                    drop_y,
                    retry_count,
                );
                gs.effects[n].used = USE_EMPTY;
                return;
            }

            // Check if object isn't allowed to respawn (supporting beams for mine)
            if Self::check_surrounding_beams(&gs.map, &gs.items, map_index) {
                gs.effects[n].data[3] = retry_count + 1;
                gs.effects[n].duration = (TICKS * 60 * 15) as u32;
                return;
            }

            let in2 = gs.map[map_index].it;
            gs.map[map_index].it = 0;

            let in_id = God::create_item(
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                item_template,
            );

            if let Some(in_id) = in_id {
                let drop_success = God::drop_item(
                    &mut gs.map,
                    &mut gs.items,
                    &gs.characters,
                    &gs.globals,
                    &mut gs.see_map,
                    &mut gs.vis,
                    in_id,
                    drop_x,
                    drop_y,
                );

                if !drop_success {
                    gs.effects[n].data[3] = retry_count + 1;
                    gs.effects[n].duration = (TICKS * 60) as u32;
                    gs.items[in_id].used = USE_EMPTY;
                    gs.map[map_index].it = in2;
                } else {
                    gs.effects[n].used = USE_EMPTY;
                    if in2 != 0 {
                        gs.items[in2 as usize].used = USE_EMPTY;
                    }
                    reset_go(
                        &gs.map,
                        &mut gs.see_map,
                        &mut gs.vis,
                        drop_x as i32,
                        drop_y as i32,
                    );
                }
            } else {
                log::warn!(
                    "handle_effect_type_10: item table full, could not respawn object (template {}) at ({},{}); retry {}",
                    item_template,
                    drop_x,
                    drop_y,
                    retry_count + 1,
                );
                gs.effects[n].data[3] = retry_count + 1;
                gs.effects[n].duration = (TICKS * 60) as u32;
                gs.map[map_index].it = in2;
            }
        }
    }

    /// Type 11: Remove queued spell flags
    /// Handle effect type 11: queued-spell flag remover
    ///
    /// Clears queued-spell flags on the target character when the effect
    /// duration elapses.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `effects` - Effect table.
    fn handle_effect_type_11(
        characters: &mut [core::types::Character],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration -= 1;

        if effects[n].duration < 1 {
            effects[n].used = USE_EMPTY;

            let co = effects[n].data[0] as usize;
            let mask = !effects[n].data[1];
            characters[co].data[96] &= mask as i32;
        }
    }

    /// Type 12: Death mist (alternative)
    /// Handle effect type 12: alternative death mist
    ///
    /// Similar to type 3 but used for alternative death-mist sequences; it
    /// increments the animation and clears map flags on completion.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `effects` - Effect table.
    fn handle_effect_type_12(
        map: &mut [core::types::Map],
        effects: &mut [core::types::Effect],
        n: usize,
    ) {
        effects[n].duration += 1;

        let map_index =
            effects[n].data[0] as usize + effects[n].data[1] as usize * SERVER_MAPX as usize;

        if effects[n].duration == Self::EFFECT_DEATH_MIST_DURATION {
            effects[n].used = USE_EMPTY;
            map[map_index].flags &= !MF_GFX_DEATH;
        } else {
            let duration = effects[n].duration;
            map[map_index].flags &= !MF_GFX_DEATH;
            map[map_index].flags |= u64::from(duration / 2) << 40;
        }
    }

    /// Port of `fx_add_effect` from `svr_effect.cpp`
    ///
    /// # Arguments
    ///
    /// * `effects` - Effect table.
    /// * `effect_type` - Value passed to `fx_add_effect`.
    /// * `duration` - Value passed to `fx_add_effect`.
    /// * `d1` - Value passed to `fx_add_effect`.
    /// * `d2` - Value passed to `fx_add_effect`.
    /// * `d3` - Value passed to `fx_add_effect`.
    ///
    /// # Returns
    ///
    /// * `Some` value when `fx_add_effect` produces one, otherwise `None`.
    pub fn fx_add_effect(
        effects: &mut [core::types::Effect],
        effect_type: i32,
        duration: i32,
        d1: i32,
        d2: i32,
        d3: i32,
    ) -> Option<usize> {
        for (i, effect) in effects[1..MAXEFFECT].iter_mut().enumerate() {
            if effect.used == USE_EMPTY {
                effect.used = USE_ACTIVE;
                effect.effect_type = effect_type as u8;
                effect.duration = duration as u32;
                effect.flags = 0;
                // Slots are recycled: clear leftover data (e.g. a death mist's
                // killer id in data[3]) so it isn't read as a respawn retry count.
                effect.data = [0; 10];
                effect.data[0] = d1 as u32;
                effect.data[1] = d2 as u32;
                effect.data[2] = d3 as u32;
                return Some(i + 1);
            }
        }
        None
    }

    // Helper functions

    /// Find a nearby map cell suitable for dropping items.
    ///
    /// Scans a set of offsets around `base_map_index` returning the first
    /// index where `can_drop` returns true. Returns `0` when none found.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    fn find_drop_position(map: &[core::types::Map], base_map_index: usize) -> usize {
        let offsets = [
            0,
            1,
            -1,
            SERVER_MAPX,
            -SERVER_MAPX,
            1 + SERVER_MAPX,
            1 - SERVER_MAPX,
            -1 + SERVER_MAPX,
            -1 - SERVER_MAPX,
            2,
            -2,
            2 * SERVER_MAPX,
            -2 * SERVER_MAPX,
            2 + SERVER_MAPX,
            2 - SERVER_MAPX,
            -2 + SERVER_MAPX,
            -2 - SERVER_MAPX,
            1 + 2 * SERVER_MAPX,
            1 - 2 * SERVER_MAPX,
            -1 + 2 * SERVER_MAPX,
            -1 - 2 * SERVER_MAPX,
            2 + 2 * SERVER_MAPX,
            2 - 2 * SERVER_MAPX,
            -2 + 2 * SERVER_MAPX,
            -2 - 2 * SERVER_MAPX,
        ];

        for offset in offsets.iter() {
            let m = (base_map_index as i32 + offset) as usize;
            if Self::can_drop(map, m) {
                return m;
            }
        }

        0
    }

    /// Create a grave/tomb at `map_index` for character `co` if items/gold exist.
    ///
    /// If the character has items or gold the tile is reserved and an effect
    /// is added to create a tombstone. Otherwise items are destroyed and the
    /// character slot may be freed or scheduled for respawn.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `character_templates` - Character template table.
    /// * `effects` - Effect table.
    fn handle_grave_creation(
        map: &mut [core::types::Map],
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        character_templates: &[core::types::Character],
        effects: &mut [core::types::Effect],
        map_index: usize,
        co: usize,
        killer_cn: i32,
    ) {
        let ch = characters[co];
        let mut has_items = false;

        for z in 0..40 {
            if ch.item[z] != 0 {
                has_items = true;
                break;
            }
        }

        if !has_items {
            for z in 0..20 {
                if ch.worn[z] != 0 {
                    has_items = true;
                    break;
                }
            }
        }

        if ch.citem != 0 {
            has_items = true;
        }

        let has_gold = ch.gold != 0;

        if has_items || has_gold {
            let fn_idx = Self::fx_add_effect(
                effects,
                4,
                0,
                (map_index % SERVER_MAPX as usize) as i32,
                (map_index / SERVER_MAPX as usize) as i32,
                co as i32,
            );

            if let Some(fn_idx) = fn_idx {
                // Only block the tile once the tombstone effect that will
                // eventually clear it has actually been scheduled.
                map[map_index].flags |= u64::from(MF_MOVEBLOCK);
                effects[fn_idx].data[3] = killer_cn as u32;
            } else {
                log::warn!(
                    "handle_grave_creation: effect table full, could not schedule tombstone for corpse {}; destroying items instead",
                    co
                );
                Self::finalize_corpse_without_grave(
                    items,
                    characters,
                    character_templates,
                    effects,
                    co,
                );
            }
        } else {
            Self::finalize_corpse_without_grave(
                items,
                characters,
                character_templates,
                effects,
                co,
            );
        }
    }

    /// Destroys a corpse's items and either frees or reschedules its respawn.
    ///
    /// Used both when a corpse has nothing worth a grave, and as the
    /// fallback when a grave/tombstone effect fails to schedule.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `character_templates` - Character template table.
    /// * `effects` - Effect table.
    /// * `co` - Corpse character id.
    fn finalize_corpse_without_grave(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        character_templates: &[core::types::Character],
        effects: &mut [core::types::Effect],
        co: usize,
    ) {
        let temp = characters[co].temp as usize;

        God::destroy_items(items, characters, co);

        characters[co].used = USE_EMPTY;

        let co_flags = characters[co].flags;
        let co_name = characters[co].get_name().to_owned();

        if temp != 0 && (co_flags & CharacterFlags::Respawn.bits()) != 0 {
            let tx = i32::from(character_templates[temp].x);
            let ty = i32::from(character_templates[temp].y);

            if temp == 189 || temp == 561 {
                Self::fx_add_effect(
                    effects,
                    2,
                    (TICKS as u32 * 60 * 20 + helpers::random_mod(TICKS as u32 * 60 * 5)) as i32,
                    tx,
                    ty,
                    temp as i32,
                );
            } else {
                Self::fx_add_effect(
                    effects,
                    2,
                    (TICKS as u32 * 60 * 4 + helpers::random_mod(TICKS as u32 * 60)) as i32,
                    tx,
                    ty,
                    temp as i32,
                );
            }

            log::info!("Respawn {} ({}): YES", co, co_name);
        } else {
            log::info!("Respawn {} ({}): NO", co, co_name);
        }
    }

    /// Check the neighborhood of `map_index` for active beam items.
    ///
    /// Returns `true` if any nearby tile contains an active beam item (used
    /// to prevent object respawn in beam-protected areas).
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    fn check_surrounding_beams(
        map: &[core::types::Map],
        items: &[core::types::Item],
        map_index: usize,
    ) -> bool {
        let offsets = [
            0,
            -1,
            1,
            -SERVER_MAPX,
            SERVER_MAPX,
            -2,
            2,
            -2 * SERVER_MAPX,
            2 * SERVER_MAPX,
            -1 + SERVER_MAPX,
            1 + SERVER_MAPX,
            -1 - SERVER_MAPX,
            1 - SERVER_MAPX,
            -2 + SERVER_MAPX,
            2 + SERVER_MAPX,
            -2 - SERVER_MAPX,
            2 - SERVER_MAPX,
            -1 + 2 * SERVER_MAPX,
            1 + 2 * SERVER_MAPX,
            -1 - 2 * SERVER_MAPX,
            1 - 2 * SERVER_MAPX,
            -2 + 2 * SERVER_MAPX,
            2 + 2 * SERVER_MAPX,
            -2 - 2 * SERVER_MAPX,
            2 - 2 * SERVER_MAPX,
        ];

        let map_len = map.len();
        for offset in offsets.iter() {
            let m = (map_index as i32 + offset) as usize;
            if m < map_len {
                let it = map[m].it;
                if Self::is_beam(items, it as usize) {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::with_test_gs;
    use core::constants::MAXITEM;

    #[test]
    fn visual_only_death_mist_skips_grave_creation_and_clears_at_expiry() {
        with_test_gs(|gs| {
            let x = 10;
            let y = 10;
            let map_index = x + y * SERVER_MAPX as usize;
            let effect_id =
                EffectManager::fx_add_effect(&mut gs.effects, 3, 0, x as i32, y as i32, 0)
                    .expect("death mist effect slot");

            gs.effects[effect_id].duration = EffectManager::EFFECT_DEATH_MIST_MIDPOINT - 1;
            EffectManager::handle_effect_type_3(gs, effect_id);

            assert_eq!(gs.effects[effect_id].effect_type, 3);
            assert_eq!(gs.effects[effect_id].used, USE_ACTIVE);
            assert_eq!(gs.map[map_index].flags & u64::from(MF_MOVEBLOCK), 0);
            assert!(
                gs.effects
                    .iter()
                    .all(|effect| effect.used == USE_EMPTY || effect.effect_type != 4)
            );

            gs.effects[effect_id].duration = EffectManager::EFFECT_DEATH_MIST_DURATION - 1;
            EffectManager::handle_effect_type_3(gs, effect_id);

            assert_eq!(gs.effects[effect_id].used, USE_EMPTY);
            assert_eq!(gs.map[map_index].flags & MF_GFX_DEATH, 0);
        });
    }

    #[test]
    fn corpse_death_mist_still_starts_tombstone_creation() {
        with_test_gs(|gs| {
            let co = 2;
            let x = 10;
            let y = 10;
            let map_index = x + y * SERVER_MAPX as usize;
            gs.characters[co].used = USE_ACTIVE;
            gs.characters[co].flags = CharacterFlags::Body.bits();
            gs.characters[co].x = x as i16;
            gs.characters[co].y = y as i16;
            gs.characters[co].gold = 100;
            gs.map[map_index].ch = co as u32;

            let effect_id =
                EffectManager::fx_add_effect(&mut gs.effects, 3, 0, x as i32, y as i32, co as i32)
                    .expect("death mist effect slot");
            gs.effects[effect_id].duration = EffectManager::EFFECT_DEATH_MIST_MIDPOINT - 1;

            EffectManager::handle_effect_type_3(gs, effect_id);

            assert_eq!(gs.map[map_index].ch, 0);
            assert_ne!(gs.map[map_index].flags & u64::from(MF_MOVEBLOCK), 0);
            assert!(gs.effects.iter().any(|effect| {
                effect.used == USE_ACTIVE && effect.effect_type == 4 && effect.data[2] == co as u32
            }));
        });
    }

    /// Regression test: `handle_grave_creation` used to flip `MF_MOVEBLOCK`
    /// before checking whether the tombstone effect actually got scheduled,
    /// so an exhausted effect table left the tile permanently blocked.
    #[test]
    fn grave_creation_cleans_up_corpse_when_effect_table_is_full() {
        with_test_gs(|gs| {
            let co = 2;
            let x = 10;
            let y = 10;
            let map_index = x + y * SERVER_MAPX as usize;
            gs.characters[co].used = USE_ACTIVE;
            gs.characters[co].gold = 100; // would normally warrant a grave

            for effect in &mut gs.effects[1..MAXEFFECT] {
                effect.used = USE_ACTIVE;
            }

            EffectManager::handle_grave_creation(
                &mut gs.map,
                &mut gs.items,
                &mut gs.characters,
                &gs.character_templates,
                &mut gs.effects,
                map_index,
                co,
                0,
            );

            assert_eq!(gs.map[map_index].flags & u64::from(MF_MOVEBLOCK), 0);
            assert_eq!(gs.characters[co].used, USE_EMPTY);
        });
    }

    /// Regression test: `handle_effect_type_4` used to leave the corpse
    /// character `used == USE_ACTIVE` forever when the item table was full,
    /// since there was no `else` branch on `God::create_item` failure.
    #[test]
    fn tombstone_finalize_cleans_up_corpse_when_item_table_is_full() {
        with_test_gs(|gs| {
            let co = 2;
            let x = 10;
            let y = 10;
            gs.characters[co].used = USE_ACTIVE;
            gs.characters[co].flags = CharacterFlags::Body.bits();
            gs.characters[co].x = x as i16;
            gs.characters[co].y = y as i16;

            for item in &mut gs.items[1..MAXITEM] {
                item.used = USE_ACTIVE;
            }

            let effect_id = EffectManager::fx_add_effect(&mut gs.effects, 4, 0, x, y, co as i32)
                .expect("tombstone effect slot");
            gs.effects[effect_id].duration = EffectManager::EFFECT_TOMBSTONE_DURATION - 1;

            EffectManager::handle_effect_type_4(gs, effect_id);

            assert_eq!(gs.effects[effect_id].used, USE_EMPTY);
            assert_eq!(gs.characters[co].used, USE_EMPTY);
        });
    }

    /// Regression test: the type-8 respawn mist used to reschedule itself
    /// (type 8 -> 2 -> 8 ...) forever when the spawn tile stayed blocked,
    /// holding its effect slot indefinitely.
    #[test]
    fn respawn_mist_gives_up_after_max_retries_when_tile_stays_blocked() {
        with_test_gs(|gs| {
            let template_idx = 5;
            gs.character_templates[template_idx].flags = CharacterFlags::Respawn.bits();

            // Force `pop_create_char` to fail every time (no free character slot).
            for character in &mut gs.characters[1..core::constants::MAXCHARS] {
                character.used = USE_ACTIVE;
            }

            let effect_id =
                EffectManager::fx_add_effect(&mut gs.effects, 8, 0, 10, 10, template_idx as i32)
                    .expect("respawn mist effect slot");
            gs.effects[effect_id].data[3] = EffectManager::MAX_RESPAWN_RETRIES;
            gs.effects[effect_id].duration = EffectManager::EFFECT_DEATH_MIST_MIDPOINT - 1;

            EffectManager::handle_effect_type_8(gs, effect_id);

            assert_eq!(gs.effects[effect_id].used, USE_EMPTY);
        });
    }

    /// Regression test: the type-10 object respawn used to reschedule
    /// itself forever (beam-blocked tile, or a full item table retried every
    /// tick) instead of giving up after enough retries.
    #[test]
    fn respawn_object_gives_up_after_max_retries() {
        with_test_gs(|gs| {
            let effect_id = EffectManager::fx_add_effect(&mut gs.effects, 10, 0, 10, 10, 999)
                .expect("respawn object effect slot");
            gs.effects[effect_id].data[3] = EffectManager::MAX_RESPAWN_RETRIES;
            gs.effects[effect_id].duration = 0;

            EffectManager::handle_effect_type_10(gs, effect_id);

            assert_eq!(gs.effects[effect_id].used, USE_EMPTY);
        });
    }

    /// Regression test: a recycled slot kept the previous effect's data[3]
    /// (death mist killer id), so mine-wall respawns started past the retry
    /// cap and were silently dropped instead of rebuilding the wall.
    #[test]
    fn fx_add_effect_clears_stale_data_from_recycled_slot() {
        with_test_gs(|gs| {
            let effect_id =
                EffectManager::fx_add_effect(&mut gs.effects, 3, 0, 1, 2, 3).expect("effect slot");
            gs.effects[effect_id].data[3] = 4000;
            gs.effects[effect_id].used = USE_EMPTY;

            let reused = EffectManager::fx_add_effect(&mut gs.effects, 10, 100, 10, 10, 332)
                .expect("effect slot");

            assert_eq!(reused, effect_id);
            assert_eq!(gs.effects[reused].data, [10, 10, 332, 0, 0, 0, 0, 0, 0, 0]);
        });
    }
}
