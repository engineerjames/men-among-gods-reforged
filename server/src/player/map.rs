use core::{
    constants::{
        CMAGIC, CharacterFlags, DANGER_GLYPH_MASK, DEATH, DangerGlyph, EMAGIC, GMAGIC, INFRARED,
        INJURED, INJURED1, INJURED2, INVIS, IS_GRAVE, ISCHAR, ISITEM, ISUSABLE, ItemFlags,
        MF_GFX_CMAGIC, MF_GFX_DEATH, MF_GFX_EMAGIC, MF_GFX_GMAGIC, MF_GFX_INJURED, MF_GFX_INJURED1,
        MF_GFX_INJURED2, MF_GFX_TOMB, MF_UWATER, SERVER_MAPX, SERVER_MAPY, STONED, STUNNED, TILEX,
        TILEY, TOMB, UWATER, VISI_CENTER, VISI_STRIDE,
    },
    logout_reasons::LogoutReason,
    server_commands::ServerCommandType,
};

use crate::{
    driver,
    game_state::GameState,
    helpers,
    player::{
        connection::plr_logout,
        update::{self, PlayerUpdateCtx},
    },
    server::ServerPlayer,
};

/// Item template IDs whose wearers are exempt from `MF_NOMAGIC` zones.
const NOMAGIC_EXEMPT_ITEMS: [u16; 2] = [466, 481];

/// Contiguous server map flags for injury overlays (bits 32..=34 -> client bits 0..=2).
const MF_GFX_INJURED_MASK: u64 = MF_GFX_INJURED | MF_GFX_INJURED1 | MF_GFX_INJURED2;

/// Contiguous server map flags for tomb/death/magic overlays (bits 35..=53 -> client bits 12..=30).
const MF_GFX_SHIFTED_MASK: u64 =
    MF_GFX_TOMB | MF_GFX_DEATH | MF_GFX_EMAGIC | MF_GFX_GMAGIC | MF_GFX_CMAGIC;

const _: () = {
    assert!((MF_GFX_INJURED >> 32) as u32 == INJURED);
    assert!((MF_GFX_INJURED1 >> 32) as u32 == INJURED1);
    assert!((MF_GFX_INJURED2 >> 32) as u32 == INJURED2);
    assert!((MF_GFX_TOMB >> 23) as u32 == TOMB);
    assert!((MF_GFX_DEATH >> 23) as u32 == DEATH);
    assert!((MF_GFX_EMAGIC >> 23) as u32 == EMAGIC);
    assert!((MF_GFX_GMAGIC >> 23) as u32 == GMAGIC);
    assert!((MF_GFX_CMAGIC >> 23) as u32 == CMAGIC);
};

/// Linear index into `GameState::map` / `WorldView::map` for `(x, y)`.
#[inline]
fn map_index(x: i32, y: i32) -> usize {
    (x as usize) + (y as usize) * SERVER_MAPX as usize
}

/// Client-side map tile
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CMap {
    // for background
    pub ba_sprite: i16, // background image
    pub light: u8,
    /// Perception-adjusted daylight reaching the tile (light without sources).
    pub ambient: u8,
    pub flags: u32,
    pub flags2: u32,

    // for character
    pub ch_sprite: i16, // basic sprite of character
    pub ch_status2: u8,
    pub ch_status: u8, // what the character is doing, animation-wise
    pub ch_speed: u8,  // speed of animation (movement/turn frames)
    pub ch_aspeed: u8, // speed of attack/misc-action animation
    pub ch_nr: u16,
    pub ch_id: u16,
    pub ch_proz: u8, // health in percent

    // for item
    pub it_sprite: i16, // basic sprite of item
    pub it_status: u8,  // for items with animation (burning torches etc)
}

/// Mirrors the NPC driver's on-sight aggro rule: `data[43..47]` lists the
/// groups `target` is friendly with, and it attacks anyone not on that list.
fn npc_aggroes_on_sight(viewer: &core::types::Character, target: &core::types::Character) -> bool {
    if target.data[43] == 0 {
        return false;
    }

    let viewer_group = viewer.data[core::constants::CHD_GROUP];
    let viewer_is_friendly_player = viewer.flags & CharacterFlags::Player.bits() != 0
        || viewer.temp == core::constants::CT_COMPANION as u16;
    !target.data[43..47].iter().any(|&entry| {
        entry != 0 && (entry == viewer_group || (entry == 65536 && viewer_is_friendly_player))
    })
}

/// Whether `target` is currently fighting `viewer` or has it on its kill list.
fn npc_targets_viewer(
    viewer_cn: usize,
    viewer: &core::types::Character,
    target: &core::types::Character,
) -> bool {
    if target.attack_cn as usize == viewer_cn {
        return true;
    }
    let idx = viewer_cn as i32 | (helpers::char_id(viewer) << 16);
    target.data[80..92].contains(&idx)
}

/// Classifies a visible NPC relative to the viewing character.
///
/// Players, merchants, and bodies never receive a danger glyph. NPCs are
/// classified from their rank difference rather than transient combat state,
/// so the nameplate remains stable while the target is visible. NPCs that
/// neither attack the viewer on sight nor are currently targeting it get no glyph.
fn danger_glyph_for(
    viewer_cn: usize,
    viewer: &core::types::Character,
    target: &core::types::Character,
) -> DangerGlyph {
    if target.flags
        & (CharacterFlags::Player.bits()
            | CharacterFlags::Merchant.bits()
            | CharacterFlags::Body.bits())
        != 0
    {
        return DangerGlyph::None;
    }

    if !npc_aggroes_on_sight(viewer, target) && !npc_targets_viewer(viewer_cn, viewer, target) {
        return DangerGlyph::None;
    }

    let viewer_rank = core::ranks::points2rank(viewer.points_tot.max(0) as u32) as i32;
    let target_rank = core::ranks::points2rank(target.points_tot.max(0) as u32) as i32;
    DangerGlyph::from_rank_delta(target_rank - viewer_rank)
}

/// Port of `plr_map_remove` from `svr_act.cpp`
///
/// Removes a character from the world map tile and clears any transient
/// references associated with that tile (to_ch, step-action items, lights).
/// It also undoes light contributions for the character and clears step
/// drivers for stepped-on items when appropriate.
///
/// # Arguments
/// * `gs` - Active game state used to update map occupancy and lighting.
/// * `cn` - Character index to remove from the map
pub fn plr_map_remove(gs: &mut GameState, cn: usize) {
    let (x, y, tox, toy, light, is_body) = {
        let ch = &gs.characters[cn];
        (
            i32::from(ch.x),
            i32::from(ch.y),
            i32::from(ch.tox),
            i32::from(ch.toy),
            ch.light,
            (ch.flags & CharacterFlags::Body.bits()) != 0,
        )
    };
    let m = map_index(x, y);
    let to_m = map_index(tox, toy);

    // Only release slots this character actually holds. `check_valid` relocates
    // a character whose tile is owned by someone else; clearing unconditionally
    // would evict that rightful occupant and leave its tile looking empty.
    if gs.map[m].ch == cn as u32 {
        gs.map[m].ch = 0;
    }
    if gs.map[to_m].to_ch == cn as u32 {
        gs.map[to_m].to_ch = 0;
    }
    if light != 0 {
        gs.do_add_light(x, y, -i32::from(light));
    }
    if !is_body {
        let in_id = gs.map[m].it;
        if in_id != 0 {
            let has_step_action =
                (gs.items[in_id as usize].flags & ItemFlags::IF_STEPACTION.bits()) != 0;
            if has_step_action {
                driver::step_driver_remove(gs, cn, in_id as usize);
            }
        }
    }
}

/// Relocates `cn` after a step-action driver redirects or bounces them off
/// `from_m`, clearing active actions and restoring map occupancy and light at
/// `(dest_x, dest_y)`.
fn relocate_after_step(gs: &mut GameState, cn: usize, from_m: usize, dest_x: i32, dest_y: i32) {
    gs.map[from_m].to_ch = 0;

    let light = {
        let ch = &mut gs.characters[cn];
        ch.x = dest_x as i16;
        ch.y = dest_y as i16;
        ch.use_nr = 0;
        ch.skill_nr = 0;
        ch.attack_cn = 0;
        ch.goto_x = 0;
        ch.goto_y = 0;
        ch.misc_action = 0;
        ch.light
    };

    gs.map[map_index(dest_x, dest_y)].ch = cn as u32;

    if light != 0 {
        gs.do_add_light(dest_x, dest_y, i32::from(light));
    }
}

