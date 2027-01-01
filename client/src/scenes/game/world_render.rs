use std::collections::HashMap;

use sdl2::{pixels::Color, render::Canvas, video::Window};

use mag_core::constants::{
    CMAGIC, DEATH, DR_DROP, DR_GIVE, DR_PICKUP, DR_USE, DangerGlyph, EMAGIC, GMAGIC, INJURED,
    INJURED1, INJURED2, INVIS, ISCHAR, ISITEM, ISUSABLE, SPR_EMPTY, TILEX, TILEY, TOMB,
};

use crate::{
    constants::viewport_layout,
    filepaths, font_cache,
    game_map::GameMap,
    gfx_cache::GraphicsCache,
    player_state::PlayerState,
    preferences::LightingMode,
    types::map::{CMapTile, SUBPIXEL_UNIT},
};

use super::lighting::{
    LightField,
    field::{self, SourceInput},
    mesh::{self, SPRITE_INDICES, SpriteShade},
};
use super::{FLOOR_TILE_HEIGHT, FLOOR_TILE_WIDTH, GameScene};
use mag_core::lighting::LightSourceKind;

/// Which part of the floor [`GameScene::draw_background_pass`] draws.
#[derive(Copy, Clone, PartialEq, Eq)]
enum FloorPass {
    /// Every floor tile plus hover highlight and walk marker (Classic).
    All,
    /// Visible floor tiles only, to be multiplied by the Smooth lightmap.
    Visible,
    /// Hidden (empty-pattern) tiles and the floor extras, drawn after the
    /// lightmap so neither is darkened by it.
    HiddenAndExtras,
    /// Only the floor extras: the Smooth lightmap already fades hidden tiles
    /// to black, and their hard-edged empty pattern would undo that.
    Extras,
}

/// How world sprites are shaded for the current draw.
#[derive(Copy, Clone)]
pub(super) enum Lighting<'a> {
    /// Full brightness (floors under the Smooth lightmap).
    Unlit,
    /// Legacy flat per-sprite darkness from the tile's 16-step bucket.
    Classic,
    /// Per-vertex colours sampled from the smooth light field.
    Smooth(&'a LightField),
}

const PERCENT_HEALTH_TEXT_OFFSET_Y: i32 = 47;
const DANGER_GLYPH_GAP: i32 = 2;

#[derive(Debug, PartialEq, Eq)]
struct NameplateLayout {
    left: i32,
    glyph_x: Option<i32>,
    text_x: i32,
}

/// Computes the centered positions for a nameplate's optional icon and text.
///
/// `glyph_width` is the rendered icon width, or `None` when no icon is shown.
fn nameplate_layout(center_x: i32, text: &str, glyph_width: Option<i32>) -> NameplateLayout {
    let text_width = font_cache::text_width(text) as i32;
    let glyph_w = glyph_width.unwrap_or(0);
    let glyph_gap = if glyph_width.is_some() {
        DANGER_GLYPH_GAP
    } else {
        0
    };
    let left = center_x - (glyph_w + glyph_gap + text_width) / 2;

    NameplateLayout {
        left,
        glyph_x: glyph_width.map(|_| left),
        text_x: left + glyph_w + glyph_gap,
    }
}

/// Returns the asset filename for a danger classification.
fn danger_glyph_asset(glyph: DangerGlyph) -> Option<&'static str> {
    match glyph {
        DangerGlyph::None => None,
        DangerGlyph::Skull => Some("skull.png"),
        DangerGlyph::FlamingSkull => Some("flaming_skull.png"),
    }
}

/// Rendered height of a danger glyph; the flaming skull's flames make its art taller.
fn danger_glyph_height(glyph: DangerGlyph) -> i32 {
    match glyph {
        DangerGlyph::FlamingSkull => 13,
        _ => 9,
    }
}

/// Scales a texture to `height`, preserving its aspect ratio.
fn danger_glyph_width(tex_w: u32, tex_h: u32, height: i32) -> i32 {
    if tex_h == 0 {
        return height;
    }
    ((tex_w as i32 * height + tex_h as i32 / 2) / tex_h as i32).max(1)
}

/// Replacement sprite for a mine-wall object hidden by autohide, or `None` for other objects.
fn mine_wall_sprite(obj: i32) -> Option<i32> {
    let is_mine_wall = obj > 16335
        && obj < 16422
        && !matches!(
            obj,
            16357 | 16365 | 16373 | 16381 | 16389 | 16397 | 16405 | 16413 | 16421
        );
    if !is_mine_wall {
        return None;
    }
    Some(if obj < 16358 {
        457
    } else if obj < 16366 {
        456
    } else if obj < 16374 {
        455
    } else if obj < 16382 {
        466
    } else if obj < 16390 {
        459
    } else if obj < 16398 {
        458
    } else if obj < 16406 {
        468
    } else {
        467
    })
}

/// Builds the nameplate label from the optional name and health percentage.
fn nameplate_text(
    show_names: bool,
    show_proz: bool,
    name: Option<&str>,
    proz: Option<u8>,
) -> String {
    match (show_names, show_proz, name, proz) {
        (true, true, Some(n), Some(p)) if !n.is_empty() => format!("{} {}%", n, p),
        (true, true, _, Some(p)) => format!("{}%", p),
        (true, _, Some(n), _) if !n.is_empty() => n.to_owned(),
        (false, true, _, Some(p)) => format!("{}%", p),
        _ => String::new(),
    }
}

/// Sprite for the injury overlay encoded in tile flags, if any.
fn injured_sprite(flags: u32) -> Option<i32> {
    let mask = flags & (INJURED | INJURED1 | INJURED2);
    if mask == INJURED {
        Some(1079)
    } else if mask == (INJURED | INJURED1) {
        Some(1080)
    } else if mask == (INJURED | INJURED2) {
        Some(1081)
    } else if mask == (INJURED | INJURED1 | INJURED2) {
        Some(1082)
    } else {
        None
    }
}

/// Sprite for the death variant encoded in tile flags, if any.
fn death_sprite(flags: u32) -> Option<i32> {
    let variant = ((flags & DEATH) >> 17) as i32;
    (variant > 0).then(|| 280 + variant - 1)
}

/// Sprite for the tomb variant encoded in tile flags, if any.
fn tomb_sprite(flags: u32) -> Option<i32> {
    let variant = ((flags & TOMB) >> 12) as i32;
    (variant > 0).then(|| 240 + variant - 1)
}

/// Channel mask (bit0=R, bit1=G, bit2=B) and strength divider for the magic glow in tile flags.
fn magic_effect_params(flags: u32) -> Option<(u32, u32)> {
    let mut alpha_mask = 0u32;
    let mut alphastr = 0u32;
    if (flags & EMAGIC) != 0 {
        alpha_mask |= 1;
        alphastr = alphastr.max((flags & EMAGIC) >> 22);
    }
    if (flags & GMAGIC) != 0 {
        alpha_mask |= 2;
        alphastr = alphastr.max((flags & GMAGIC) >> 25);
    }
    if (flags & CMAGIC) != 0 {
        alpha_mask |= 4;
        alphastr = alphastr.max((flags & CMAGIC) >> 28);
    }
    (alpha_mask != 0).then_some((alpha_mask, alphastr))
}

/// Logical screen X/Y clip ranges for [`GameScene::draw_magic_effect`].
fn magic_effect_viewport_bounds() -> (std::ops::Range<i32>, std::ops::Range<i32>) {
    let layout = viewport_layout();
    (
        layout.world_x as i32..layout.world_right() as i32,
        layout.world_y as i32..layout.world_bottom() as i32,
    )
}

/// Whole-tile displacement closest to a sub-pixel screen offset (inverse of the diamond projection).
fn tile_delta_for_offset(xoff: i32, yoff: i32) -> (i32, i32) {
    let unit = FLOOR_TILE_WIDTH * SUBPIXEL_UNIT;
    (
        (xoff + 2 * yoff + unit / 2).div_euclid(unit),
        (xoff - 2 * yoff + unit / 2).div_euclid(unit),
    )
}

