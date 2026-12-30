//! Shared UI primitive drawing helpers backed by cached GPU mask textures.

use sdl2::{pixels::Color, rect::Rect, render::BlendMode};

pub use crate::gfx_cache::{CircleEdge, CircleStyle};
use crate::ui::RenderContext;

/// Draws a circle inscribed inside `dst` using a cached pure-white mask
/// texture from [`GraphicsCache`](crate::gfx_cache::GraphicsCache).
///
/// Use this when aligning a circle with a `2r × 2r` (even-sized) bounding box
/// such as an image button; the mask is centered symmetrically inside `dst`
/// with zero overhang.
///
/// # Arguments
///
/// * `ctx` - Mutable render context (canvas + graphics cache).
/// * `dst` - Destination rectangle in logical pixels.
/// * `style` - Filled disc or 1-pixel outline.
/// * `edge` - Pixel-exact or anti-aliased edge rasterization.
/// * `color` - Tint and opacity applied to the mask.
/// * `blend_mode` - SDL2 blend mode (e.g. `BlendMode::BLEND` or `BlendMode::ADD`).
///
/// # Returns
///
/// `Ok(())` on success, or an SDL2 error string.
pub fn draw_circle_in_rect(
    ctx: &mut RenderContext<'_, '_>,
    dst: Rect,
    style: CircleStyle,
    edge: CircleEdge,
    color: Color,
    blend_mode: BlendMode,
) -> Result<(), String> {
    let diameter = dst.width().min(dst.height());
    if diameter == 0 {
        return Ok(());
    }

    let texture = ctx.gfx.get_circle_texture(diameter, style, edge)?;
    texture.set_color_mod(color.r, color.g, color.b);
    texture.set_alpha_mod(color.a);
    texture.set_blend_mode(blend_mode);

    let result = ctx.canvas.copy(texture, None, Some(dst));

    texture.set_color_mod(255, 255, 255);
    texture.set_alpha_mod(255);
    texture.set_blend_mode(BlendMode::BLEND);

    result
}

/// Draws a circle (filled disc or 1-pixel outline) centered on pixel `(cx, cy)`
/// with diameter `2 * radius + 1` using a cached pure-white mask texture from
/// [`GraphicsCache`](crate::gfx_cache::GraphicsCache).
///
/// Supports both [`BlendMode::BLEND`] and [`BlendMode::ADD`] with zero
/// per-frame allocation and a single GPU draw call. Modulation and blend mode
/// on the cached texture are always reset after drawing.
///
/// # Arguments
///
/// * `ctx` - Mutable render context (canvas + graphics cache).
/// * `cx` - Circle center X in logical pixels.
/// * `cy` - Circle center Y in logical pixels.
/// * `radius` - Circle radius in logical pixels.
/// * `style` - Filled disc or 1-pixel outline.
/// * `edge` - Pixel-exact or anti-aliased edge rasterization.
/// * `color` - Tint and opacity applied to the mask.
/// * `blend_mode` - SDL2 blend mode (e.g. `BlendMode::BLEND` or `BlendMode::ADD`).
///
/// # Returns
///
/// `Ok(())` on success, or an SDL2 error string.
#[allow(clippy::too_many_arguments)]
pub fn draw_circle(
    ctx: &mut RenderContext<'_, '_>,
    cx: i32,
    cy: i32,
    radius: u32,
    style: CircleStyle,
    edge: CircleEdge,
    color: Color,
    blend_mode: BlendMode,
) -> Result<(), String> {
    let dim = radius.saturating_mul(2).saturating_add(1);
    let r = radius as i32;
    let dst = Rect::new(cx - r, cy - r, dim, dim);
    draw_circle_in_rect(ctx, dst, style, edge, color, blend_mode)
}

/// Draws a filled circle centered at `(cx, cy)` using [`BlendMode::BLEND`].
///
/// # Arguments
///
/// * `ctx` - Mutable render context.
/// * `cx` - Circle center X in logical pixels.
/// * `cy` - Circle center Y in logical pixels.
/// * `radius` - Circle radius in logical pixels.
/// * `color` - Fill color (alpha supported).
/// * `edge` - Pixel-exact or anti-aliased edges.
///
/// # Returns
///
/// `Ok(())` on success, or an SDL2 error string.
pub fn draw_filled_circle(
    ctx: &mut RenderContext<'_, '_>,
    cx: i32,
    cy: i32,
    radius: u32,
    color: Color,
    edge: CircleEdge,
) -> Result<(), String> {
    draw_circle(
        ctx,
        cx,
        cy,
        radius,
        CircleStyle::Filled,
        edge,
        color,
        BlendMode::BLEND,
    )
}

/// Draws a 1-pixel circle outline centered at `(cx, cy)` using [`BlendMode::BLEND`].
///
/// # Arguments
///
/// * `ctx` - Mutable render context.
/// * `cx` - Circle center X in logical pixels.
/// * `cy` - Circle center Y in logical pixels.
/// * `radius` - Circle radius in logical pixels.
/// * `color` - Outline color (alpha supported).
/// * `edge` - Pixel-exact or anti-aliased edges.
///
/// # Returns
///
/// `Ok(())` on success, or an SDL2 error string.
pub fn draw_circle_outline(
    ctx: &mut RenderContext<'_, '_>,
    cx: i32,
    cy: i32,
    radius: u32,
    color: Color,
    edge: CircleEdge,
) -> Result<(), String> {
    draw_circle(
        ctx,
        cx,
        cy,
        radius,
        CircleStyle::Outline,
        edge,
        color,
        BlendMode::BLEND,
    )
}