/// Port of `plr_map_set` from `svr_act.cpp`
///
/// Places a character on the map and handles tile interactions that occur
/// on arrival. This checks for step-action items (calling the step driver),
/// taverns (triggering logout/tavern logic), "no magic" zones (removing
/// spells and flagging the character), death traps (killing the character),
/// and finally notifies nearby clients of the character's presence.
///
/// The function will also restore the character to a previous tile when
/// teleport/step-driver returns special values, and updates lighting.
///
/// # Arguments
/// * `gs` - Active game state used for map transitions and tile effects.
/// * `cn` - Character index to place on the map
pub fn plr_map_set(gs: &mut GameState, cn: usize) {
    let (x, y, flags, light) = {
        let ch = &gs.characters[cn];
        (i32::from(ch.x), i32::from(ch.y), ch.flags, ch.light)
    };

    let m = map_index(x, y);
    let is_body = (flags & CharacterFlags::Body.bits()) != 0;
    let is_player = (flags & CharacterFlags::Player.bits()) != 0;

    if !is_body {
        // Check for step action
        let in_id = gs.map[m].it;
        if in_id != 0 {
            let has_step_action =
                (gs.items[in_id as usize].flags & ItemFlags::IF_STEPACTION.bits()) != 0;

            if has_step_action {
                // Call step_driver and handle return values per original C++ logic
                let mut ret = driver::step_driver(gs, cn, in_id as usize);

                if ret == 1 {
                    let (cx, cy, frx, fry) = {
                        let ch = &gs.characters[cn];
                        (
                            i32::from(ch.x),
                            i32::from(ch.y),
                            i32::from(ch.frx),
                            i32::from(ch.fry),
                        )
                    };
                    let nx = cx + (cx - frx);
                    let ny = cy + (cy - fry);

                    let in_bounds =
                        (0..SERVER_MAPX).contains(&nx) && (0..SERVER_MAPY).contains(&ny);
                    if in_bounds && gs.map[map_index(nx, ny)].ch == 0 {
                        relocate_after_step(gs, cn, m, nx, ny);
                        return;
                    }
                    // Occupied or out-of-bounds push-through falls back to bouncing
                    // the character to `(frx, fry)`, matching legacy `svr_act.cpp`.
                    ret = -1;
                }

                if ret == -1 {
                    let (frx, fry) = (
                        i32::from(gs.characters[cn].frx),
                        i32::from(gs.characters[cn].fry),
                    );
                    relocate_after_step(gs, cn, m, frx, fry);
                    return;
                }

                if ret == 2 {
                    // TELEPORT_SUCCESS: just add light and return
                    let (tx, ty, current_light) = {
                        let ch = &gs.characters[cn];
                        (i32::from(ch.x), i32::from(ch.y), ch.light)
                    };

                    if current_light != 0 {
                        gs.do_add_light(tx, ty, i32::from(current_light));
                    }
                    return;
                }
            }
        }

        // Check for tavern
        let is_tavern = (gs.map[m].flags & u64::from(core::constants::MF_TAVERN)) != 0;

        if is_tavern && is_player {
            gs.characters[cn].tavern_x = gs.characters[cn].x as u16;
            gs.characters[cn].tavern_y = gs.characters[cn].y as u16;

            log::info!("Character {} entered tavern", cn);

            let player_id = gs.characters[cn].player;
            plr_logout(gs, cn, player_id as usize, LogoutReason::Tavern);
            return;
        }

        // Check for no magic zone, respect items that exempt char from nomagic
        let is_nomagic = (gs.map[m].flags & u64::from(core::constants::MF_NOMAGIC)) != 0;
        let exempt_from_nomagic = NOMAGIC_EXEMPT_ITEMS
            .iter()
            .any(|&item_temp| gs.char_wears_item(cn, item_temp));

        if is_nomagic && !exempt_from_nomagic {
            // Match original behavior: only apply/remove spells and log once
            // when entering a no-magic tile (i.e., on flag transition).
            if (gs.characters[cn].flags & CharacterFlags::NoMagic.bits()) == 0 {
                gs.characters[cn].flags |= CharacterFlags::NoMagic.bits();
                driver::remove_spells(gs, cn);
                gs.do_character_log(
                    cn,
                    core::types::FontColor::Red,
                    "You feel your magic fail.\n",
                );
            }
        } else if (gs.characters[cn].flags & CharacterFlags::NoMagic.bits()) != 0 {
            gs.characters[cn].flags &= !CharacterFlags::NoMagic.bits();
            gs.characters[cn].set_do_update_flags();
            gs.do_character_log(
                cn,
                core::types::FontColor::Red,
                "You feel your magic return.\n",
            );
        }
    }

    // Set character on map
    gs.map[m].ch = cn as u32;
    gs.map[m].to_ch = 0;

    if !is_body {
        if light != 0 {
            gs.do_add_light(x, y, i32::from(light));
        }

        // Check for death trap
        let is_deathtrap = (gs.map[m].flags & u64::from(core::constants::MF_DEATHTRAP)) != 0;

        if is_deathtrap {
            gs.do_character_log(
                cn,
                core::types::FontColor::Red,
                "You entered a Deathtrap!\n",
            );
            log::info!("Character {} entered a Deathtrap", cn);
            gs.do_character_killed(cn, 0, true);
            return;
        }

        if is_player {
            crate::quest_completion::record_location_visited(gs, cn);
        }
    }

    super::notify_character_tile(gs, cn);
}