/// Per-tile draw position: tile coordinates, camera offset, and character offset (sub-pixel units).
#[derive(Copy, Clone)]
struct TilePos {
    x: usize,
    y: usize,
    cam_xoff: i32,
    cam_yoff: i32,
    ch_xoff: i32,
    ch_yoff: i32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum HoverHighlight {
    Character {
        x: usize,
        y: usize,
        alpha: u8,
    },
    Item {
        x: usize,
        y: usize,
        alpha: u8,
    },
    Floor {
        x: usize,
        y: usize,
        sprite_id: i32,
        alpha: u8,
    },
}

impl GameScene {
    /// Loads and caches the texture for a danger glyph.
    fn danger_glyph_texture(
        &mut self,
        gfx: &mut GraphicsCache<'_>,
        glyph: DangerGlyph,
    ) -> Option<usize> {
        let slot = match glyph {
            DangerGlyph::None => return None,
            DangerGlyph::Skull => 0,
            DangerGlyph::FlamingSkull => 1,
        };
        if let Some(id) = self.danger_glyph_ids[slot] {
            return Some(id);
        }

        let filename = danger_glyph_asset(glyph)?;
        let path = filepaths::get_asset_directory()
            .join("gfx")
            .join("danger_glyph")
            .join(filename);
        match gfx.load_texture_from_path(&path) {
            Ok(id) => {
                self.danger_glyph_ids[slot] = Some(id);
                Some(id)
            }
            Err(error) => {
                log::warn!("Failed to load danger glyph {}: {}", path.display(), error);
                None
            }
        }
    }

    /// Draw a single world sprite at `(tile_x, tile_y)` with camera and sub-tile offsets.
    /// Camera and sprite offsets are in [`SUBPIXEL_UNIT`] units.
    ///
    /// # Arguments
    ///
    /// * `lighting` - Shading model: unlit, classic tile darkness, or smooth
    ///   per-vertex light sampled along the sprite's ground footprint.
    /// * `light` - The anchor tile's wire light value (used by Classic).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_world_sprite(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        lighting: Lighting<'_>,
        sprite_id: i32,
        tile_x: usize,
        tile_y: usize,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
        xoff_sub: i32,
        yoff_sub: i32,
        light: u8,
    ) -> Result<(), String> {
        if sprite_id <= 0 {
            return Ok(());
        }

        let texture = gfx.get_texture(sprite_id as usize);
        let q = texture.query();
        let xs = q.width as i32 / 32;
        let ys = q.height as i32 / 32;
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(
            tile_x,
            tile_y,
            cam_xoff_sub + xoff_sub,
            cam_yoff_sub + yoff_sub,
        );
        let rx = ground_x - (xs * (FLOOR_TILE_WIDTH / 2)) as f32;
        let ry = ground_y + (FLOOR_TILE_HEIGHT - ys * 32) as f32;
        let (w, h) = (q.width as f32, q.height as f32);
        let dst = sdl2::rect::FRect::new(rx, ry, w, h);

        let factor = match lighting {
            Lighting::Unlit => 255,
            Lighting::Classic => {
                // C formula: channel = channel * LEFFECT / (darkness² + LEFFECT).
                mag_core::lighting::classic_color_mod(mag_core::lighting::darkness_bucket(light))
            }
            Lighting::Smooth(field) => {
                let shade = SpriteShade::sample(field, tile_x, tile_y, xoff_sub, yoff_sub, w);
                let verts = shade.vertices(rx, ry, w, h);
                if canvas
                    .render_geometry(&verts, Some(&*texture), &SPRITE_INDICES[..])
                    .is_ok()
                {
                    return Ok(());
                }
                // Geometry unsupported: fall back to a flat tint of the footprint mean.
                let c = mesh::to_color(shade.mean());
                texture.set_color_mod(c.r, c.g, c.b);
                let result = canvas.copy_f(texture, None, Some(dst));
                texture.set_color_mod(255, 255, 255);
                return result;
            }
        };

        if factor < 255 {
            texture.set_color_mod(factor, factor, factor);
        }
        let result = canvas.copy_f(texture, None, Some(dst));
        // Reset color modulation so next draw of this sprite is unaffected.
        if factor < 255 {
            gfx.get_texture(sprite_id as usize)
                .set_color_mod(255, 255, 255);
        }
        result
    }