/// Rebuilds the player's visible map (`smap`) and light-source list from the
/// shared world without touching any other player.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
///
/// # Panics
///
/// * Panics if the player's character index or a calculated map index is invalid.
pub fn plr_getmap(ctx: &mut PlayerUpdateCtx) {
    let cn = ctx.cn;
    let world = ctx.world;

    const YSCUT: i32 = 3;
    const YECUT: i32 = 1;
    const XSCUT: i32 = 2;
    const XECUT: i32 = 2;

    let viewer = &world.characters[cn];
    let ys = i32::from(viewer.y) - (TILEY as i32 / 2) + YSCUT;
    let ye = i32::from(viewer.y) + (TILEY as i32 / 2) - YECUT;
    let xs = i32::from(viewer.x) - (TILEX as i32 / 2) + XSCUT;
    let xe = i32::from(viewer.x) + (TILEX as i32 / 2) - XECUT;

    // Light depends on the viewer only through these values, so resolve them
    // once instead of re-reading the character on all ~5.8k tiles.
    let dlight = world.globals.dlight;
    let percept = i32::from(viewer.skill[core::skills::SK_PERCEPT][5]);
    let infrared = viewer.flags & CharacterFlags::Infrared.bits() != 0;
    let percept_scale = percept.min(10);
    let lighting_changed = ctx.player.last_dlight != dlight
        || ctx.player.last_percept != percept
        || ctx.player.last_infrared != infrared;

    let current_x = i32::from(viewer.x);
    let current_y = i32::from(viewer.y);
    ctx.can_see(
        current_x,
        current_y,
        current_x + 1,
        current_y + 1,
        update::VIEW_SIGHT_RADIUS,
    );

    let mut do_all = false;
    if ctx.player.vx != ctx.see.x || ctx.player.vy != ctx.see.y || ctx.player.visi != ctx.see.vis {
        ctx.player.vx = ctx.see.x;
        ctx.player.vy = ctx.see.y;
        ctx.player.visi = ctx.see.vis;
        do_all = true;
    }

    let empty_cmap = CMap {
        ba_sprite: core::constants::SPR_EMPTY as i16,
        ..CMap::default()
    };

    let empty_map = core::types::Map {
        sprite: core::constants::SPR_EMPTY,
        ..core::types::Map::default()
    };

    ctx.player.light_sources.clear();

    let mut n = (YSCUT * TILEX as i32 + XSCUT) as usize;
    let mut y = ys;
    while y < ye {
        let mut x = xs;
        while x < xe {
            // If we're outside the map, render the default empty tile and never touch map[]
            if x < 0 || y < 0 || x >= SERVER_MAPX || y >= SERVER_MAPY {
                let needs_update =
                    do_all || ctx.player.xmap[n] != empty_map || ctx.player.smap[n] != empty_cmap;
                if needs_update {
                    ctx.player.xmap[n] = empty_map;
                    ctx.player.smap[n] = empty_cmap;
                }

                x += 1;
                n += 1;
                continue;
            }

            let mi = map_index(x, y);

            let map_m = world.map[mi];
            if lighting_changed
                || do_all
                || map_m.it != 0
                || map_m.ch as usize != 0
                || ctx.player.xmap[n] != map_m
            {
                ctx.player.xmap[n] = map_m;
            } else {
                // Still need to advance indices
                x += 1;
                n += 1;
                continue;
            }

            collect_light_sources(
                world,
                &map_m,
                n,
                percept_scale,
                &mut ctx.player.light_sources,
            );

            let own_tile = map_m.ch as usize == cn;
            let tmp = update::tile_daylight(&map_m, dlight);
            let ambient = adjust_viewer_light(tmp, percept, percept_scale, infrared, own_tile);
            let light = adjust_viewer_light(
                std::cmp::max(i32::from(map_m.light), tmp),
                percept,
                percept_scale,
                infrared,
                own_tile,
            );
            let infra = light <= 5 && infrared;

            // no light, nothing visible
            if light == 0 {
                ctx.player.smap[n] = CMap {
                    flags: INVIS,
                    ..empty_cmap
                };
                x += 1;
                n += 1;
                continue;
            }

            // Scratch copy of just this tile; committed below. Cloning the
            // player's whole 6400-tile map here instead would cost ~180 KB of
            // memcpy per player per tick.
            let mut tile = ctx.player.smap[n];

            // Begin of flags
            tile.flags = 0;

            {
                let map_flags = map_m.flags;
                tile.flags |= ((map_flags & MF_GFX_INJURED_MASK) >> 32) as u32;
                tile.flags |= ((map_flags & MF_GFX_SHIFTED_MASK) >> 23) as u32;
                if map_flags & u64::from(MF_UWATER) != 0 {
                    tile.flags |= UWATER;
                }

                if infra {
                    tile.flags |= INFRARED;
                }

                // Low 32 bits of the raw map flags (MF_MOVEBLOCK, MF_INDOORS,
                // MF_TAVERN, etc.) forwarded verbatim so the client can key
                // rendering/effects off them; GFX_* bits (>=32) are dropped by
                // the truncation and are already surfaced via `tile.flags`
                // above.
                tile.flags2 = (map_flags as u32) & !DANGER_GLYPH_MASK;
                // Sight-blocking items (most walls) block light too; the
                // client traces light occlusion from this bit.
                let item = map_m.it as usize;
                if item != 0
                    && item < world.items.len()
                    && world.items[item].flags & ItemFlags::IF_SIGHTBLOCK.bits() != 0
                {
                    tile.flags2 |= core::constants::MF_SIGHTBLOCK;
                }

                let rel_x = x - current_x + VISI_CENTER;
                let rel_y = y - current_y + VISI_CENTER;
                let edge = VISI_STRIDE as i32 - 1;

                let visible = if rel_x <= 0 || rel_x >= edge || rel_y <= 0 || rel_y >= edge {
                    false
                } else {
                    let tmp_vis = rel_x as usize + rel_y as usize * VISI_STRIDE;
                    let see = &*ctx.see;
                    see.vis[tmp_vis] != 0
                        || see.vis[tmp_vis + VISI_STRIDE] != 0
                        || see.vis[tmp_vis - VISI_STRIDE] != 0
                        || see.vis[tmp_vis + 1] != 0
                        || see.vis[tmp_vis + 1 + VISI_STRIDE] != 0
                        || see.vis[tmp_vis + 1 - VISI_STRIDE] != 0
                        || see.vis[tmp_vis - 1] != 0
                        || see.vis[tmp_vis - 1 + VISI_STRIDE] != 0
                        || see.vis[tmp_vis - 1 - VISI_STRIDE] != 0
                };

                if !visible {
                    tile.flags |= INVIS;
                }

                // Raw adjusted light, clamped to the wire range; the client
                // derives darkness from it (see `core::lighting`).
                tile.light = core::lighting::clamp_wire_light(light);
                tile.ambient = core::lighting::clamp_wire_light(ambient);

                tile.ba_sprite = map_m.sprite as i16;

                // Begin of character
                let co = map_m.ch as usize;
                let tmp_see = if visible && co != 0 {
                    ctx.char_can_see(co)
                } else {
                    0
                };

                if tmp_see != 0 {
                    let char_co = &world.characters[co];
                    tile.flags2 |= danger_glyph_for(cn, viewer, char_co).bits();
                    if char_co.sprite_override != 0 {
                        tile.ch_sprite = char_co.sprite_override;
                    } else {
                        tile.ch_sprite = char_co.sprite as i16;
                    }
                    tile.ch_status = char_co.status as u8;
                    tile.ch_status2 = char_co.status2 as u8;
                    tile.ch_speed = char_co.speed as u8;
                    tile.ch_aspeed = char_co.future3[2] as u8;
                    tile.ch_nr = co as u16;
                    tile.ch_id = helpers::char_id(char_co) as u16;

                    if tmp_see <= 75 && char_co.hp[5] > 0 {
                        tile.ch_proz = (((char_co.a_hp + 5) / 10) / i32::from(char_co.hp[5])) as u8;
                    } else {
                        tile.ch_proz = 0;
                    }

                    tile.flags |= ISCHAR;

                    if char_co.stunned != 0 {
                        tile.flags |= STUNNED;
                    }

                    if char_co.flags & CharacterFlags::Stoned.bits() != 0 {
                        tile.flags |= STUNNED | STONED;
                    }
                } else {
                    // Just clear character flags
                    tile.ch_sprite = 0;
                    tile.ch_status = 0;
                    tile.ch_status2 = 0;
                    tile.ch_speed = 0;
                    tile.ch_aspeed = 0;
                    tile.ch_nr = 0;
                    tile.ch_id = 0;
                    tile.ch_proz = 0;
                }

                // Begin of item
                let item_on_m = if map_m.it == 0 {
                    None
                } else {
                    Some((map_m.it as usize, &world.items[map_m.it as usize]))
                };
                if map_m.fsprite != 0 {
                    tile.it_sprite = map_m.fsprite as i16;
                    tile.it_status = 0;
                } else if let Some((_, item)) = item_on_m.filter(|&(item_idx, item)| {
                    item.flags & (ItemFlags::IF_TAKE.bits() | ItemFlags::IF_HIDDEN.bits()) == 0
                        || (visible && ctx.char_can_see_item(item_idx) != 0)
                }) {
                    if item.active != 0 {
                        tile.it_sprite = item.sprite[1];
                        tile.it_status = item.status[1];
                    } else {
                        tile.it_sprite = item.sprite[0];
                        tile.it_status = item.status[0];
                    }

                    if item.flags & ItemFlags::IF_LOOK.bits() != 0
                        || item.flags & ItemFlags::IF_LOOKSPECIAL.bits() != 0
                    {
                        tile.flags |= ISITEM;
                    }

                    if item.flags & ItemFlags::IF_TAKE.bits() == 0
                        && item.flags & (ItemFlags::IF_USE.bits() | ItemFlags::IF_USESPECIAL.bits())
                            != 0
                    {
                        tile.flags |= ISUSABLE;
                    }

                    if item.temp == core::constants::IT_TOMBSTONE as u16 {
                        tile.flags |= IS_GRAVE;
                    }
                } else {
                    // Just clear item flags
                    tile.it_sprite = 0;
                    tile.it_status = 0;
                }
            }

            ctx.player.smap[n] = tile;

            x += 1;
            n += 1;
        }

        y += 1;
        n += (XSCUT + XECUT) as usize;
    }

    ctx.player.last_dlight = dlight;
    ctx.player.last_percept = percept;
    ctx.player.last_infrared = infrared;
}

/// Most light sources sent in one `SV_SETLIGHTSOURCES` packet.
const MAX_LIGHT_SOURCES: usize = 1024;

/// Applies the viewer's perception/infravision rules to a light value
/// (inline form of `calculate_light` plus the "see yourself" floor).
///
/// # Arguments
///
/// * `light` - Raw light value.
/// * `percept` - Viewer perception skill.
/// * `percept_scale` - `min(percept, 10)`.
/// * `infrared` - Whether the viewer has infravision.
/// * `own_tile` - Whether the tile holds the viewer.
///
/// # Returns
///
/// * Adjusted light in `0..=255`.
#[inline]
fn adjust_viewer_light(
    light: i32,
    percept: i32,
    percept_scale: i32,
    infrared: bool,
    own_tile: bool,
) -> i32 {
    let mut light = update::calculate_light_with(light, percept, percept_scale, infrared);
    if light == 0 && own_tile {
        light = 1;
    }
    light
}

/// Appends the light sources on one map tile (its lit item and its
/// character's light) to `out`, scaled by the viewer's perception.
///
/// # Arguments
///
/// * `world` - Read-only world.
/// * `map_m` - The map tile.
/// * `n` - The tile's index in the player's view grid.
/// * `percept_scale` - `min(percept, 10)`.
/// * `out` - Source list being built.
fn collect_light_sources(
    world: &crate::player::update::WorldView,
    map_m: &core::types::Map,
    n: usize,
    percept_scale: i32,
    out: &mut Vec<core::lighting::LightSource>,
) {
    use core::lighting::{LightSource, LightSourceKind};

    let (gx, gy) = (
        (n % core::constants::TILEX) as u8,
        (n / core::constants::TILEX) as u8,
    );
    let mut push = |kind, strength: i32| {
        let strength = strength * percept_scale / 10;
        if strength != 0 && out.len() < MAX_LIGHT_SOURCES {
            out.push(LightSource {
                x: gx,
                y: gy,
                kind,
                strength: strength.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            });
        }
    };

    let item = map_m.it as usize;
    if item != 0 && item < world.items.len() {
        let it = &world.items[item];
        let light = if it.active != 0 {
            it.light[1]
        } else {
            it.light[0]
        };
        push(LightSourceKind::Item, i32::from(light));
    }

    let cn = map_m.ch as usize;
    if core::types::Character::is_sane_character(cn) && cn < world.characters.len() {
        push(
            LightSourceKind::Character,
            i32::from(world.characters[cn].light),
        );
    }
}