    /// Draw a sprite with an additive highlight (used for hover effects).
    /// Camera and sprite offsets are in [`SUBPIXEL_UNIT`] units.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_world_sprite_highlight(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        sprite_id: i32,
        tile_x: usize,
        tile_y: usize,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
        xoff_sub: i32,
        yoff_sub: i32,
        alpha: u8,
    ) -> Result<(), String> {
        if sprite_id <= 0 || sprite_id as u16 == SPR_EMPTY {
            return Ok(());
        }

        let texture = gfx.get_texture(sprite_id as usize);
        let q = texture.query();
        let xs = q.width as i32 / 32;
        let ys = q.height as i32 / 32;
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(
            tile_x,
            tile_y,
            cam_xoff_sub + xoff_sub,
            cam_yoff_sub + yoff_sub,
        );
        let rx = ground_x - (xs * (FLOOR_TILE_WIDTH / 2)) as f32;
        let ry = ground_y + (FLOOR_TILE_HEIGHT - ys * 32) as f32;

        texture.set_blend_mode(sdl2::render::BlendMode::ADD);
        texture.set_alpha_mod(alpha);
        let result = canvas.copy_f(
            texture,
            None,
            Some(sdl2::rect::FRect::new(
                rx,
                ry,
                q.width as f32,
                q.height as f32,
            )),
        );
        texture.set_alpha_mod(255);
        texture.set_blend_mode(sdl2::render::BlendMode::BLEND);
        result
    }

    /// Draw a sprite highlight with a custom additive tint color.
    /// Camera and sprite offsets are in [`SUBPIXEL_UNIT`] units.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_world_sprite_tinted_highlight(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        sprite_id: i32,
        tile_x: usize,
        tile_y: usize,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
        xoff_sub: i32,
        yoff_sub: i32,
        alpha: u8,
        tint: Color,
    ) -> Result<(), String> {
        if sprite_id <= 0 || sprite_id as u16 == SPR_EMPTY {
            return Ok(());
        }

        let texture = gfx.get_texture(sprite_id as usize);
        let q = texture.query();
        let xs = q.width as i32 / 32;
        let ys = q.height as i32 / 32;
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(
            tile_x,
            tile_y,
            cam_xoff_sub + xoff_sub,
            cam_yoff_sub + yoff_sub,
        );
        let rx = ground_x - (xs * (FLOOR_TILE_WIDTH / 2)) as f32;
        let ry = ground_y + (FLOOR_TILE_HEIGHT - ys * 32) as f32;

        texture.set_blend_mode(sdl2::render::BlendMode::ADD);
        texture.set_alpha_mod(alpha);
        texture.set_color_mod(tint.r, tint.g, tint.b);
        let result = canvas.copy_f(
            texture,
            None,
            Some(sdl2::rect::FRect::new(
                rx,
                ry,
                q.width as f32,
                q.height as f32,
            )),
        );
        texture.set_color_mod(255, 255, 255);
        texture.set_alpha_mod(255);
        texture.set_blend_mode(sdl2::render::BlendMode::BLEND);
        result
    }

    /// Draw a darkened, vertically-flattened shadow beneath a character sprite.
    /// Ported from dd_shadow() in the original dd.c.
    /// Camera and sprite offsets are in [`SUBPIXEL_UNIT`] units.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_shadow(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        sprite_id: i32,
        tile_x: usize,
        tile_y: usize,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
        xoff_sub: i32,
        yoff_sub: i32,
    ) -> Result<(), String> {
        if sprite_id <= 0 {
            return Ok(());
        }

        // Original dd_shadow only renders shadows for character sprites in these ranges.
        let nr = sprite_id as u32;
        if !((2000..16336).contains(&nr) || nr > 17360) {
            return Ok(());
        }

        let texture = gfx.get_texture(sprite_id as usize);
        let q = texture.query();
        let xs = q.width as i32 / 32;
        let ys = q.height as i32 / 32;
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(
            tile_x,
            tile_y,
            cam_xoff_sub + xoff_sub,
            cam_yoff_sub + yoff_sub,
        );
        let rx = ground_x - (xs * (FLOOR_TILE_WIDTH / 2)) as f32;
        let ry = ground_y + (FLOOR_TILE_HEIGHT - ys * 32) as f32;

        // Shadow is placed at character's feet, flattened to 1/4 height.
        // disp=14 matches the original C code.
        let shadow_ry = ry + (ys * 32 - 14) as f32;
        let shadow_h = (q.height / 4).max(1);

        // Darken: black tint with partial alpha to simulate the v >>= 1 pixel halving.
        texture.set_color_mod(0, 0, 0);
        texture.set_alpha_mod(80);
        texture.set_blend_mode(sdl2::render::BlendMode::BLEND);

        let result = canvas.copy_ex_f(
            texture,
            None,
            Some(sdl2::rect::FRect::new(
                rx,
                shadow_ry,
                q.width as f32,
                shadow_h as f32,
            )),
            0.0,
            None,
            false,
            true,
        );

        // Reset texture state.
        texture.set_color_mod(255, 255, 255);
        texture.set_alpha_mod(255);

        result
    }

    /// Draw a diamond-shaped magic glow effect over a tile.
    /// Ported from dd_alphaeffect_magic_0() in the original dd.c.
    ///
    /// `alpha_mask`: bitmask of active channels (bit0=R/electric, bit1=G/green, bit2=B/cold).
    /// `strength`: intensity divider (higher = weaker glow), extracted from flag bits.
    /// Camera and sprite offsets are in [`SUBPIXEL_UNIT`] units.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_magic_effect(
        canvas: &mut Canvas<Window>,
        alpha_mask: u32,
        strength: u32,
        tile_x: usize,
        tile_y: usize,
        cam_xoff_sub: i32,
        cam_yoff_sub: i32,
        xoff_sub: i32,
        yoff_sub: i32,
    ) -> Result<(), String> {
        // Isometric projection for a 2×2 tile area (64×64 pixels), matching dd_alphaeffect_magic.
        // The glow is drawn point by point, so it sits on whole logical pixels.
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(
            tile_x,
            tile_y,
            cam_xoff_sub + xoff_sub,
            cam_yoff_sub + yoff_sub,
        );
        let rx = ground_x.round() as i32 - FLOOR_TILE_WIDTH;
        let ry = ground_y.round() as i32 - (FLOOR_TILE_WIDTH + FLOOR_TILE_HEIGHT);

        let str_div = strength.max(1) as i32;
        let strength_clamped = strength.clamp(1, 7) as i32;
        let age_alpha = (((8 - strength_clamped) * 255) / 7) as u8;

        // Draw the diamond glow as a series of horizontal lines using additive blending.
        // This avoids needing a streaming texture while closely matching the original effect.
        canvas.set_blend_mode(sdl2::render::BlendMode::ADD);

        let (x_bounds, y_bounds) = magic_effect_viewport_bounds();

        for y in 0..64i32 {
            let py = ry + y;
            if !y_bounds.contains(&py) {
                continue;
            }

            for x in 0..64i32 {
                let px = rx + x;
                if !x_bounds.contains(&px) {
                    continue;
                }

                // Diamond envelope — same formula as the original C code.
                let mut e: i32 = 32;
                if x < 32 {
                    e -= 32 - x;
                }
                if x > 31 {
                    e -= x - 31;
                }
                if y < 16 {
                    e -= 16 - y;
                }
                if y > 55 {
                    e -= (y - 55) * 2;
                }
                if e <= 0 {
                    continue;
                }
                e /= str_div;
                if e <= 0 {
                    continue;
                }

                // Scale to 0–255 range (original works with 0–31 in RGB565, ×8 ≈ 0–255).
                let r = if (alpha_mask & 1) != 0 {
                    (e * 8).min(255) as u8
                } else {
                    0u8
                };
                let g = if (alpha_mask & 2) != 0 {
                    (e * 8).min(255) as u8
                } else {
                    0u8
                };
                let b = if (alpha_mask & 4) != 0 {
                    (e * 8).min(255) as u8
                } else {
                    0u8
                };

                canvas.set_draw_color(Color::RGBA(r, g, b, age_alpha));
                let _ = canvas.draw_point(sdl2::rect::Point::new(px, py));
            }
        }

        canvas.set_blend_mode(sdl2::render::BlendMode::NONE);
        Ok(())
    }

    fn resolve_hover_highlight(&self, ps: &PlayerState) -> Option<HoverHighlight> {
        if ps.should_show_shop() {
            return None;
        }

        let (cam_xoff, cam_yoff) = self.camera_offsets(ps);
        if !Self::cursor_in_map_interaction_area(self.mouse_x, self.mouse_y, cam_xoff, cam_yoff) {
            return None;
        }
        let (mx, my) = Self::screen_to_map_tile(self.mouse_x, self.mouse_y, cam_xoff, cam_yoff)?;

        if self.effective_ctrl_held() || self.effective_alt_held() {
            let (sx, sy) = Self::nearest_tile_with_flag(ps, mx, my, ISCHAR)?;

            let tile = ps.map().tile_at_xy(sx, sy)?;
            if (tile.flags & INVIS) != 0 || tile.obj2 <= 0 {
                return None;
            }

            Some(HoverHighlight::Character {
                x: sx,
                y: sy,
                alpha: 140,
            })
        } else if self.effective_shift_held() && ps.character_info().citem == 0 {
            // Snap to nearest item tile only when the hand is empty.
            let (sx, sy) = Self::nearest_tile_with_flag(ps, mx, my, ISITEM)?;

            let tile = ps.map().tile_at_xy(sx, sy)?;
            if (tile.flags & INVIS) != 0 {
                return None;
            }

            let alpha = if (tile.flags & ISUSABLE) != 0 {
                150
            } else {
                120
            };

            Some(HoverHighlight::Item {
                x: sx,
                y: sy,
                alpha,
            })
        } else {
            let tile = ps.map().tile_at_xy(mx, my)?;
            if (tile.flags & INVIS) != 0 {
                return None;
            }

            let sprite_id = if tile.back > 0 {
                tile.back
            } else {
                i32::from(tile.ba_sprite)
            };

            Some(HoverHighlight::Floor {
                x: mx,
                y: my,
                sprite_id,
                alpha: 96,
            })
        }
    }

    /// Determines the context-sensitive helper text label to display near the
    /// mouse cursor, based on the current modifier keys, hand state, and what
    /// the cursor is hovering over.
    ///
    /// Returns `None` when no text should be shown (e.g. shop is open or
    /// cursor is outside the map interaction area).
    ///
    /// # Arguments
    ///
    /// * `ps` - Current player state (map, character info).
    ///
    /// # Returns
    ///
    /// An action label string such as `"WALK"`, `"ATTACK"`, etc., or `None`.
    pub(super) fn resolve_helper_text(&self, ps: &PlayerState) -> Option<&'static str> {
        if ps.should_show_shop() {
            // Show context action text while the shared shop/depot/grave panel is open.
            return self.shop_panel.hovered_item_label(
                ps.shop_target().nr(),
                ps.shop_is_grave(),
                ps.character_info().citem,
            );
        }
        if self.inventory_panel.is_visible() && self.inventory_panel.is_cursor_over_panel() {
            return self
                .inventory_panel
                .hovered_label(self.effective_shift_held());
        }

        let (cam_xoff, cam_yoff) = self.camera_offsets(ps);
        if !Self::cursor_in_map_interaction_area(self.mouse_x, self.mouse_y, cam_xoff, cam_yoff) {
            return None;
        }
        let (mx, my) = Self::screen_to_map_tile(self.mouse_x, self.mouse_y, cam_xoff, cam_yoff)?;

        let citem = ps.character_info().citem;
        let has_item = citem > 0;

        if self.effective_alt_held() && Self::nearest_tile_with_flag(ps, mx, my, ISCHAR).is_some() {
            return Some("LOOK");
        }

        if self.effective_ctrl_held() && Self::nearest_tile_with_flag(ps, mx, my, ISCHAR).is_some()
        {
            return if has_item {
                Some("GIVE")
            } else {
                Some("ATTACK")
            };
        }

        if self.effective_shift_held() {
            // "USE" has highest priority when the cursor is over a usable tile,
            // even if the player is holding an item.
            if let Some((sx, sy)) = Self::nearest_tile_with_flag(ps, mx, my, ISITEM) {
                if let Some(tile) = ps.map().tile_at_xy(sx, sy)
                    && (tile.flags & ISUSABLE) != 0
                {
                    return Some("USE");
                }
                // Not usable — pick up only when hand is empty.
                if !has_item {
                    return Some("PICK UP");
                }
            }
            if has_item {
                return Some("DROP");
            }
        }

        Some("WALK")
    }

    /// Pass 1: background/terrain sprites, floor hover highlight, and the walk-target marker.
    ///
    /// `pass` selects which part of the floor is drawn (see [`FloorPass`]);
    /// tiles are always visited in the legacy painter order.
    #[allow(clippy::too_many_arguments)]
    fn draw_background_pass(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        lighting: Lighting<'_>,
        hover_highlight: Option<HoverHighlight>,
        cam_xoff: i32,
        cam_yoff: i32,
        pass: FloorPass,
    ) -> Result<(), String> {
        let map = ps.map();

        // Legacy eng_display order: y descending.
        for y in (0..TILEY).rev() {
            for x in 0..TILEX {
                let Some(tile) = map.tile_at_xy(x, y) else {
                    continue;
                };

                // Hidden tiles show the empty-tile pattern at full brightness,
                // as the legacy client did.
                let hidden = (tile.flags & INVIS) != 0;
                let ba = if hidden {
                    SPR_EMPTY as i16
                } else if tile.back > 0 {
                    tile.back as i16
                } else {
                    tile.ba_sprite
                };
                if ba <= 0 {
                    continue;
                }

                let draw_floor = match pass {
                    FloorPass::All => true,
                    FloorPass::Visible => !hidden,
                    FloorPass::HiddenAndExtras => hidden,
                    FloorPass::Extras => false,
                };
                if draw_floor {
                    Self::draw_world_sprite(
                        canvas,
                        gfx,
                        if hidden { Lighting::Unlit } else { lighting },
                        i32::from(ba),
                        x,
                        y,
                        cam_xoff,
                        cam_yoff,
                        0,
                        0,
                        tile.light,
                    )?;
                }

                if pass != FloorPass::Visible {
                    Self::draw_floor_extras(
                        canvas,
                        gfx,
                        ps,
                        lighting,
                        hover_highlight,
                        tile,
                        x,
                        y,
                        cam_xoff,
                        cam_yoff,
                    )?;
                }
            }
        }

        Ok(())
    }

    /// Draws the floor hover highlight and walk-target marker for one tile.
    #[allow(clippy::too_many_arguments)]
    fn draw_floor_extras(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        lighting: Lighting<'_>,
        hover_highlight: Option<HoverHighlight>,
        tile: &CMapTile,
        x: usize,
        y: usize,
        cam_xoff: i32,
        cam_yoff: i32,
    ) -> Result<(), String> {
        if let Some(HoverHighlight::Floor {
            x: hx,
            y: hy,
            sprite_id,
            alpha,
        }) = hover_highlight
            && hx == x
            && hy == y
        {
            Self::draw_world_sprite_highlight(
                canvas, gfx, sprite_id, x, y, cam_xoff, cam_yoff, 0, 0, alpha,
            )?;
        }

        let ci = ps.character_info();
        if ci.goto_x == i32::from(tile.x) && ci.goto_y == i32::from(tile.y) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 31, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }
        Ok(())
    }

    /// Multiplies the Smooth floor lightmap over everything drawn so far.
    ///
    /// # Returns
    ///
    /// * The SDL error if the lightmap texture cannot be created, updated or
    ///   drawn.
    fn draw_floor_lightmap(
        &mut self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        field: &LightField,
        cam_xoff: i32,
        cam_yoff: i32,
    ) -> Result<(), String> {
        let layout = mesh::build_floor_lightmap(
            field,
            cam_xoff,
            cam_yoff,
            &mut self.lightmap_pixels,
            &mut self.lightmap_scratch,
        );
        let texture = gfx.lightmap_texture(layout.cols as u32, layout.rows as u32)?;
        texture
            .update(None, &self.lightmap_pixels, layout.cols * 4)
            .map_err(|e| e.to_string())?;
        canvas.copy_f(texture, None, Some(layout.dst_rect()))
    }

    /// Applies the hide-walls substitution to a tile's object sprite, matching
    /// `eng_display()` in the original `engine.c`.
    ///
    /// - When `hide` is off or [`Self::autohide`] keeps the tile at full height,
    ///   returns `obj` unchanged.
    /// - For `ISITEM` tiles (which include mine walls), mine-wall sprites that
    ///   the player is not directly facing are replaced with their low cutaway
    ///   stub via [`mine_wall_sprite`]; all other items (including a faced mine
    ///   wall) stay at `obj`.
    /// - For non-`ISITEM` tiles (static scenery/wall `fsprite`s), returns
    ///   `obj + 1` (the paired hidden cutaway sprite).
    fn resolve_object_sprite(
        obj: i32,
        is_item: bool,
        x: usize,
        y: usize,
        dir: i32,
        hide: bool,
    ) -> i32 {
        if !hide || Self::autohide(x, y) {
            return obj;
        }
        if is_item {
            if let Some(sprite) = mine_wall_sprite(obj)
                && !Self::facing(x, y, dir)
            {
                return sprite;
            }
            return obj;
        }
        obj + 1
    }

    /// Returns the resolved object sprite for a tile if it should be considered
    /// as a nameplate occluder in [`Self::character_occluded`].
    ///
    /// Invisible tiles and non-mine-wall items are ignored; static scenery
    /// (`!ISITEM`) and mine walls (`ISITEM` with a [`mine_wall_sprite`] match)
    /// resolve through [`Self::resolve_object_sprite`] so full-height mine walls
    /// occlude characters behind them while hidden cutaway stubs do not.
    fn occluding_object_sprite(
        obj1: i32,
        flags: u32,
        x: usize,
        y: usize,
        dir: i32,
        hide: bool,
    ) -> Option<i32> {
        if obj1 <= 0 || (flags & INVIS) != 0 {
            return None;
        }
        let is_item = (flags & ISITEM) != 0;
        if is_item && mine_wall_sprite(obj1).is_none() {
            return None;
        }
        Some(Self::resolve_object_sprite(obj1, is_item, x, y, dir, hide))
    }

    /// Render all world tiles in two painter-order passes (backgrounds, then
    /// objects/characters/effects). This is the main world-drawing entry point.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_world(
        &mut self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        shadows_enabled: bool,
        spell_effects_enabled: bool,
        show_names: bool,
        show_proz: bool,
        show_danger_glyphs: bool,
        hide: bool,
        lighting_mode: LightingMode,
        camera_shake: (i32, i32),
    ) -> Result<(), String> {
        let smooth = lighting_mode == LightingMode::Smooth && !self.smooth_lighting_failed;
        let mut field = std::mem::take(&mut self.light_field);
        if smooth {
            let now = std::time::Instant::now();
            let dt = self
                .last_light_update
                .map_or(f32::INFINITY, |t| now.duration_since(t).as_secs_f32());
            self.last_light_update = Some(now);
            let time = now.duration_since(self.light_epoch).as_secs_f32();
            let sources = self.light_source_inputs(ps.map(), time);
            field.update(ps.map(), &sources, dt);
        } else {
            self.last_light_update = None;
        }
        let result = self.draw_world_lit(
            canvas,
            gfx,
            ps,
            &field,
            smooth,
            shadows_enabled,
            spell_effects_enabled,
            show_names,
            show_proz,
            show_danger_glyphs,
            hide,
            camera_shake,
        );
        self.light_field = field;
        result
    }

    /// Builds this frame's light sources from the map: character lights
    /// follow the character's interpolated walking offset, and every source
    /// gets a subtle deterministic flicker.
    ///
    /// # Arguments
    ///
    /// * `map` - Current client map.
    /// * `time` - Seconds since the scene's light epoch.
    ///
    /// # Returns
    ///
    /// * Source inputs for [`LightField::update`].
    fn light_source_inputs(&self, map: &GameMap, time: f32) -> Vec<SourceInput> {
        map.light_sources()
            .iter()
            .map(|s| {
                let (mut u, mut v) = (s.x as f32, s.y as f32);
                let tile = (s.x >= 0 && s.y >= 0)
                    .then(|| map.tile_at_xy(s.x as usize, s.y as usize))
                    .flatten();
                if s.kind == LightSourceKind::Character
                    && let Some(tile) = tile
                {
                    let (ox, oy) = self.world_interpolator.character_offset(map, tile);
                    let (du, dv) = mesh::screen_to_tile_delta(
                        ox as f32 / SUBPIXEL_UNIT as f32,
                        oy as f32 / SUBPIXEL_UNIT as f32,
                    );
                    u += du;
                    v += dv;
                }
                let seed = tile.map_or(0, |t| {
                    u32::from(t.x).wrapping_mul(73_856_093)
                        ^ u32::from(t.y).wrapping_mul(19_349_663)
                }) ^ s.kind as u32;
                SourceInput {
                    tile_x: s.x,
                    tile_y: s.y,
                    u,
                    v,
                    strength: f32::from(s.strength) * field::flicker(time, seed),
                }
            })
            .collect()
    }

    /// Body of [`Self::draw_world`] once the light field is up to date.
    #[allow(clippy::too_many_arguments)]
    fn draw_world_lit(
        &mut self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        field: &LightField,
        smooth: bool,
        shadows_enabled: bool,
        spell_effects_enabled: bool,
        show_names: bool,
        show_proz: bool,
        show_danger_glyphs: bool,
        hide: bool,
        camera_shake: (i32, i32),
    ) -> Result<(), String> {
        let map = ps.map();
        let (cam_xoff_base, cam_yoff_base) = self.camera_offsets(ps);
        let cam_xoff = cam_xoff_base + camera_shake.0 * SUBPIXEL_UNIT;
        let cam_yoff = cam_yoff_base + camera_shake.1 * SUBPIXEL_UNIT;
        let hover_highlight = self.resolve_hover_highlight(ps);

        let mut lighting = if smooth {
            Lighting::Smooth(field)
        } else {
            Lighting::Classic
        };
        if smooth {
            Self::draw_background_pass(
                canvas,
                gfx,
                ps,
                Lighting::Unlit,
                hover_highlight,
                cam_xoff,
                cam_yoff,
                FloorPass::Visible,
            )?;
            let started = std::time::Instant::now();
            let lit = self.draw_floor_lightmap(canvas, gfx, field, cam_xoff, cam_yoff);
            self.perf_profiler.record_sample(
                super::perf_profiler::PerfLabel::DrawLighting,
                started.elapsed(),
            );
            let mut after_lightmap = FloorPass::Extras;
            if let Err(e) = lit {
                log::warn!("Smooth lighting unavailable ({e}); falling back to Classic");
                self.smooth_lighting_failed = true;
                lighting = Lighting::Classic;
                after_lightmap = FloorPass::HiddenAndExtras;
            }
            Self::draw_background_pass(
                canvas,
                gfx,
                ps,
                lighting,
                hover_highlight,
                cam_xoff,
                cam_yoff,
                after_lightmap,
            )?;
        } else {
            Self::draw_background_pass(
                canvas,
                gfx,
                ps,
                Lighting::Classic,
                hover_highlight,
                cam_xoff,
                cam_yoff,
                FloorPass::All,
            )?;
        }

        // A walking character is painted in the slot of the tile it is visually nearest to,
        // not the tile that owns it, so it sorts correctly against neighbouring objects.
        let mut incoming: HashMap<(usize, usize), Vec<TilePos>> = HashMap::new();
        for y in 0..TILEY {
            for x in 0..TILEX {
                let Some(tile) = map.tile_at_xy(x, y) else {
                    continue;
                };
                if tile.ch_nr == 0 && tile.obj2 <= 0 && tile.ch_sprite == 0 {
                    continue;
                }
                let pos = self.tile_pos(map, tile, x, y, cam_xoff, cam_yoff);
                let slot = Self::draw_slot(ps, pos);
                if slot != (x, y) {
                    incoming.entry(slot).or_default().push(pos);
                }
            }
        }

        // Pass 2: Objects/characters/markers/effects (legacy eng_display order: y descending).
        let mut deferred_nameplates: Vec<TilePos> = Vec::new();
        for y in (0..TILEY).rev() {
            for x in 0..TILEX {
                let Some(tile) = map.tile_at_xy(x, y) else {
                    continue;
                };

                if (tile.flags & INVIS) != 0 {
                    continue;
                }

                let pos = self.tile_pos(map, tile, x, y, cam_xoff, cam_yoff);

                Self::draw_tile_object(
                    canvas,
                    gfx,
                    ps,
                    lighting,
                    tile,
                    pos,
                    hover_highlight,
                    hide,
                )?;
                let own = (Self::draw_slot(ps, pos) == (x, y)).then_some(pos);
                let movers = incoming.get(&(x, y)).into_iter().flatten().copied();
                for cpos in own.into_iter().chain(movers) {
                    let Some(ctile) = map.tile_at_xy(cpos.x, cpos.y) else {
                        continue;
                    };
                    Self::draw_tile_character(
                        canvas,
                        gfx,
                        ps,
                        lighting,
                        ctile,
                        cpos,
                        hover_highlight,
                        shadows_enabled,
                    )?;
                    // A character hidden behind an object keeps its label hidden too (painter
                    // order). Otherwise the label is drawn last so nearby tall sprites can't
                    // clip it while the character walks between tiles.
                    if ctile.ch_nr != 0 && !Self::character_occluded(gfx, ps, ctile, cpos, hide) {
                        deferred_nameplates.push(cpos);
                    } else {
                        self.draw_tile_nameplate(
                            canvas,
                            gfx,
                            ps,
                            ctile,
                            cpos,
                            show_names,
                            show_proz,
                            show_danger_glyphs,
                        )?;
                    }
                }
                Self::draw_tile_markers(canvas, gfx, ps, lighting, tile, pos)?;
                Self::draw_tile_overlays(canvas, gfx, lighting, tile, pos, spell_effects_enabled)?;
            }
        }

        for pos in deferred_nameplates {
            if let Some(tile) = map.tile_at_xy(pos.x, pos.y) {
                self.draw_tile_nameplate(
                    canvas,
                    gfx,
                    ps,
                    tile,
                    pos,
                    show_names,
                    show_proz,
                    show_danger_glyphs,
                )?;
            }
        }

        Ok(())
    }

    /// Builds the draw position for the tile at `(x, y)` with its interpolated character offset.
    fn tile_pos(
        &self,
        map: &GameMap,
        tile: &CMapTile,
        x: usize,
        y: usize,
        cam_xoff: i32,
        cam_yoff: i32,
    ) -> TilePos {
        let (ch_xoff, ch_yoff) = self.world_interpolator.character_offset(map, tile);
        TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ch_xoff,
            ch_yoff,
        }
    }

    /// Returns the painter-order slot for the character owned by `pos`: the tile nearest to
    /// where it is currently drawn, falling back to its own tile if that is off-grid or invisible.
    fn draw_slot(ps: &PlayerState, pos: TilePos) -> (usize, usize) {
        let (dx, dy) = tile_delta_for_offset(pos.ch_xoff, pos.ch_yoff);
        let (vx, vy) = (pos.x as i32 + dx, pos.y as i32 + dy);
        if (0..TILEX as i32).contains(&vx)
            && (0..TILEY as i32).contains(&vy)
            && let Some(t) = ps.map().tile_at_xy(vx as usize, vy as usize)
            && (t.flags & INVIS) == 0
        {
            (vx as usize, vy as usize)
        } else {
            (pos.x, pos.y)
        }
    }

    /// Screen rect of a sprite placed on a tile, matching [`Self::draw_world_sprite`]
    /// (rounded down to whole logical pixels for overlap tests).
    fn world_sprite_rect(
        gfx: &mut GraphicsCache<'_>,
        sprite_id: i32,
        x: usize,
        y: usize,
        cam_xoff: i32,
        cam_yoff: i32,
    ) -> sdl2::rect::Rect {
        let q = gfx.get_texture(sprite_id as usize).query();
        let (ground_x, ground_y) = Self::tile_ground_diamond_origin(x, y, cam_xoff, cam_yoff);
        sdl2::rect::Rect::new(
            ground_x.floor() as i32 - (q.width as i32 / 32) * (FLOOR_TILE_WIDTH / 2),
            ground_y.floor() as i32 + FLOOR_TILE_HEIGHT - (q.height as i32 / 32) * 32,
            q.width,
            q.height,
        )
    }

    /// Returns `true` when objects drawn after this tile's character cover at least half
    /// of its sprite (e.g. a player hiding behind a tree).
    fn character_occluded(
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        tile: &CMapTile,
        pos: TilePos,
        hide: bool,
    ) -> bool {
        let ch = if tile.obj2 > 0 {
            tile.obj2
        } else {
            i32::from(tile.ch_sprite)
        };
        if ch <= 0 {
            return false;
        }
        let map = ps.map();
        let dir = ps.character_info().dir;
        let ch_rect = Self::world_sprite_rect(
            gfx,
            ch,
            pos.x,
            pos.y,
            pos.cam_xoff + pos.ch_xoff,
            pos.cam_yoff + pos.ch_yoff,
        );
        let covered = ch_rect.width() * ch_rect.height() / 2;

        // Tiles drawn after the character's slot: smaller y, or same y with larger x.
        let (slot_x, slot_y) = Self::draw_slot(ps, pos);
        for oy in (0..=slot_y).rev() {
            let first_x = if oy == slot_y { slot_x + 1 } else { 0 };
            for ox in first_x..TILEX {
                let Some(other) = map.tile_at_xy(ox, oy) else {
                    continue;
                };
                let Some(obj) =
                    Self::occluding_object_sprite(other.obj1, other.flags, ox, oy, dir, hide)
                else {
                    continue;
                };
                let obj_rect =
                    Self::world_sprite_rect(gfx, obj, ox, oy, pos.cam_xoff, pos.cam_yoff);
                if let Some(overlap) = ch_rect.intersection(obj_rect)
                    && overlap.width() * overlap.height() >= covered
                {
                    return true;
                }
            }
        }
        false
    }

    /// Draws a tile's object sprite and its item hover highlight.
    fn draw_tile_object(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        lighting: Lighting<'_>,
        tile: &CMapTile,
        pos: TilePos,
        hover_highlight: Option<HoverHighlight>,
        hide: bool,
    ) -> Result<(), String> {
        if tile.obj1 <= 0 {
            return Ok(());
        }
        let TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ..
        } = pos;
        let is_item = (tile.flags & ISITEM) != 0;
        let obj =
            Self::resolve_object_sprite(tile.obj1, is_item, x, y, ps.character_info().dir, hide);

        Self::draw_world_sprite(
            canvas, gfx, lighting, obj, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
        )?;

        if let Some(HoverHighlight::Item {
            x: hx,
            y: hy,
            alpha,
        }) = hover_highlight
            && hx == x
            && hy == y
        {
            Self::draw_world_sprite_highlight(
                canvas, gfx, obj, x, y, cam_xoff, cam_yoff, 0, 0, alpha,
            )?;
        }
        Ok(())
    }

    /// Draws a tile's character: shadow, sprite, hover/selection highlights, and target markers.
    fn draw_tile_character(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        lighting: Lighting<'_>,
        tile: &CMapTile,
        pos: TilePos,
        hover_highlight: Option<HoverHighlight>,
        shadows_enabled: bool,
    ) -> Result<(), String> {
        let TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ch_xoff,
            ch_yoff,
        } = pos;
        let ci = ps.character_info();

        // Shadow (before character sprite, matching engine.c line 789).
        if shadows_enabled {
            Self::draw_shadow(
                canvas,
                gfx,
                tile.obj2,
                x,
                y,
                cam_xoff,
                cam_yoff,
                ch_xoff,
                ch_yoff + 4 * SUBPIXEL_UNIT,
            )?;
        }

        let ch = if tile.obj2 > 0 {
            tile.obj2
        } else {
            i32::from(tile.ch_sprite)
        };
        Self::draw_world_sprite(
            canvas, gfx, lighting, ch, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff, tile.light,
        )?;

        if let Some(HoverHighlight::Character {
            x: hx,
            y: hy,
            alpha,
        }) = hover_highlight
            && hx == x
            && hy == y
        {
            Self::draw_world_sprite_highlight(
                canvas, gfx, ch, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff, alpha,
            )?;
        }

        if ps.selected_char() != 0 && ps.selected_char() == tile.ch_nr {
            Self::draw_world_sprite_tinted_highlight(
                canvas,
                gfx,
                ch,
                x,
                y,
                cam_xoff,
                cam_yoff,
                ch_xoff,
                ch_yoff,
                176,
                Color::RGB(48, 255, 96),
            )?;
        }

        if ci.attack_cn != 0 && ci.attack_cn == i32::from(tile.ch_nr) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 34, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff, tile.light,
            )?;
        }

        if ci.misc_action == DR_GIVE as i32 && ci.misc_target1 == i32::from(tile.ch_id) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 45, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff, tile.light,
            )?;
        }

        Ok(())
    }

    /// Draws a tile's nameplate: optional danger glyph plus name and/or health percentage.
    #[allow(clippy::too_many_arguments)]
    fn draw_tile_nameplate(
        &mut self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        tile: &CMapTile,
        pos: TilePos,
        show_names: bool,
        show_proz: bool,
        show_danger_glyphs: bool,
    ) -> Result<(), String> {
        let TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ch_xoff,
            ch_yoff,
        } = pos;

        // Nameplate (same pass as character sprites in engine.c).
        if tile.ch_nr != 0 && (show_names || show_proz) {
            let is_center = x == TILEX / 2 && y == TILEY / 2;

            let name: Option<String> = if show_names {
                if is_center {
                    let own =
                        mag_core::string_operations::c_string_to_str(&ps.character_info().name);
                    if !own.is_empty() {
                        Some(own.to_owned())
                    } else {
                        None
                    }
                } else {
                    ps.lookup_name(tile.ch_nr, tile.ch_id).map(|s| s.to_owned())
                }
            } else {
                None
            };

            let proz: Option<u8> = if show_proz && tile.ch_proz != 0 {
                Some(tile.ch_proz)
            } else {
                None
            };

            let text = nameplate_text(show_names, show_proz, name.as_deref(), proz);

            if !text.is_empty() {
                // dd_gputtext formula (ported from engine.c + nameplates.rs):
                // horizontally centered, shifted 64px up relative to sprite origin.
                // The character offset is folded into the camera offset so the
                // nameplate is rounded to whole pixels exactly once, in lockstep
                // with the character sprite it labels.
                let (np_ground_x, np_ground_y) =
                    Self::tile_ground_diamond_origin(x, y, cam_xoff + ch_xoff, cam_yoff + ch_yoff);
                // Lay out on whole pixels, then re-apply the sprite's device-pixel fraction.
                let (frac_x, frac_y) = (
                    np_ground_x - np_ground_x.floor(),
                    np_ground_y - np_ground_y.floor(),
                );
                let glyph = tile.danger_glyph();
                let glyph_h = danger_glyph_height(glyph);
                let glyph_id = if show_danger_glyphs {
                    self.danger_glyph_texture(gfx, glyph)
                } else {
                    None
                };
                let glyph_width = glyph_id.map(|id| {
                    let (tex_w, tex_h) = gfx.query_texture_size(id);
                    danger_glyph_width(tex_w, tex_h, glyph_h)
                });
                let layout = nameplate_layout(np_ground_x.floor() as i32, &text, glyph_width);
                let np_ry = np_ground_y.floor() as i32 - PERCENT_HEALTH_TEXT_OFFSET_Y;
                if let (Some(glyph_id), Some(glyph_x), Some(glyph_w)) =
                    (glyph_id, layout.glyph_x, glyph_width)
                {
                    let glyph_y = np_ry - (glyph_h - font_cache::BITMAP_GLYPH_H as i32) / 2;
                    canvas.copy_f(
                        gfx.get_texture(glyph_id),
                        None,
                        Some(sdl2::rect::FRect::new(
                            glyph_x as f32 + frac_x,
                            glyph_y as f32 + frac_y,
                            glyph_w as f32,
                            glyph_h as f32,
                        )),
                    )?;
                }
                font_cache::draw_text_f(
                    canvas,
                    gfx,
                    1,
                    &text,
                    layout.text_x as f32 + frac_x,
                    np_ry as f32 + frac_y,
                    font_cache::TextStyle::drop_shadow(),
                )?;
            }
        }
        Ok(())
    }

    /// Draws the pending drop/pickup/use action markers on a tile.
    fn draw_tile_markers(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        lighting: Lighting<'_>,
        tile: &CMapTile,
        pos: TilePos,
    ) -> Result<(), String> {
        let TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ..
        } = pos;
        let ci = ps.character_info();

        if ci.misc_action == DR_DROP as i32
            && ci.misc_target1 == i32::from(tile.x)
            && ci.misc_target2 == i32::from(tile.y)
        {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 32, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }
        if ci.misc_action == DR_PICKUP as i32
            && ci.misc_target1 == i32::from(tile.x)
            && ci.misc_target2 == i32::from(tile.y)
        {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 33, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }
        if ci.misc_action == DR_USE as i32
            && ci.misc_target1 == i32::from(tile.x)
            && ci.misc_target2 == i32::from(tile.y)
        {
            Self::draw_world_sprite(
                canvas, gfx, lighting, 45, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }

        Ok(())
    }

    /// Draws injury, death, tomb, and magic-glow overlays on a tile.
    fn draw_tile_overlays(
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        lighting: Lighting<'_>,
        tile: &CMapTile,
        pos: TilePos,
        spell_effects_enabled: bool,
    ) -> Result<(), String> {
        let TilePos {
            x,
            y,
            cam_xoff,
            cam_yoff,
            ch_xoff,
            ch_yoff,
        } = pos;

        if let Some(sprite) = injured_sprite(tile.flags) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, sprite, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff,
                tile.light,
            )?;
        }

        if let Some(sprite) = death_sprite(tile.flags) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, sprite, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }

        if let Some(sprite) = tomb_sprite(tile.flags) {
            Self::draw_world_sprite(
                canvas, gfx, lighting, sprite, x, y, cam_xoff, cam_yoff, 0, 0, tile.light,
            )?;
        }

        // Magic spell effects (EMAGIC/GMAGIC/CMAGIC diamond glows).
        // Matches engine.c lines 846–860.
        if spell_effects_enabled
            && let Some((alpha_mask, alphastr)) = magic_effect_params(tile.flags)
        {
            Self::draw_magic_effect(
                canvas, alpha_mask, alphastr, x, y, cam_xoff, cam_yoff, ch_xoff, ch_yoff,
            )?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DANGER_GLYPH_GAP, FLOOR_TILE_HEIGHT, GameScene, HoverHighlight, danger_glyph_width,
        death_sprite, injured_sprite, magic_effect_params, magic_effect_viewport_bounds,
        mine_wall_sprite, nameplate_layout, nameplate_text, tile_delta_for_offset, tomb_sprite,
    };
    use crate::constants::viewport_layout;
    use crate::font_cache::{self, BITMAP_GLYPH_ADVANCE};
    use crate::player_state::PlayerState;
    use crate::types::map::SUBPIXEL_UNIT;
    use mag_core::constants::{
        EMAGIC, GMAGIC, INJURED, INJURED1, INJURED2, INVIS, ISCHAR, ISITEM, TILEX, TILEY,
    };

    const DANGER_GLYPH_SIZE: i32 = 16;

    #[test]
    fn resolve_object_sprite_hides_isitem_mine_walls_matching_c_engine() {
        let cx = TILEX / 2;
        let cy = TILEY / 2;
        let front = (cx + 1, cy); // !autohide, east of player
        let behind = (cx - 1, cy + 1); // autohide == true (behind player)

        // Hide disabled: everything stays full height.
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, front.0, front.1, 3, false),
            16350
        );
        assert_eq!(
            GameScene::resolve_object_sprite(1200, false, front.0, front.1, 3, false),
            1200
        );

        // Hide enabled, ISITEM mine wall not faced and not in autohide quadrant -> stub.
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, front.0, front.1, 3, true),
            457
        );
        assert_eq!(
            GameScene::resolve_object_sprite(16358, true, front.0, front.1, 3, true),
            456
        );

        // Hide enabled, ISITEM mine wall directly faced in each cardinal direction -> full wall.
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, cx + 1, cy, 1, true),
            16350
        );
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, cx - 1, cy, 2, true),
            16350
        );
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, cx, cy - 1, 3, true),
            16350
        );
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, cx, cy + 1, 4, true),
            16350
        );

        // Hide enabled, ISITEM mine wall in autohide quadrant -> full wall.
        assert_eq!(
            GameScene::resolve_object_sprite(16350, true, behind.0, behind.1, 1, true),
            16350
        );

        // Hide enabled, excluded rubble stage or regular ISITEM -> unchanged.
        assert_eq!(
            GameScene::resolve_object_sprite(16357, true, front.0, front.1, 3, true),
            16357
        );
        assert_eq!(
            GameScene::resolve_object_sprite(500, true, front.0, front.1, 3, true),
            500
        );

        // Hide enabled, non-ISITEM scenery/wall (even in mine-wall sprite range) -> obj + 1.
        assert_eq!(
            GameScene::resolve_object_sprite(1200, false, front.0, front.1, 3, true),
            1201
        );
        assert_eq!(
            GameScene::resolve_object_sprite(16350, false, front.0, front.1, 3, true),
            16351
        );
        // Non-ISITEM in autohide quadrant -> unchanged.
        assert_eq!(
            GameScene::resolve_object_sprite(1200, false, behind.0, behind.1, 3, true),
            1200
        );
    }

    #[test]
    fn occluding_object_sprite_includes_mine_walls_and_skips_other_items() {
        let cx = TILEX / 2;
        let cy = TILEY / 2;
        let front = (cx + 1, cy);

        // Regular static wall resolves normally.
        assert_eq!(
            GameScene::occluding_object_sprite(1200, 0, front.0, front.1, 3, false),
            Some(1200)
        );
        assert_eq!(
            GameScene::occluding_object_sprite(1200, 0, front.0, front.1, 3, true),
            Some(1201)
        );

        // Non-mine-wall items and rubble stages are ignored.
        assert_eq!(
            GameScene::occluding_object_sprite(500, ISITEM, front.0, front.1, 3, false),
            None
        );
        assert_eq!(
            GameScene::occluding_object_sprite(16357, ISITEM, front.0, front.1, 3, false),
            None
        );

        // Mine walls participate in occlusion using their resolved sprite (full vs stub).
        assert_eq!(
            GameScene::occluding_object_sprite(16350, ISITEM, front.0, front.1, 3, false),
            Some(16350)
        );
        assert_eq!(
            GameScene::occluding_object_sprite(16350, ISITEM, front.0, front.1, 1, true),
            Some(16350)
        );
        assert_eq!(
            GameScene::occluding_object_sprite(16350, ISITEM, front.0, front.1, 3, true),
            Some(457)
        );

        // Invisible or empty tiles never occlude.
        assert_eq!(
            GameScene::occluding_object_sprite(16350, ISITEM | INVIS, front.0, front.1, 3, false),
            None
        );
        assert_eq!(
            GameScene::occluding_object_sprite(0, 0, front.0, front.1, 3, false),
            None
        );
    }

    #[test]
    fn tile_delta_for_offset_snaps_to_nearest_tile() {
        let px = SUBPIXEL_UNIT;
        assert_eq!(tile_delta_for_offset(0, 0), (0, 0));
        assert_eq!(tile_delta_for_offset(3 * px, px), (0, 0));
        assert_eq!(tile_delta_for_offset(16 * px, 8 * px), (1, 0));
        assert_eq!(tile_delta_for_offset(16 * px, -8 * px), (0, 1));
        assert_eq!(tile_delta_for_offset(-32 * px, 0), (-1, -1));
    }

    #[test]
    fn mine_wall_sprite_maps_ranges_and_skips_exceptions() {
        assert_eq!(mine_wall_sprite(16335), None);
        assert_eq!(mine_wall_sprite(16336), Some(457));
        assert_eq!(mine_wall_sprite(16357), None);
        assert_eq!(mine_wall_sprite(16358), Some(456));
        assert_eq!(mine_wall_sprite(16420), Some(467));
        assert_eq!(mine_wall_sprite(16421), None);
        assert_eq!(mine_wall_sprite(16422), None);
    }

    #[test]
    fn nameplate_text_combines_name_and_health() {
        assert_eq!(
            nameplate_text(true, true, Some("Grolm"), Some(80)),
            "Grolm 80%"
        );
        assert_eq!(nameplate_text(true, true, Some(""), Some(80)), "80%");
        assert_eq!(nameplate_text(true, true, None, Some(80)), "80%");
        assert_eq!(nameplate_text(true, false, Some("Grolm"), None), "Grolm");
        assert_eq!(nameplate_text(false, true, Some("Grolm"), Some(5)), "5%");
        assert_eq!(nameplate_text(true, true, Some("Grolm"), None), "Grolm");
        assert_eq!(nameplate_text(false, false, Some("Grolm"), Some(5)), "");
    }

    #[test]
    fn injured_sprite_requires_exact_flag_combination() {
        assert_eq!(injured_sprite(0), None);
        assert_eq!(injured_sprite(INJURED1), None);
        assert_eq!(injured_sprite(INJURED), Some(1079));
        assert_eq!(injured_sprite(INJURED | INJURED1), Some(1080));
        assert_eq!(injured_sprite(INJURED | INJURED2), Some(1081));
        assert_eq!(injured_sprite(INJURED | INJURED1 | INJURED2), Some(1082));
    }

    #[test]
    fn death_and_tomb_sprites_decode_variants() {
        assert_eq!(death_sprite(0), None);
        assert_eq!(death_sprite(1 << 17), Some(280));
        assert_eq!(death_sprite(3 << 17), Some(282));
        assert_eq!(tomb_sprite(0), None);
        assert_eq!(tomb_sprite(1 << 12), Some(240));
        assert_eq!(tomb_sprite(2 << 12), Some(241));
    }

    #[test]
    fn magic_effect_params_merges_channels_and_takes_max_strength() {
        assert_eq!(magic_effect_params(0), None);
        assert_eq!(magic_effect_params(1 << 22), Some((1, 1)));
        assert_eq!(magic_effect_params((1 << 22) | (3 << 25)), Some((3, 3)));
        assert_eq!(magic_effect_params(EMAGIC | GMAGIC), Some((3, 7)));
    }

    #[test]
    fn danger_glyph_width_preserves_aspect_ratio() {
        assert_eq!(danger_glyph_width(40, 20, 20), 40);
        assert_eq!(danger_glyph_width(27, 36, 14), 11);
        assert_eq!(danger_glyph_width(42, 78, 20), 11);
        assert_eq!(danger_glyph_width(1, 0, 14), 14);
    }

    #[test]
    fn nameplate_layout_centers_text_only() {
        let layout = nameplate_layout(100, "Grolm 100%", None);

        assert_eq!(layout.left, 70);
        assert_eq!(layout.glyph_x, None);
        assert_eq!(layout.text_x, 70);
    }

    #[test]
    fn nameplate_layout_places_glyph_before_text() {
        let layout = nameplate_layout(100, "Grolm 100%", Some(DANGER_GLYPH_SIZE));
        let text_width = font_cache::text_width("Grolm 100%") as i32;
        let group_width = DANGER_GLYPH_SIZE + DANGER_GLYPH_GAP + text_width;

        assert_eq!(layout.left, 100 - group_width / 2);
        assert_eq!(layout.glyph_x, Some(layout.left));
        assert_eq!(
            layout.text_x,
            layout.left + DANGER_GLYPH_SIZE + DANGER_GLYPH_GAP
        );
    }

    #[test]
    fn nameplate_layout_keeps_long_health_plate_centered() {
        let text = "A very long NPC name 100%";
        let layout = nameplate_layout(320, text, Some(DANGER_GLYPH_SIZE));
        let group_width =
            DANGER_GLYPH_SIZE + DANGER_GLYPH_GAP + text.len() as i32 * BITMAP_GLYPH_ADVANCE as i32;

        assert_eq!(layout.left, 320 - group_width / 2);
        assert_eq!(
            layout.text_x - layout.left,
            DANGER_GLYPH_SIZE + DANGER_GLYPH_GAP
        );
    }

    #[test]
    fn magic_effect_viewport_bounds_match_target_resolution() {
        let layout = viewport_layout();
        let (x_bounds, y_bounds) = magic_effect_viewport_bounds();
        assert_eq!(x_bounds, layout.world_x as i32..layout.world_right() as i32);
        assert_eq!(
            y_bounds,
            layout.world_y as i32..layout.world_bottom() as i32
        );
        // Rightmost strip past legacy 800px width must not be clipped.
        assert!(x_bounds.contains(&850));
        assert!(!y_bounds.contains(&(layout.world_bottom() as i32)));
    }

    #[test]
    fn resolve_hover_highlight_allows_tiles_outside_legacy_crop() {
        let mut scene = GameScene::new();
        let mut ps = PlayerState::default();

        // Tiles outside the old 3..=TILEX-7 / 7..=TILEY-3 crop that still lie
        // inside the playable world viewport:
        let outer_x = TILEX - 6;
        let outer_x_row = TILEY / 2 + 1;
        let outer_y = 6;
        let outer_y_col = TILEX / 2 - 1;

        let idx_x = crate::game_map::GameMap::tile_index(outer_x, outer_x_row).unwrap();
        let tile_x = ps.map_mut().tile_at_index_mut(idx_x).unwrap();
        tile_x.ba_sprite = 1008;
        tile_x.flags = ISCHAR;
        tile_x.obj2 = 2000;

        let idx_y = crate::game_map::GameMap::tile_index(outer_y_col, outer_y).unwrap();
        let tile_y = ps.map_mut().tile_at_index_mut(idx_y).unwrap();
        tile_y.ba_sprite = 1008;
        tile_y.flags = ISITEM;

        let (cx, cy) = GameScene::tile_ground_diamond_origin(outer_x, outer_x_row, 0, 0);
        scene.mouse_x = cx.round() as i32;
        scene.mouse_y = (cy + (FLOOR_TILE_HEIGHT / 2) as f32).round() as i32;

        // Floor highlight on outer_x.
        assert_eq!(
            scene.resolve_hover_highlight(&ps),
            Some(HoverHighlight::Floor {
                x: outer_x,
                y: outer_x_row,
                sprite_id: 1008,
                alpha: 96,
            })
        );

        // Character highlight on outer_x with Ctrl held.
        scene.ctrl_held = true;
        assert_eq!(
            scene.resolve_hover_highlight(&ps),
            Some(HoverHighlight::Character {
                x: outer_x,
                y: outer_x_row,
                alpha: 140,
            })
        );
        scene.ctrl_held = false;

        // Item highlight on outer_y with Shift held.
        let (ix, iy) = GameScene::tile_ground_diamond_origin(outer_y_col, outer_y, 0, 0);
        scene.mouse_x = ix.round() as i32;
        scene.mouse_y = (iy + (FLOOR_TILE_HEIGHT / 2) as f32).round() as i32;
        scene.shift_held = true;
        assert_eq!(
            scene.resolve_hover_highlight(&ps),
            Some(HoverHighlight::Item {
                x: outer_y_col,
                y: outer_y,
                alpha: 120,
            })
        );
    }
}