/// Sends the view's light-source list when it differs from the last one sent.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
pub fn plr_change_light_sources(ctx: &mut PlayerUpdateCtx) {
    if ctx.player.light_sources == ctx.player.sent_light_sources {
        return;
    }
    let sources = &ctx.player.light_sources;
    let mut buf = Vec::with_capacity(3 + sources.len() * core::lighting::LIGHT_SOURCE_WIRE_LEN);
    buf.push(ServerCommandType::SetLightSources as u8);
    buf.extend_from_slice(&(sources.len() as u16).to_le_bytes());
    for src in sources {
        buf.extend_from_slice(&src.encode());
    }
    let len = buf.len();
    ctx.xsend(&buf, len);
    ctx.player
        .sent_light_sources
        .clone_from(&ctx.player.light_sources);
}

/// Moves the light sources the client holds along with a view scroll.
///
/// The client shifts its source list on every scroll packet, so the server's
/// record of that list has to move too; otherwise an unchanged scene would
/// differ from the next collected list and be resent on every step. A source
/// pushed off the grid ends up with coordinates no collected source can
/// have, which forces a resend.
///
/// # Arguments
///
/// * `sent` - The list last sent to the client.
/// * `dx` - Grid column delta of the scroll.
/// * `dy` - Grid row delta of the scroll.
fn shift_sent_light_sources(sent: &mut [core::lighting::LightSource], dx: i8, dy: i8) {
    for src in sent {
        src.x = src.x.wrapping_add_signed(dx);
        src.y = src.y.wrapping_add_signed(dy);
    }
}

/// Longest run of tiles a single `SV_SETLIGHT8` packet can carry.
const LIGHT_RUN_MAX: usize = u8::MAX as usize;

/// Unchanged tiles a light run may bridge before a new packet is cheaper
/// (each packet costs a 4-byte header; each bridged tile costs 1 byte).
const LIGHT_RUN_GAP: usize = 3;

/// Smallest light change resent to the client when the darkness bucket is
/// unchanged. Suppresses one-step churn (e.g. during dusk) that is visually
/// negligible; bucket changes are always sent so Classic lighting stays exact.
const LIGHT_RESEND_DELTA: u8 = 2;

/// Returns `true` when the client's copy of a tile's light is stale enough
/// to resend.
///
/// # Arguments
///
/// * `sent` - Light value the client currently has (`cmap`).
/// * `current` - Light value the server just computed (`smap`).
///
/// # Returns
///
/// * Whether the tile should be included in a light update.
fn light_needs_send(sent: u8, current: u8) -> bool {
    // Almost every tile is unchanged on any given tick; skip the bucket lookups.
    sent != current
        && (sent.abs_diff(current) >= LIGHT_RESEND_DELTA
            || core::lighting::darkness_bucket(sent) != core::lighting::darkness_bucket(current))
}

/// A per-tile 8-bit light channel carried by its own run packet.
#[derive(Clone, Copy)]
enum LightChannel {
    /// Total tile light (`SV_SETLIGHT8`).
    Total,
    /// Daylight-only ambient light (`SV_SETAMBIENT8`).
    Ambient,
}

impl LightChannel {
    /// Wire command carrying this channel.
    fn cmd(self) -> ServerCommandType {
        match self {
            Self::Total => ServerCommandType::SetLight8,
            Self::Ambient => ServerCommandType::SetAmbient8,
        }
    }

    /// Reads the channel's value from a tile.
    fn get(self, tile: &CMap) -> u8 {
        match self {
            Self::Total => tile.light,
            Self::Ambient => tile.ambient,
        }
    }

    /// Writes the channel's value into a tile.
    fn set(self, tile: &mut CMap, value: u8) {
        match self {
            Self::Total => tile.light = value,
            Self::Ambient => tile.ambient = value,
        }
    }

    /// Whether tile `m`'s client copy of this channel is stale.
    fn stale(self, player: &ServerPlayer, m: usize) -> bool {
        light_needs_send(self.get(&player.cmap[m]), self.get(&player.smap[m]))
    }
}

/// Finds the run of tiles to send starting at changed tile `start`.
///
/// The run is extended across gaps of up to [`LIGHT_RUN_GAP`] unchanged tiles
/// and capped at [`LIGHT_RUN_MAX`] tiles.
///
/// # Arguments
///
/// * `player` - Player whose `cmap`/`smap` are compared.
/// * `channel` - Light channel being encoded.
/// * `start` - First tile index of the run (must need sending).
///
/// # Returns
///
/// * Exclusive end index of the run.
fn light_run_end(player: &ServerPlayer, channel: LightChannel, start: usize) -> usize {
    let total = core::constants::TILEX * core::constants::TILEY;
    let mut end = start + 1;
    loop {
        let limit = (end + LIGHT_RUN_GAP + 1)
            .min(total)
            .min(start + LIGHT_RUN_MAX);
        match (end..limit).find(|&m| channel.stale(player, m)) {
            Some(m) => end = m + 1,
            None => return end,
        }
    }
}

/// Emits one light run packet for tiles `start..end` and syncs `cmap`.
///
/// Packet layout: `[cmd, idx_lo, idx_hi, count, value[count]...]`.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
/// * `channel` - Light channel being encoded.
/// * `start` - First tile index.
/// * `end` - Exclusive end index (`end - start <= LIGHT_RUN_MAX`).
fn cl_light_send(ctx: &mut PlayerUpdateCtx, channel: LightChannel, start: usize, end: usize) {
    let count = end - start;
    let mut buf = [0u8; 4 + LIGHT_RUN_MAX];
    buf[0] = channel.cmd() as u8;
    buf[1..3].copy_from_slice(&(start as u16).to_le_bytes());
    buf[3] = count as u8;
    for (i, m) in (start..end).enumerate() {
        let value = channel.get(&ctx.player.smap[m]);
        buf[4 + i] = value;
        channel.set(&mut ctx.player.cmap[m], value);
    }
    ctx.xsend(&buf, 4 + count);
}

/// Sends stale total and ambient light runs to the client.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
pub fn plr_change_light(ctx: &mut PlayerUpdateCtx) {
    let total = TILEX * TILEY;

    for channel in [LightChannel::Total, LightChannel::Ambient] {
        let mut n = 0;
        while n < total {
            if !channel.stale(ctx.player, n) {
                n += 1;
                continue;
            }
            let end = light_run_end(ctx.player, channel, n);
            cl_light_send(ctx, channel, n, end);
            n = end;
        }
    }
}

/// Whether two tiles differ in anything `SV_SETMAP` carries (light channels
/// are synced separately by [`plr_change_light`]).
///
/// # Arguments
///
/// * `c` - Client copy.
/// * `s` - Server copy.
///
/// # Returns
///
/// * `true` when a map update is needed.
fn map_content_differs(c: &CMap, s: &CMap) -> bool {
    CMap {
        light: 0,
        ambient: 0,
        ..*c
    } != CMap {
        light: 0,
        ambient: 0,
        ..*s
    }
}

/// Sends `SV_SETMAP` tile content updates for all changed tiles.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
pub fn plr_change_map(ctx: &mut PlayerUpdateCtx) {
    let total = TILEX * TILEY;
    let mut lastn: Option<usize> = None;
    let mut n = 0;

    while n < total {
        // Find next difference (matching C++ fdiff behavior)
        let Some(offset) = ctx.player.cmap[n..]
            .iter()
            .zip(ctx.player.smap[n..].iter())
            .position(|(c, s)| map_content_differs(c, s))
        else {
            break;
        };
        n += offset;

        // Build update packet and sync client tile copy.
        // Max SV_SETMAP size is 4 + 2 + 4 + 4 + 2 + 1 + 4 + 6 + 1 = 28 bytes.
        let mut buf = [0u8; 32];
        let mut p: usize;

        if let Some(prev) = lastn
            && n - prev < 127
        {
            buf[0] = ServerCommandType::SetMap as u8 | ((n - prev) as u8);
            p = 2;
        } else {
            buf[0] = ServerCommandType::SetMap as u8;
            buf[2..4].copy_from_slice(&(n as u16).to_le_bytes());
            p = 4;
        }

        let push_bytes = |buf: &mut [u8; 32], p: &mut usize, bytes: &[u8]| {
            buf[*p..*p + bytes.len()].copy_from_slice(bytes);
            *p += bytes.len();
        };

        let cmap = &ctx.player.cmap[n];
        let smap = &ctx.player.smap[n];

        // Check each field and add to update if changed
        if cmap.ba_sprite != smap.ba_sprite {
            buf[1] |= 1;
            push_bytes(&mut buf, &mut p, &smap.ba_sprite.to_le_bytes());
        }

        if cmap.flags != smap.flags {
            buf[1] |= 2;
            push_bytes(&mut buf, &mut p, &smap.flags.to_le_bytes());
        }

        if cmap.flags2 != smap.flags2 {
            buf[1] |= 4;
            push_bytes(&mut buf, &mut p, &smap.flags2.to_le_bytes());
        }

        if cmap.it_sprite != smap.it_sprite {
            buf[1] |= 8;
            push_bytes(&mut buf, &mut p, &smap.it_sprite.to_le_bytes());
        }

        if cmap.it_status != smap.it_status
            && helpers::it_base_status(cmap.it_status) != helpers::it_base_status(smap.it_status)
        {
            buf[1] |= 16;
            push_bytes(&mut buf, &mut p, &[smap.it_status]);
        }

        if cmap.ch_sprite != smap.ch_sprite
            || (cmap.ch_status != smap.ch_status
                && helpers::ch_base_status(cmap.ch_status)
                    != helpers::ch_base_status(smap.ch_status))
            || cmap.ch_status2 != smap.ch_status2
        {
            buf[1] |= 32;
            push_bytes(&mut buf, &mut p, &smap.ch_sprite.to_le_bytes());
            push_bytes(&mut buf, &mut p, &[smap.ch_status, smap.ch_status2]);
        }

        if cmap.ch_speed != smap.ch_speed
            || cmap.ch_aspeed != smap.ch_aspeed
            || cmap.ch_nr != smap.ch_nr
            || cmap.ch_id != smap.ch_id
        {
            buf[1] |= 64;
            push_bytes(&mut buf, &mut p, &smap.ch_nr.to_le_bytes());
            push_bytes(&mut buf, &mut p, &smap.ch_id.to_le_bytes());
            push_bytes(&mut buf, &mut p, &[smap.ch_speed, smap.ch_aspeed]);
        }

        if cmap.ch_proz != smap.ch_proz {
            buf[1] |= 128;
            push_bytes(&mut buf, &mut p, &[smap.ch_proz]);
        }

        // Only send if we actually found changes (matching C++ if (buf[1]))
        let updated = buf[1] != 0;
        if updated {
            ctx.xsend(&buf, p);
        }

        // Light channels are owned by `plr_change_light`; overwriting them
        // here would hide values the client never received.
        let (light, ambient) = (ctx.player.cmap[n].light, ctx.player.cmap[n].ambient);
        ctx.player.cmap[n] = ctx.player.smap[n];
        ctx.player.cmap[n].light = light;
        ctx.player.cmap[n].ambient = ambient;

        if updated {
            lastn = Some(n);
        }

        n += 1;
    }
}

/// Sends position change to the player with 1-tile map scrolling when applicable.
///
/// # Arguments
///
/// * `ctx` - Per-player update context.
pub fn plr_change_position(ctx: &mut PlayerUpdateCtx) {
    let ch = &ctx.world.characters[ctx.cn];
    let x = i32::from(ch.x);
    let y = i32::from(ch.y);
    let dx = ctx.player.cpl.x - x;
    let dy = ctx.player.cpl.y - y;

    if dx == 0 && dy == 0 {
        return;
    }

    let scroll_cmd = match (dx, dy) {
        (-1, 0) => Some(ServerCommandType::ScrollRight),
        (1, 0) => Some(ServerCommandType::ScrollLeft),
        (0, -1) => Some(ServerCommandType::ScrollDown),
        (0, 1) => Some(ServerCommandType::ScrollUp),
        (1, 1) => Some(ServerCommandType::ScrollLeftUp),
        (1, -1) => Some(ServerCommandType::ScrollLeftDown),
        (-1, 1) => Some(ServerCommandType::ScrollRightUp),
        (-1, -1) => Some(ServerCommandType::ScrollRightDown),
        _ => None,
    };

    if let Some(cmd) = scroll_cmd {
        let total = TILEX * TILEY;
        ctx.xsend(&[cmd as u8], 1);
        let shift = dx as isize + dy as isize * TILEX as isize;
        if shift > 0 {
            let s = shift as usize;
            ctx.player.cmap.copy_within(0..(total - s), s);
        } else {
            let s = shift.unsigned_abs();
            ctx.player.cmap.copy_within(s..total, 0);
        }
        // Every scroll also moves the client's light sources; a jump sends no
        // scroll and leaves them where they were.
        shift_sent_light_sources(&mut ctx.player.sent_light_sources, dx as i8, dy as i8);
    }

    ctx.player.cpl.x = x;
    ctx.player.cpl.y = y;

    let ox = (x - (TILEX as i32 / 2)) as i16;
    let oy = (y - (TILEY as i32 / 2)) as i16;
    let ox_b = ox.to_le_bytes();
    let oy_b = oy.to_le_bytes();
    ctx.xsend(
        &[
            ServerCommandType::SetOrigin as u8,
            ox_b[0],
            ox_b[1],
            oy_b[0],
            oy_b[1],
        ],
        5,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::lighting::{LightSource, LightSourceKind};
    use std::net::{TcpListener, TcpStream};

    use crate::{
        test_helpers::{add_test_player, with_test_gs},
        tls::GameStream,
    };
    use core::{
        constants::{
            CharacterFlags, ItemFlags, MF_DEATHTRAP, MF_NOMAGIC, MF_TAVERN, ST_EXIT, TILEX, TILEY,
            USE_ACTIVE,
        },
        types::{Character, Map},
    };

    fn attach_test_socket(gs: &mut GameState, nr: usize) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("listener addr");
        let client = TcpStream::connect(addr).expect("connect client");
        let (server, _) = listener.accept().expect("accept client");
        drop(client);
        gs.players[nr].sock = Some(GameStream::Plain(server));
    }

    fn reset_tbuf(gs: &mut GameState, nr: usize) {
        gs.players[nr].tptr = 0;
        gs.players[nr].tbuf.fill(0);
    }

    fn run_getmap(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_getmap);
    }

    fn run_change_light(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_change_light);
    }

    fn run_change_map(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_change_map);
    }

    fn run_change_position(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_change_position);
    }

    fn run_change_light_sources(gs: &mut GameState, nr: usize) {
        update::with_player_ctx(gs, nr, plr_change_light_sources);
    }

    fn small_map_index(gs: &GameState, cn: usize, x: i32, y: i32) -> usize {
        const YSCUT: i32 = 3;
        const XSCUT: i32 = 2;

        let ys = i32::from(gs.characters[cn].y) - (TILEY as i32 / 2) + YSCUT;
        let xs = i32::from(gs.characters[cn].x) - (TILEX as i32 / 2) + XSCUT;
        let base = (YSCUT * TILEX as i32 + XSCUT) as usize;
        base + (y - ys) as usize * TILEX + (x - xs) as usize
    }

    fn make_tile(sprite: i16, light: u8) -> CMap {
        CMap {
            ba_sprite: sprite,
            light,
            ..CMap::default()
        }
    }

    const VIEWER_CN: usize = 3;

    fn test_viewer() -> Character {
        let mut viewer = Character {
            flags: CharacterFlags::Player.bits(),
            ..Character::default()
        };
        viewer.data[core::constants::CHD_GROUP] = 1;
        viewer
    }

    /// NPC in group 5 that is only friendly with its own group.
    fn hostile_npc(points_tot: i32) -> Character {
        let mut target = Character {
            points_tot,
            ..Character::default()
        };
        target.data[core::constants::CHD_GROUP] = 5;
        target.data[43] = 5;
        target
    }

    #[test]
    fn danger_glyph_for_only_marks_severe_rank_buckets() {
        let mut viewer = test_viewer();
        let mut target = hostile_npc(0);

        viewer.points_tot = 48_950;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );

        viewer.points_tot = 850;
        target.points_tot = 17_700;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );

        viewer.points_tot = 0;
        target.points_tot = 17_700;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::Skull
        );

        target.points_tot = 48_950;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::FlamingSkull
        );
    }

    #[test]
    fn danger_glyph_for_requires_on_sight_aggro() {
        let viewer = test_viewer();
        let mut target = hostile_npc(48_950);

        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::FlamingSkull
        );

        // Empty friend list: NPC never attacks on sight.
        target.data[43] = 0;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );

        // Friendly with all players.
        target.data[43] = 5;
        target.data[44] = 65536;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );

        // Friendly with the viewer's group.
        target.data[44] = 1;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );
    }

    #[test]
    fn danger_glyph_for_marks_npcs_actively_targeting_viewer() {
        let viewer = test_viewer();
        let mut target = hostile_npc(48_950);
        target.data[43] = 0;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::None
        );

        target.attack_cn = VIEWER_CN as u16;
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::FlamingSkull
        );

        target.attack_cn = 0;
        target.data[85] = VIEWER_CN as i32 | (helpers::char_id(&viewer) << 16);
        assert_eq!(
            danger_glyph_for(VIEWER_CN, &viewer, &target),
            DangerGlyph::FlamingSkull
        );
    }

    #[test]
    fn danger_glyph_for_excludes_players_merchants_and_bodies() {
        let viewer = test_viewer();
        let mut target = hostile_npc(i32::MAX);

        for excluded_flag in [
            CharacterFlags::Player,
            CharacterFlags::Merchant,
            CharacterFlags::Body,
        ] {
            target.flags = excluded_flag.bits();
            assert_eq!(
                danger_glyph_for(VIEWER_CN, &viewer, &target),
                DangerGlyph::None
            );
        }
    }

    #[test]
    fn plr_map_remove_clears_tile_links_and_light() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;
            gs.characters[cn].tox = 11;
            gs.characters[cn].toy = 10;
            gs.characters[cn].light = 7;

            let here = map_index(10, 10);
            let there = map_index(11, 10);
            gs.map[here].ch = cn as u32;
            gs.map[here].light = 7;
            gs.map[there].to_ch = cn as u32;

            plr_map_remove(gs, cn);

            assert_eq!(gs.map[here].ch, 0);
            assert_eq!(gs.map[there].to_ch, 0);
            assert_eq!(gs.map[here].light, 0);
        });
    }

    #[test]
    fn plr_map_set_updates_nomagic_state_and_map_occupancy() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let tile = map_index(
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );
            gs.characters[cn].flags &= !CharacterFlags::NoMagic.bits();
            gs.characters[cn].light = 4;
            gs.map[tile].flags = u64::from(MF_NOMAGIC);

            plr_map_set(gs, cn);

            assert_eq!(gs.map[tile].ch, cn as u32);
            assert_eq!(gs.map[tile].to_ch, 0);
            assert_ne!(gs.characters[cn].flags & CharacterFlags::NoMagic.bits(), 0);
            assert!(gs.map[tile].light > 0);

            gs.map[tile].ch = 0;
            gs.map[tile].flags = 0;
            plr_map_set(gs, cn);

            assert_eq!(gs.map[tile].ch, cn as u32);
            assert_eq!(gs.characters[cn].flags & CharacterFlags::NoMagic.bits(), 0);
        });
    }

    #[test]
    fn plr_map_set_step_driver_push_through_advances_or_bounces_on_occupied_dest() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            // Arena portal (driver 47) returns `1` when stepping out from inside
            // its `[data[1]..=data[2]]` arena bounds.
            let portal_tile = map_index(10, 10);
            let item_idx = 1;
            gs.items[item_idx].used = USE_ACTIVE;
            gs.items[item_idx].driver = 47;
            gs.items[item_idx].flags = ItemFlags::IF_STEPACTION.bits();
            gs.items[item_idx].data[1] = map_index(8, 9) as u32;
            gs.items[item_idx].data[2] = map_index(9, 11) as u32;
            gs.map[portal_tile].it = item_idx as u32;

            // Stepping east from (9, 10) onto portal (10, 10) -> push-through to (11, 10).
            // When (11, 10) is occupied, must bounce back to (9, 10) instead of landing on (10, 10).
            let dest_tile = map_index(11, 10);
            let from_tile = map_index(9, 10);
            gs.map[dest_tile].ch = 999;
            gs.map[portal_tile].to_ch = cn as u32;
            gs.characters[cn].frx = 9;
            gs.characters[cn].fry = 10;
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;
            gs.characters[cn].goto_x = 15;

            plr_map_set(gs, cn);

            assert_eq!((gs.characters[cn].x, gs.characters[cn].y), (9, 10));
            assert_eq!(gs.map[from_tile].ch, cn as u32);
            assert_eq!(gs.map[portal_tile].ch, 0);
            assert_eq!(gs.map[portal_tile].to_ch, 0);
            assert_eq!(gs.characters[cn].goto_x, 0);

            // Clear (11, 10) and step onto the portal again -> pushes through to (11, 10).
            gs.map[from_tile].ch = 0;
            gs.map[dest_tile].ch = 0;
            gs.characters[cn].frx = 9;
            gs.characters[cn].fry = 10;
            gs.characters[cn].x = 10;
            gs.characters[cn].y = 10;

            plr_map_set(gs, cn);

            assert_eq!((gs.characters[cn].x, gs.characters[cn].y), (11, 10));
            assert_eq!(gs.map[dest_tile].ch, cn as u32);
            assert_eq!(gs.map[portal_tile].ch, 0);
        });
    }

    #[test]
    fn plr_map_set_logs_players_out_in_taverns() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let tile = map_index(
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );
            gs.map[tile].flags = u64::from(MF_TAVERN);

            plr_map_set(gs, cn);

            assert_eq!(gs.players[nr].state, ST_EXIT);
            assert_eq!(gs.characters[cn].tavern_x, 10);
            assert_eq!(gs.characters[cn].tavern_y, 10);
        });
    }

    #[test]
    fn plr_map_set_deathtrap_kills_character() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            let tile = map_index(
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );
            gs.characters[cn].temple_x = 20;
            gs.characters[cn].temple_y = 20;
            gs.map[tile].flags = u64::from(MF_DEATHTRAP);

            plr_map_set(gs, cn);

            assert_eq!(gs.characters[cn].a_hp, 10000);
            assert_eq!(gs.characters[cn].x, 20);
            assert_eq!(gs.characters[cn].y, 20);
        });
    }

    #[test]
    fn plr_getmap_populates_visible_tiles() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let tile = map_index(10, 10);
            gs.map[tile] = Map {
                sprite: 321,
                ch: cn as u32,
                it: 1,
                ..Map::default()
            };
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].sprite[0] = 77;
            gs.items[1].status[0] = 9;
            gs.items[1].flags = (ItemFlags::IF_LOOK | ItemFlags::IF_USE).bits();
            gs.items[1].temp = core::constants::IT_TOMBSTONE as u16;

            run_getmap(gs, nr);

            let sm_idx = small_map_index(gs, cn, 10, 10);
            let tile = gs.players[nr].smap[sm_idx];
            assert_eq!(tile.ba_sprite, 321);
            assert_ne!(tile.flags & ISCHAR, 0);
            assert_ne!(tile.flags & ISITEM, 0);
            assert_ne!(tile.flags & IS_GRAVE, 0);
            assert_eq!(tile.it_sprite, 77);
            assert_eq!(gs.players[nr].vx, gs.see_map[cn].x);
            assert_eq!(gs.players[nr].vy, gs.see_map[cn].y);
        });
    }

    #[test]
    fn plr_getmap_packs_gfx_and_uwater_flags() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let x = i32::from(gs.characters[cn].x);
            let y = i32::from(gs.characters[cn].y);
            let tile = map_index(x, y);
            gs.map[tile] = Map {
                ch: cn as u32,
                flags: MF_GFX_INJURED
                    | MF_GFX_INJURED2
                    | (3u64 << 35) // TOMB variant 3
                    | (5u64 << 40) // DEATH variant 5
                    | (2u64 << 45) // EMAGIC 2
                    | (4u64 << 48) // GMAGIC 4
                    | (6u64 << 51) // CMAGIC 6
                    | u64::from(MF_UWATER),
                ..Map::default()
            };

            run_getmap(gs, nr);

            let flags = gs.players[nr].smap[small_map_index(gs, cn, x, y)].flags;
            assert_ne!(flags & INJURED, 0);
            assert_eq!(flags & INJURED1, 0);
            assert_ne!(flags & INJURED2, 0);
            assert_eq!((flags & TOMB) >> 12, 3);
            assert_eq!((flags & DEATH) >> 17, 5);
            assert_eq!((flags & EMAGIC) >> 22, 2);
            assert_eq!((flags & GMAGIC) >> 25, 4);
            assert_eq!((flags & CMAGIC) >> 28, 6);
            assert_ne!(flags & UWATER, 0);
        });
    }

    #[test]
    fn plr_getmap_applies_hidden_and_takeable_item_visibility_rules() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let px = i32::from(gs.characters[cn].x);
            let py = i32::from(gs.characters[cn].y);
            gs.globals.dlight = 65;

            // Hidden trap adjacent to viewer with difficulty data[9] = 180:
            // perception 10 -> d = 1 + (50 - 20) + 180 = 211 > 200 (not seen);
            // perception 30 -> d = 1 + (50 - 60) + 180 = 171 <= 200 (seen).
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].x = (px + 1) as u16;
            gs.items[1].y = py as u16;
            gs.items[1].sprite[0] = 88;
            gs.items[1].flags = ItemFlags::IF_HIDDEN.bits();
            gs.items[1].data[9] = 180;
            gs.map[map_index(px + 1, py)].it = 1;

            // Takeable item behind a sight-blocking wall (not visible) vs in clear LOS.
            for dy in -3..=3 {
                gs.map[map_index(px + 2, py + dy)].flags |=
                    u64::from(core::constants::MF_SIGHTBLOCK);
            }
            gs.items[2].used = USE_ACTIVE;
            gs.items[2].x = (px + 4) as u16;
            gs.items[2].y = py as u16;
            gs.items[2].sprite[0] = 99;
            gs.items[2].flags = ItemFlags::IF_TAKE.bits();
            gs.map[map_index(px + 4, py)].it = 2;

            gs.items[3].used = USE_ACTIVE;
            gs.items[3].x = (px - 1) as u16;
            gs.items[3].y = py as u16;
            gs.items[3].sprite[0] = 111;
            gs.items[3].flags = ItemFlags::IF_TAKE.bits();
            gs.map[map_index(px - 1, py)].it = 3;

            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 10;
            run_getmap(gs, nr);

            assert_eq!(
                gs.players[nr].smap[small_map_index(gs, cn, px + 1, py)].it_sprite,
                0,
                "hidden item should stay concealed below perception threshold"
            );
            assert_eq!(
                gs.players[nr].smap[small_map_index(gs, cn, px + 4, py)].it_sprite,
                0,
                "takeable item behind wall should not leak through fog of war"
            );
            assert_eq!(
                gs.players[nr].smap[small_map_index(gs, cn, px - 1, py)].it_sprite,
                111,
                "takeable item in line of sight should be visible"
            );

            // Raise perception without moving: hidden item is now detected.
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 30;
            run_getmap(gs, nr);

            assert_eq!(
                gs.players[nr].smap[small_map_index(gs, cn, px + 1, py)].it_sprite,
                88,
                "hidden item should become visible with sufficient perception"
            );
        });
    }

    #[test]
    fn plr_getmap_forwards_raw_map_flags_into_flags2() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let x = i32::from(gs.characters[cn].x);
            let y = i32::from(gs.characters[cn].y);
            let tile = map_index(x, y);
            gs.map[tile] = Map {
                ch: cn as u32,
                flags: u64::from(core::constants::MF_INDOORS | MF_TAVERN),
                ..Map::default()
            };

            run_getmap(gs, nr);

            let sm_idx = small_map_index(gs, cn, x, y);
            let tile = gs.players[nr].smap[sm_idx];
            assert_ne!(tile.flags2 & core::constants::MF_INDOORS, 0);
            assert_ne!(tile.flags2 & MF_TAVERN, 0);
        });
    }

    #[test]
    fn plr_getmap_refreshes_static_tile_light_when_daylight_changes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 10;
            let static_x = i32::from(gs.characters[cn].x) + 1;
            let static_y = i32::from(gs.characters[cn].y);
            let static_tile = map_index(static_x, static_y);
            gs.map[static_tile].sprite = 321;

            gs.globals.dlight = 1;
            run_getmap(gs, nr);
            let sm_idx = small_map_index(gs, cn, static_x, static_y);
            let night_light = gs.players[nr].smap[sm_idx].light;

            gs.globals.dlight = 65;
            run_getmap(gs, nr);

            assert_ne!(gs.players[nr].smap[sm_idx].light, night_light);
            assert_eq!(gs.players[nr].last_dlight, 65);
        });
    }

    #[test]
    fn plr_getmap_refreshes_static_tile_when_percept_or_infrared_changes() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let static_x = i32::from(gs.characters[cn].x) + 1;
            let static_y = i32::from(gs.characters[cn].y);
            gs.map[map_index(static_x, static_y)].sprite = 321;
            gs.globals.dlight = 0;
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 5;

            run_getmap(gs, nr);
            let sm_idx = small_map_index(gs, cn, static_x, static_y);
            assert_ne!(gs.players[nr].smap[sm_idx].flags & INVIS, 0);

            // Toggle Infrared without moving or changing dlight.
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            run_getmap(gs, nr);
            assert_eq!(gs.players[nr].smap[sm_idx].flags & INVIS, 0);
            assert_ne!(gs.players[nr].smap[sm_idx].flags & INFRARED, 0);

            // Turn Infrared off and raise daylight; then change perception without moving.
            gs.characters[cn].flags &= !CharacterFlags::Infrared.bits();
            gs.globals.dlight = 40;
            run_getmap(gs, nr);
            let half_light = gs.players[nr].smap[sm_idx].light;

            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 10;
            run_getmap(gs, nr);
            assert!(gs.players[nr].smap[sm_idx].light > half_light);
        });
    }

    #[test]
    fn plr_getmap_marks_dark_previously_visible_tiles_invisible() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 10;
            let static_x = i32::from(gs.characters[cn].x) + 1;
            let static_y = i32::from(gs.characters[cn].y);
            let static_tile = map_index(static_x, static_y);
            gs.map[static_tile].sprite = 321;

            gs.globals.dlight = 65;
            run_getmap(gs, nr);
            let sm_idx = small_map_index(gs, cn, static_x, static_y);
            assert_eq!(gs.players[nr].smap[sm_idx].flags & INVIS, 0);

            gs.globals.dlight = 0;
            run_getmap(gs, nr);

            assert_ne!(gs.players[nr].smap[sm_idx].flags & INVIS, 0);
        });
    }

    /// Regression test for the "black map until first move" login bug.
    ///
    /// A freshly-created character has an all-zero `skill` array until
    /// `GameState::really_update_char` populates the derived
    /// `skill[SK_PERCEPT][5]` value. `do_character_calculate_light`
    /// multiplies ambient light by that value, so without the recompute
    /// every tile except the character's own reads as unlit and gets
    /// flagged `INVIS`, even in broad daylight. `plr_login` must call
    /// `really_update_char` synchronously (before the first `plr_getmap`
    /// runs later in the same tick) to avoid this.
    #[test]
    fn plr_getmap_needs_stats_recomputed_before_first_view_is_correct() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            let static_x = i32::from(gs.characters[cn].x) + 1;
            let static_y = i32::from(gs.characters[cn].y);
            let static_tile = map_index(static_x, static_y);
            gs.map[static_tile].sprite = 321;
            gs.globals.dlight = 65;

            // Simulate a brand-new character: skill array is all zero, so
            // `really_update_char` has never run for this character yet.
            assert_eq!(gs.characters[cn].skill[core::skills::SK_PERCEPT][5], 0);

            run_getmap(gs, nr);
            let sm_idx = small_map_index(gs, cn, static_x, static_y);
            assert_ne!(
                gs.players[nr].smap[sm_idx].flags & INVIS,
                0,
                "tile should (incorrectly) read as invisible before stats are recomputed"
            );

            // Recomputing derived stats updates `SK_PERCEPT`, which `plr_getmap`
            // detects automatically without needing a manual cache reset.
            gs.really_update_char(cn);
            run_getmap(gs, nr);

            assert_eq!(
                gs.players[nr].smap[sm_idx].flags & INVIS,
                0,
                "tile should be visible once derived stats are populated"
            );
        });
    }

    #[test]
    fn plr_change_light_sends_single_tile_run() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            gs.players[nr].smap[3].light = 40;

            run_change_light(gs, nr);

            assert_eq!(gs.players[nr].tptr, 5);
            assert_eq!(
                &gs.players[nr].tbuf[..5],
                &[ServerCommandType::SetLight8 as u8, 3, 0, 1, 40]
            );
            assert_eq!(gs.players[nr].cmap[3].light, 40);
        });
    }

    #[test]
    fn plr_change_light_bridges_small_gaps_and_splits_large_ones() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            // 10 and 14 are bridged (3 unchanged tiles between them); 30 starts a new run.
            for idx in [10usize, 14, 30] {
                gs.players[nr].smap[idx].light = 50;
            }

            run_change_light(gs, nr);

            let tbuf = &gs.players[nr].tbuf;
            assert_eq!(&tbuf[..4], &[ServerCommandType::SetLight8 as u8, 10, 0, 5]);
            assert_eq!(&tbuf[4..9], &[50, 0, 0, 0, 50]);
            assert_eq!(
                &tbuf[9..14],
                &[ServerCommandType::SetLight8 as u8, 30, 0, 1, 50]
            );
            assert_eq!(gs.players[nr].tptr, 14);
        });
    }

    #[test]
    fn plr_change_light_caps_run_length_and_syncs_cmap() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            for idx in 0..300 {
                gs.players[nr].smap[idx].light = core::lighting::LIGHT_MAX;
            }

            run_change_light(gs, nr);

            let tbuf = &gs.players[nr].tbuf;
            assert_eq!(tbuf[3] as usize, LIGHT_RUN_MAX);
            let second = 4 + LIGHT_RUN_MAX;
            assert_eq!(tbuf[second], ServerCommandType::SetLight8 as u8);
            assert_eq!(
                u16::from_le_bytes([tbuf[second + 1], tbuf[second + 2]]) as usize,
                LIGHT_RUN_MAX
            );
            assert_eq!(tbuf[second + 3] as usize, 300 - LIGHT_RUN_MAX);
            assert_eq!(gs.players[nr].tptr, 8 + 300);
            for idx in 0..300 {
                assert_eq!(gs.players[nr].cmap[idx].light, core::lighting::LIGHT_MAX);
            }
        });
    }

    #[test]
    fn plr_getmap_collects_perception_scaled_light_sources_and_sight_blockers() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 5;
            gs.characters[cn].light = 40;
            let (px, py) = (
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );
            gs.map[map_index(px, py)].ch = cn as u32;
            let torch = map_index(px + 2, py);
            gs.map[torch].it = 1;
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].active = 1;
            gs.items[1].light = [0, 100];
            gs.items[1].flags = ItemFlags::IF_SIGHTBLOCK.bits();
            gs.globals.dlight = 255;

            run_getmap(gs, nr);

            let sources = &gs.players[nr].light_sources;
            let torch_idx = small_map_index(gs, cn, px + 2, py);
            let own_idx = small_map_index(gs, cn, px, py);
            let at = |idx: usize| ((idx % TILEX) as u8, (idx / TILEX) as u8);
            assert!(sources.contains(&LightSource {
                x: at(torch_idx).0,
                y: at(torch_idx).1,
                kind: LightSourceKind::Item,
                strength: 50,
            }));
            assert!(sources.contains(&LightSource {
                x: at(own_idx).0,
                y: at(own_idx).1,
                kind: LightSourceKind::Character,
                strength: 20,
            }));
            assert_ne!(
                gs.players[nr].smap[torch_idx].flags2 & core::constants::MF_SIGHTBLOCK,
                0
            );
        });
    }

    #[test]
    fn plr_change_light_sources_sends_only_on_change() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            let src = LightSource {
                x: 1,
                y: 2,
                kind: LightSourceKind::Item,
                strength: 77,
            };
            gs.players[nr].light_sources = vec![src];

            run_change_light_sources(gs, nr);
            let mut expected = vec![ServerCommandType::SetLightSources as u8, 1, 0];
            expected.extend(src.encode());
            assert_eq!(&gs.players[nr].tbuf[..gs.players[nr].tptr], &expected[..]);

            reset_tbuf(gs, nr);
            run_change_light_sources(gs, nr);
            assert_eq!(gs.players[nr].tptr, 0);
        });
    }

    #[test]
    fn plr_change_position_scroll_keeps_static_light_sources_unsent() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].skill[core::skills::SK_PERCEPT][5] = 10;
            let (px, py) = (
                i32::from(gs.characters[cn].x),
                i32::from(gs.characters[cn].y),
            );
            gs.players[nr].cpl.x = px;
            gs.players[nr].cpl.y = py;
            gs.map[map_index(px + 3, py + 2)].it = 1;
            gs.items[1].used = USE_ACTIVE;
            gs.items[1].light = [60, 60];
            gs.globals.dlight = 255;

            run_getmap(gs, nr);
            run_change_light_sources(gs, nr);
            let before = gs.players[nr].sent_light_sources.clone();
            assert_eq!(before.len(), 1);

            // Step diagonally: the torch stays put on the map, so after the
            // scroll the client already holds the right list.
            gs.characters[cn].x += 1;
            gs.characters[cn].y -= 1;
            run_change_position(gs, nr);
            assert_eq!(
                gs.players[nr].sent_light_sources,
                vec![LightSource {
                    x: before[0].x - 1,
                    y: before[0].y + 1,
                    ..before[0]
                }]
            );
            run_getmap(gs, nr);
            reset_tbuf(gs, nr);
            run_change_light_sources(gs, nr);
            assert_eq!(gs.players[nr].tptr, 0);

            // A jump sends no scroll, so the list is left alone and resent.
            gs.characters[cn].x += 5;
            run_change_position(gs, nr);
            run_getmap(gs, nr);
            reset_tbuf(gs, nr);
            run_change_light_sources(gs, nr);
            assert_ne!(gs.players[nr].tptr, 0);
        });
    }

    #[test]
    fn light_needs_send_applies_hysteresis_and_bucket_changes() {
        for v in 0..=u8::MAX {
            assert!(!light_needs_send(v, v));
        }
        assert!(light_needs_send(10, 10 + LIGHT_RESEND_DELTA));
        // A one-step change is sent only when it crosses a darkness bucket.
        let crossing = (0..u8::MAX)
            .find(|&v| core::lighting::darkness_bucket(v) != core::lighting::darkness_bucket(v + 1))
            .expect("bucket boundary");
        assert!(light_needs_send(crossing, crossing + 1));
        let flat = (0..u8::MAX)
            .find(|&v| core::lighting::darkness_bucket(v) == core::lighting::darkness_bucket(v + 1))
            .expect("flat step");
        assert!(!light_needs_send(flat, flat + 1));
    }

    #[test]
    fn plr_change_light_sends_ambient_channel() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            gs.players[nr].smap[9].ambient = 30;

            run_change_light(gs, nr);

            assert_eq!(
                &gs.players[nr].tbuf[..5],
                &[ServerCommandType::SetAmbient8 as u8, 9, 0, 1, 30]
            );
            assert_eq!(gs.players[nr].cmap[9].ambient, 30);
        });
    }

    #[test]
    fn plr_change_map_does_not_overwrite_unsent_light() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            gs.players[nr].cmap[4].light = 40;
            gs.players[nr].smap[4].light = 41;
            gs.players[nr].smap[4].ba_sprite = 99;

            run_change_map(gs, nr);

            assert_eq!(gs.players[nr].cmap[4].ba_sprite, 99);
            assert_eq!(gs.players[nr].cmap[4].light, 40);
        });
    }

    #[test]
    fn plr_change_light_suppresses_one_step_changes_within_a_bucket() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            reset_tbuf(gs, nr);
            // 45 -> 44: same bucket (2), delta 1 -> suppressed.
            gs.players[nr].cmap[5].light = 45;
            gs.players[nr].smap[5].light = 44;
            // 41 -> 40: crosses a bucket boundary -> sent.
            gs.players[nr].cmap[7].light = 41;
            gs.players[nr].smap[7].light = 40;

            run_change_light(gs, nr);

            assert_eq!(
                &gs.players[nr].tbuf[..5],
                &[ServerCommandType::SetLight8 as u8, 7, 0, 1, 40]
            );
            assert_eq!(gs.players[nr].tptr, 5);
            assert_eq!(gs.players[nr].cmap[5].light, 45);
        });
    }

    #[test]
    fn plr_change_map_sends_absolute_and_relative_updates() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.players[nr].cmap[3] = CMap::default();
            gs.players[nr].smap[3] = CMap::default();
            gs.players[nr].smap[3].ba_sprite = 55;
            gs.players[nr].cmap[5] = CMap::default();
            gs.players[nr].smap[5] = CMap::default();
            gs.players[nr].smap[5].flags = ISITEM;

            run_change_map(gs, nr);

            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::SetMap as u8);
            assert_eq!(gs.players[nr].tbuf[1], 1);
            assert_eq!(
                u16::from_le_bytes([gs.players[nr].tbuf[2], gs.players[nr].tbuf[3]]),
                3
            );
            assert_eq!(
                i16::from_le_bytes([gs.players[nr].tbuf[4], gs.players[nr].tbuf[5]]),
                55
            );

            let second_packet = 6;
            assert_eq!(
                gs.players[nr].tbuf[second_packet],
                ServerCommandType::SetMap as u8 | 2
            );
            assert_ne!(gs.players[nr].tbuf[second_packet + 1] & 2, 0);
            assert_eq!(
                u32::from_le_bytes([
                    gs.players[nr].tbuf[second_packet + 2],
                    gs.players[nr].tbuf[second_packet + 3],
                    gs.players[nr].tbuf[second_packet + 4],
                    gs.players[nr].tbuf[second_packet + 5],
                ]),
                ISITEM
            );
            assert_eq!(gs.players[nr].cmap[3], gs.players[nr].smap[3]);
            assert_eq!(gs.players[nr].cmap[5], gs.players[nr].smap[5]);
        });
    }

    #[test]
    fn plr_change_position_scrolls_all_eight_directions_and_sets_origin() {
        let cases = [
            (1, 0, ServerCommandType::ScrollRight, TILEX + 2, TILEX + 1),
            (-1, 0, ServerCommandType::ScrollLeft, TILEX + 1, TILEX + 2),
            (
                0,
                1,
                ServerCommandType::ScrollDown,
                2 * TILEX + 1,
                TILEX + 1,
            ),
            (0, -1, ServerCommandType::ScrollUp, TILEX + 1, 2 * TILEX + 1),
            (
                -1,
                -1,
                ServerCommandType::ScrollLeftUp,
                TILEX + 1,
                2 * TILEX + 2,
            ),
            (
                -1,
                1,
                ServerCommandType::ScrollLeftDown,
                2 * TILEX + 1,
                TILEX + 2,
            ),
            (
                1,
                -1,
                ServerCommandType::ScrollRightUp,
                TILEX + 2,
                2 * TILEX + 1,
            ),
            (
                1,
                1,
                ServerCommandType::ScrollRightDown,
                2 * TILEX + 2,
                TILEX + 1,
            ),
        ];

        with_test_gs(move |gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            for (step_x, step_y, expected_cmd, src_idx, dst_idx) in cases {
                reset_tbuf(gs, nr);
                gs.players[nr].cmap.fill(CMap::default());
                gs.players[nr].cmap[src_idx] = make_tile(777, 3);
                gs.players[nr].cpl.x = 20;
                gs.players[nr].cpl.y = 20;
                gs.characters[cn].x = 20 + step_x;
                gs.characters[cn].y = 20 + step_y;

                run_change_position(gs, nr);

                assert_eq!(gs.players[nr].tptr, 6);
                assert_eq!(gs.players[nr].tbuf[0], expected_cmd as u8);
                assert_eq!(gs.players[nr].tbuf[1], ServerCommandType::SetOrigin as u8);
                assert_eq!(gs.players[nr].cpl.x, 20 + i32::from(step_x));
                assert_eq!(gs.players[nr].cpl.y, 20 + i32::from(step_y));
                assert_eq!(
                    gs.players[nr].cmap[dst_idx].ba_sprite, 777,
                    "scroll ({step_x}, {step_y}) should move tile {src_idx} -> {dst_idx}"
                );
            }

            // Calling again with unchanged position sends nothing.
            reset_tbuf(gs, nr);
            run_change_position(gs, nr);
            assert_eq!(gs.players[nr].tptr, 0);
        });
    }
}
