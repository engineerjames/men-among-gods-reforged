#!/usr/bin/env python3
"""Generate all graphical assets required by Steamworks for Men Among Gods - Reforged.

Uses existing project artwork in client/assets/gfx/ and gameplay screenshots in perf-runs/
to produce exact-dimension Store, Library, Community, and Client icon assets under
pipelines/steam_assets/.

Usage:
    python3 scripts/generate_steam_assets.py
"""

from __future__ import annotations

import math
import sys
import tempfile
import zipfile
from collections import deque
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageEnhance, ImageFilter, ImageFont

REPO_ROOT = Path(__file__).resolve().parent.parent
GFX_DIR = REPO_ROOT / "client" / "assets" / "gfx"
OUT_DIR = REPO_ROOT / "pipelines" / "steam_assets"

# Existing source artwork
ART_LOGO = GFX_DIR / "mag_logo.png"
ART_STRONGHOLD = GFX_DIR / "login_black_stronghold.png"
ART_LAST_GATE = GFX_DIR / "login_last_gate.png"
ART_PENTS = GFX_DIR / "login_pents.png"
ART_SKUA_TEMPLE = GFX_DIR / "login_skua_temple.png"
ART_TOWER = GFX_DIR / "login_tower.png"
ART_TOWER_COVER = OUT_DIR / "sources" / "tower_cover_art.png"

# Best available existing gameplay screenshots (from automated client runs)
SCREENSHOT_SOURCES = [
    (
        "01_temple_of_skua.png",
        REPO_ROOT
        / "perf-runs/npc-speech-2026-12-19_21-21-39/client-2026-12-19_21-21-39/screens/00-temple-guard.png",
    ),
    (
        "02_aston_minimap.png",
        REPO_ROOT / "perf-runs/client-2026-12-24_14-14-03/screens/04-zoomed-out.png",
    ),
    (
        "03_wilderness_path.png",
        REPO_ROOT
        / "perf-runs/npc-speech-2026-12-19_21-21-39/client-2026-12-19_21-21-39/screens/03-path-cityguard.png",
    ),
    (
        "04_aston_tavern.png",
        REPO_ROOT
        / "perf-runs/npc-speech-2026-12-19_21-21-39/client-2026-12-19_21-21-39/screens/02-aston-barkeeper.png",
    ),
    (
        "05_character_creation.png",
        REPO_ROOT / "perf-runs/client-2026-12-19_08-30-22/screens/02-more-info-open.png",
    ),
]


FONTS_DIR = REPO_ROOT / "client" / "assets" / "fonts"
FONT_MATRIX_SANS = FONTS_DIR / "MatrixSans-Regular.ttf"


def load_font(size: int, bold: bool = True) -> ImageFont.FreeTypeFont:
    """Load the client's bundled MatrixSans-Regular font."""
    del bold  # MatrixSans is single-weight
    if FONT_MATRIX_SANS.exists():
        return ImageFont.truetype(str(FONT_MATRIX_SANS), size)
    return ImageFont.load_default()


def glyph_vertical_bounds(text: str, font: ImageFont.FreeTypeFont) -> tuple[int, int]:
    """Return (top_offset, bottom_offset) relative to y=0 for actual inked pixels."""
    scratch = ImageDraw.Draw(Image.new("L", (1, 1)))
    _, y0, _, y1 = scratch.textbbox((0, 0), text, font=font)
    return y0, y1


def cover_crop(
    img: Image.Image,
    target_w: int,
    target_h: int,
    focal_x: float = 0.5,
    focal_y: float = 0.5,
    zoom: float = 1.0,
) -> Image.Image:
    """Resize and crop img to exact (target_w, target_h) preserving aspect ratio.

    focal_x, focal_y in [0, 1] specify the anchor point in the source image.
    zoom > 1.0 crops slightly tighter into the focal point.
    """
    src_w, src_h = img.size
    target_aspect = target_w / target_h
    src_aspect = src_w / src_h

    if src_aspect > target_aspect:
        # Source is wider than target -> crop width
        crop_h = src_h / zoom
        crop_w = crop_h * target_aspect
    else:
        # Source is taller than target -> crop height
        crop_w = src_w / zoom
        crop_h = crop_w / target_aspect

    crop_w = min(crop_w, src_w)
    crop_h = min(crop_h, src_h)

    cx = src_w * focal_x
    cy = src_h * focal_y
    left = max(0.0, min(src_w - crop_w, cx - crop_w / 2.0))
    top = max(0.0, min(src_h - crop_h, cy - crop_h / 2.0))

    cropped = img.crop((left, top, left + crop_w, top + crop_h))
    return cropped.resize((target_w, target_h), Image.Resampling.LANCZOS)


def extract_transparent_crest(logo_path: Path) -> Image.Image:
    """Remove the outer uniform charcoal background of mag_logo.png via flood fill.

    Preserves the dark interior shield behind the blue sword so the crest reads cleanly
    over busy backgrounds while having clean transparent corners outside the ornate ring.
    """
    img = Image.open(logo_path).convert("RGBA")
    w, h = img.size
    pixels = img.load()

    # Sample outer background color from the four corners
    corners = [pixels[2, 2], pixels[w - 3, 2], pixels[2, h - 3], pixels[w - 3, h - 3]]
    bg_r = sum(c[0] for c in corners) / 4.0
    bg_g = sum(c[1] for c in corners) / 4.0
    bg_b = sum(c[2] for c in corners) / 4.0

    def bg_dist(x: int, y: int) -> float:
        r, g, b, _ = pixels[x, y]
        return math.sqrt((r - bg_r) ** 2 + (g - bg_g) ** 2 + (b - bg_b) ** 2)

    visited = bytearray(w * h)
    outside = bytearray(w * h)
    queue: deque[tuple[int, int]] = deque()

    # Seed all border pixels that match background
    threshold = 26.0
    for x in range(w):
        for y in (0, h - 1):
            if bg_dist(x, y) < threshold:
                idx = y * w + x
                if not visited[idx]:
                    visited[idx] = 1
                    outside[idx] = 1
                    queue.append((x, y))
    for y in range(h):
        for x in (0, w - 1):
            if bg_dist(x, y) < threshold:
                idx = y * w + x
                if not visited[idx]:
                    visited[idx] = 1
                    outside[idx] = 1
                    queue.append((x, y))

    while queue:
        cx, cy = queue.popleft()
        for nx, ny in ((cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)):
            if 0 <= nx < w and 0 <= ny < h:
                nidx = ny * w + nx
                if not visited[nidx]:
                    visited[nidx] = 1
                    if bg_dist(nx, ny) < threshold:
                        outside[nidx] = 1
                        queue.append((nx, ny))

    # Build alpha mask: 0 outside, 255 inside, softly feathered at boundary
    alpha = Image.new("L", (w, h), 255)
    apix = alpha.load()
    for y in range(h):
        row = y * w
        for x in range(w):
            if outside[row + x]:
                apix[x, y] = 0

    # Slight contraction + gentle Gaussian feather to eliminate dark halo fringe
    alpha = alpha.filter(ImageFilter.MinFilter(3))
    alpha = alpha.filter(ImageFilter.GaussianBlur(radius=1.2))
    img.putalpha(alpha)

    # Crop tightly to non-transparent bounding box with small padding
    bbox = img.getbbox()
    if bbox:
        img = img.crop(bbox)
    return img


def apply_gradient_band(
    canvas: Image.Image,
    direction: str = "bottom",
    strength: float = 0.72,
    coverage: float = 0.55,
    color: tuple[int, int, int] = (8, 8, 12),
) -> Image.Image:
    """Apply a smooth dark gradient scrim to improve title legibility."""
    w, h = canvas.size
    overlay = Image.new("RGBA", (w, h), (*color, 0))
    mask = Image.new("L", (w, h), 0)
    mpix = mask.load()

    if direction == "bottom":
        start_y = int(h * (1.0 - coverage))
        span = max(1, h - start_y)
        for y in range(start_y, h):
            t = (y - start_y) / span
            a = int(255 * strength * (t**1.4))
            for x in range(w):
                mpix[x, y] = a
    elif direction == "top":
        end_y = int(h * coverage)
        span = max(1, end_y)
        for y in range(0, end_y):
            t = 1.0 - (y / span)
            a = int(255 * strength * (t**1.4))
            for x in range(w):
                mpix[x, y] = a
    elif direction == "left":
        end_x = int(w * coverage)
        span = max(1, end_x)
        for x in range(0, end_x):
            t = 1.0 - (x / span)
            a = int(255 * strength * (t**1.35))
            for y in range(h):
                mpix[x, y] = a
    elif direction == "center_radial":
        cx, cy = w / 2.0, h / 2.0
        rx, ry = w * coverage / 2.0, h * coverage / 2.0
        for y in range(h):
            dy = ((y - cy) / max(1.0, ry)) ** 2
            for x in range(w):
                dx = ((x - cx) / max(1.0, rx)) ** 2
                d = math.sqrt(dx + dy)
                if d < 1.0:
                    a = int(255 * strength * ((1.0 - d) ** 1.2))
                    mpix[x, y] = a
    elif direction == "vignette":
        cx, cy = w / 2.0, h / 2.0
        max_d = math.sqrt(cx * cx + cy * cy)
        for y in range(h):
            dy2 = (y - cy) ** 2
            for x in range(w):
                d = math.sqrt((x - cx) ** 2 + dy2) / max_d
                t = max(0.0, (d - (1.0 - coverage)) / max(0.01, coverage))
                mpix[x, y] = int(255 * strength * (t**1.6))

    overlay.putalpha(mask)
    return Image.alpha_composite(canvas.convert("RGBA"), overlay)


def draw_tracked_text(
    draw: ImageDraw.ImageDraw,
    text: str,
    font: ImageFont.FreeTypeFont,
    center_x: float,
    y: float,
    tracking: float,
    fill: tuple[int, int, int, int],
) -> tuple[float, float]:
    """Draw horizontally centered text with custom letter spacing (tracking).

    Returns (left_x, right_x).
    """
    widths = [draw.textlength(ch, font=font) for ch in text]
    total_w = sum(widths) + tracking * max(0, len(text) - 1)
    cursor_x = center_x - total_w / 2.0
    left_x = cursor_x
    for i, ch in enumerate(text):
        draw.text((cursor_x, y), ch, font=font, fill=fill)
        cursor_x += widths[i] + tracking
    return left_x, left_x + total_w


def make_metallic_text_layer(
    width: int,
    height: int,
    lines: list[tuple[str, ImageFont.FreeTypeFont, float, float]],
    top_color: tuple[int, int, int],
    mid_color: tuple[int, int, int],
    bot_color: tuple[int, int, int],
    stroke_color: tuple[int, int, int] = (14, 11, 8),
    stroke_px: int = 4,
    shadow_offset: tuple[int, int] = (0, 6),
    shadow_blur: float = 10.0,
    glow_color: tuple[int, int, int] | None = (230, 175, 75),
    glow_alpha: int = 55,
) -> Image.Image:
    """Render high-contrast chiseled metallic gold/ivory text with stroke, shadow, and glow."""
    # Render crisp alpha mask of text
    mask = Image.new("L", (width, height), 0)
    mdraw = ImageDraw.Draw(mask)
    for text, font, y, tracking in lines:
        draw_tracked_text(mdraw, text, font, width / 2.0, y, tracking, 255)

    # Vertical metallic gradient across the text's bounding box
    bbox = mask.getbbox()
    grad = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    if bbox:
        _, y0, _, y1 = bbox
        span = max(1, y1 - y0)
        gdraw = ImageDraw.Draw(grad)
        for y in range(y0, y1 + 1):
            t = (y - y0) / span
            if t < 0.45:
                u = t / 0.45
                c = tuple(int(top_color[i] * (1 - u) + mid_color[i] * u) for i in range(3))
            else:
                u = (t - 0.45) / 0.55
                c = tuple(int(mid_color[i] * (1 - u) + bot_color[i] * u) for i in range(3))
            gdraw.line([(0, y), (width, y)], fill=(*c, 255))
        grad.putalpha(mask)

    # Build thick dark outline by dilating mask
    out = Image.new("RGBA", (width, height), (0, 0, 0, 0))

    # Optional subtle warm outer glow
    if glow_color is not None and glow_alpha > 0:
        glow_mask = mask.filter(ImageFilter.GaussianBlur(radius=shadow_blur * 1.4))
        glow_mask = glow_mask.point(lambda v: int(v * glow_alpha / 255))
        glow_layer = Image.new("RGBA", (width, height), (*glow_color, 255))
        glow_layer.putalpha(glow_mask)
        out = Image.alpha_composite(out, glow_layer)

    # Drop shadow
    shadow_mask = ImageChops.offset(mask, shadow_offset[0], shadow_offset[1])
    if stroke_px > 0:
        k = max(3, (stroke_px * 2) | 1)
        shadow_mask = shadow_mask.filter(ImageFilter.MaxFilter(k))
    shadow_mask = shadow_mask.filter(ImageFilter.GaussianBlur(radius=shadow_blur))
    shadow_mask = shadow_mask.point(lambda v: min(255, int(v * 0.92)))
    shadow_layer = Image.new("RGBA", (width, height), (0, 0, 0, 255))
    shadow_layer.putalpha(shadow_mask)
    out = Image.alpha_composite(out, shadow_layer)

    # Dark chiseled stroke behind metallic fill
    if stroke_px > 0:
        stroke_mask = mask.copy()
        steps = max(1, stroke_px // 2)
        for _ in range(steps):
            stroke_mask = stroke_mask.filter(ImageFilter.MaxFilter(5))
        stroke_layer = Image.new("RGBA", (width, height), (*stroke_color, 255))
        stroke_layer.putalpha(stroke_mask)
        out = Image.alpha_composite(out, stroke_layer)

    # Composite metallic gradient fill on top
    out = Image.alpha_composite(out, grad)
    return out


def fit_font_size(
    text: str,
    bold: bool,
    max_w: float,
    tracking_ratio: float,
    initial_size: int,
    min_size: int = 12,
) -> tuple[ImageFont.FreeTypeFont, float]:
    """Return (font, tracking_px) scaled down if needed so tracked text fits within max_w."""
    scratch = ImageDraw.Draw(Image.new("L", (1, 1)))
    size = initial_size
    while size >= min_size:
        font = load_font(size, bold=bold)
        tracking = size * tracking_ratio
        total_w = sum(scratch.textlength(ch, font=font) for ch in text) + tracking * max(
            0, len(text) - 1
        )
        if total_w <= max_w:
            return font, tracking
        size -= 2
    font = load_font(min_size, bold=bold)
    return font, min_size * tracking_ratio


def render_title_lockup(
    target_w: int,
    style: str = "wide",
    crest: Image.Image | None = None,
) -> Image.Image:
    """Render a 2x-supersampled transparent title lockup for Men Among Gods - Reforged.

    Styles:
      - "wide": Two-line "MEN AMONG GODS" / "— REFORGED —" (ideal for headers, main, small)
      - "stacked": Three-line "MEN AMONG" / "GODS" / "— REFORGED —" (ideal for vertical capsules)
      - "library_logo": Crest medallion above bold chiseled title (for Library Logo)
    """
    ss = 2  # 2x supersampling for crisp edges
    w = target_w * ss
    safe_w = w * 0.88  # Leave 6% margin on each side for strokes, shadows, and glow

    if style == "stacked":
        h = int(w * 0.54)
        f_top, tr_top = fit_font_size("MEN AMONG", True, safe_w, 0.06, int(w * 0.16))
        f_gods, tr_gods = fit_font_size("GODS", True, safe_w * 0.80, 0.12, int(w * 0.23))
        f_sub, tr_sub = fit_font_size("REFORGED", False, safe_w * 0.72, 0.30, int(w * 0.075))

        t1_top, t1_bot = glyph_vertical_bounds("MEN AMONG", f_top)
        t2_top, t2_bot = glyph_vertical_bounds("GODS", f_gods)
        ts_top, _ = glyph_vertical_bounds("REFORGED", f_sub)

        y1_ink = int(h * 0.06)
        y1 = y1_ink - t1_top
        y1_end = y1_ink + (t1_bot - t1_top)

        y2_ink = y1_end + int((t1_bot - t1_top) * 0.24)
        y2 = y2_ink - t2_top
        y2_end = y2_ink + (t2_bot - t2_top)

        y_rule = y2_end + int((t2_bot - t2_top) * 0.22)
        y_sub_ink = y_rule + int((t2_bot - t2_top) * 0.18)
        y_sub = y_sub_ink - ts_top

        main_layer = make_metallic_text_layer(
            w,
            h,
            [
                ("MEN AMONG", f_top, y1, tr_top),
                ("GODS", f_gods, y2, tr_gods),
            ],
            top_color=(255, 246, 214),
            mid_color=(232, 190, 104),
            bot_color=(165, 114, 42),
            stroke_px=max(4, int(w * 0.0075)),
            shadow_offset=(0, int(w * 0.007)),
            shadow_blur=max(7.0, w * 0.011),
        )
        sub_layer = make_metallic_text_layer(
            w,
            h,
            [("REFORGED", f_sub, y_sub, tr_sub)],
            top_color=(244, 236, 216),
            mid_color=(214, 184, 132),
            bot_color=(152, 120, 74),
            stroke_px=max(3, int(w * 0.005)),
            shadow_offset=(0, int(w * 0.005)),
            shadow_blur=max(5.0, w * 0.008),
            glow_color=(110, 175, 255),
            glow_alpha=38,
        )
        combined = Image.alpha_composite(main_layer, sub_layer)

        # Ornamental gold divider line with center diamond
        odraw = ImageDraw.Draw(combined)
        rule_half = int(w * 0.34)
        cx = w // 2
        line_h = max(3, int(w * 0.004))
        diamond = max(7, int(w * 0.011))
        odraw.rectangle(
            [cx - rule_half, y_rule - line_h // 2, cx - diamond * 2, y_rule + line_h // 2],
            fill=(218, 178, 98, 225),
        )
        odraw.rectangle(
            [cx + diamond * 2, y_rule - line_h // 2, cx + rule_half, y_rule + line_h // 2],
            fill=(218, 178, 98, 225),
        )
        odraw.polygon(
            [
                (cx, y_rule - diamond),
                (cx + diamond, y_rule),
                (cx, y_rule + diamond),
                (cx - diamond, y_rule),
            ],
            fill=(248, 222, 152, 240),
            outline=(30, 22, 12, 220),
        )

    elif style == "library_logo":
        # 1280x720 aspect: crest emblem above bold wide title lockup
        h = int(w * 9 / 16)
        combined = Image.new("RGBA", (w, h), (0, 0, 0, 0))

        # Place crest medallion in upper center
        if crest is not None:
            crest_h = int(h * 0.49)
            crest_w = int(crest.width * (crest_h / crest.height))
            crest_resized = crest.resize((crest_w, crest_h), Image.Resampling.LANCZOS)
            c_alpha = crest_resized.getchannel("A").filter(ImageFilter.GaussianBlur(14))
            c_shadow = Image.new("RGBA", crest_resized.size, (0, 0, 0, 255))
            c_shadow.putalpha(c_alpha.point(lambda v: int(v * 0.8)))
            cx = (w - crest_w) // 2
            cy = int(h * 0.04)
            combined.alpha_composite(c_shadow, (cx, cy + 8))
            combined.alpha_composite(crest_resized, (cx, cy))

        f_main, tr_main = fit_font_size("MEN AMONG GODS", True, w * 0.88, 0.05, int(w * 0.12))
        f_sub, tr_sub = fit_font_size("REFORGED", False, w * 0.44, 0.36, int(w * 0.055))

        tm_top, tm_bot = glyph_vertical_bounds("MEN AMONG GODS", f_main)
        ts_top, _ = glyph_vertical_bounds("REFORGED", f_sub)

        y_main_ink = int(h * 0.57)
        y_main = y_main_ink - tm_top
        y_main_end = y_main_ink + (tm_bot - tm_top)

        y_rule = y_main_end + int((tm_bot - tm_top) * 0.32)
        y_sub_ink = y_rule + int((tm_bot - tm_top) * 0.24)
        y_sub = y_sub_ink - ts_top

        main_layer = make_metallic_text_layer(
            w,
            h,
            [("MEN AMONG GODS", f_main, y_main, tr_main)],
            top_color=(255, 248, 220),
            mid_color=(234, 192, 108),
            bot_color=(162, 112, 42),
            stroke_px=max(5, int(w * 0.0052)),
            shadow_offset=(0, int(w * 0.006)),
            shadow_blur=max(10.0, w * 0.009),
        )
        sub_layer = make_metallic_text_layer(
            w,
            h,
            [("REFORGED", f_sub, y_sub, tr_sub)],
            top_color=(244, 236, 218),
            mid_color=(212, 184, 134),
            bot_color=(152, 120, 74),
            stroke_px=max(3, int(w * 0.0036)),
            shadow_offset=(0, int(w * 0.004)),
            shadow_blur=max(6.0, w * 0.006),
            glow_color=(100, 170, 255),
            glow_alpha=40,
        )
        combined = Image.alpha_composite(combined, main_layer)
        combined = Image.alpha_composite(combined, sub_layer)

        odraw = ImageDraw.Draw(combined)
        cx = w // 2
        rule_half = int(w * 0.31)
        diamond = max(8, int(w * 0.008))
        line_h = max(3, int(w * 0.0028))
        odraw.rectangle(
            [cx - rule_half, y_rule - line_h // 2, cx - diamond * 2, y_rule + line_h // 2],
            fill=(222, 182, 102, 230),
        )
        odraw.rectangle(
            [cx + diamond * 2, y_rule - line_h // 2, cx + rule_half, y_rule + line_h // 2],
            fill=(222, 182, 102, 230),
        )
        odraw.polygon(
            [
                (cx, y_rule - diamond),
                (cx + diamond, y_rule),
                (cx, y_rule + diamond),
                (cx - diamond, y_rule),
            ],
            fill=(250, 228, 160, 245),
            outline=(25, 18, 10, 220),
        )

    else:  # "wide"
        h = int(w * 0.25)
        f_main, tr_main = fit_font_size("MEN AMONG GODS", True, safe_w, 0.05, int(w * 0.12))
        f_sub, tr_sub = fit_font_size("REFORGED", False, safe_w * 0.48, 0.36, int(w * 0.055))

        tm_top, tm_bot = glyph_vertical_bounds("MEN AMONG GODS", f_main)
        ts_top, _ = glyph_vertical_bounds("REFORGED", f_sub)

        y_main_ink = int(h * 0.12)
        y_main = y_main_ink - tm_top
        y_main_end = y_main_ink + (tm_bot - tm_top)

        y_rule = y_main_end + int((tm_bot - tm_top) * 0.32)
        y_sub_ink = y_rule + int((tm_bot - tm_top) * 0.24)
        y_sub = y_sub_ink - ts_top

        main_layer = make_metallic_text_layer(
            w,
            h,
            [("MEN AMONG GODS", f_main, y_main, tr_main)],
            top_color=(255, 247, 218),
            mid_color=(234, 192, 106),
            bot_color=(165, 114, 42),
            stroke_px=max(4, int(w * 0.0055)),
            shadow_offset=(0, int(w * 0.0055)),
            shadow_blur=max(7.0, w * 0.009),
        )
        sub_layer = make_metallic_text_layer(
            w,
            h,
            [("REFORGED", f_sub, y_sub, tr_sub)],
            top_color=(244, 236, 218),
            mid_color=(214, 184, 134),
            bot_color=(154, 122, 74),
            stroke_px=max(3, int(w * 0.0040)),
            shadow_offset=(0, int(w * 0.004)),
            shadow_blur=max(5.0, w * 0.0065),
            glow_color=(100, 170, 255),
            glow_alpha=35,
        )
        combined = Image.alpha_composite(main_layer, sub_layer)

        odraw = ImageDraw.Draw(combined)
        cx = w // 2
        rule_half = int(w * 0.33)
        diamond = max(6, int(w * 0.008))
        line_h = max(3, int(w * 0.003))
        odraw.rectangle(
            [cx - rule_half, y_rule - line_h // 2, cx - diamond * 2, y_rule + line_h // 2],
            fill=(222, 182, 102, 230),
        )
        odraw.rectangle(
            [cx + diamond * 2, y_rule - line_h // 2, cx + rule_half, y_rule + line_h // 2],
            fill=(222, 182, 102, 230),
        )
        odraw.polygon(
            [
                (cx, y_rule - diamond),
                (cx + diamond, y_rule),
                (cx, y_rule + diamond),
                (cx - diamond, y_rule),
            ],
            fill=(250, 228, 160, 245),
            outline=(25, 18, 10, 220),
        )

    # Downsample 2x -> 1x with Lanczos for razor-sharp antialiasing
    return combined.resize((target_w, h // ss), Image.Resampling.LANCZOS)


def make_square_icon_rgba(crest: Image.Image, size: int, padding_ratio: float = 0.04) -> Image.Image:
    """Place the transparent crest centered in a square RGBA canvas."""
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    inner = int(size * (1.0 - 2.0 * padding_ratio))
    scale = min(inner / crest.width, inner / crest.height)
    nw = max(1, int(round(crest.width * scale)))
    nh = max(1, int(round(crest.height * scale)))
    resized = crest.resize((nw, nh), Image.Resampling.LANCZOS)
    if size <= 64:
        resized = resized.filter(ImageFilter.UnsharpMask(radius=0.8, percent=110, threshold=2))
    canvas.alpha_composite(resized, ((size - nw) // 2, (size - nh) // 2))
    return canvas


def generate_icons(crest: Image.Image, out_dir: Path) -> list[Path]:
    """Generate Community/App Icon, Shortcut/Client ICO, macOS ICNS, and Linux icon ZIP."""
    out_dir.mkdir(parents=True, exist_ok=True)
    generated: list[Path] = []

    # 1. App Icon (Community / Library List Icon): 184x184 JPG (opaque dark radial backdrop)
    # Use the original mag_logo tightly zoomed slightly so the emblem fills the 184x184 square
    raw_logo = Image.open(ART_LOGO).convert("RGB")
    app_icon = cover_crop(raw_logo, 184, 184, focal_x=0.5, focal_y=0.5, zoom=1.06)
    app_icon = app_icon.filter(ImageFilter.UnsharpMask(radius=0.8, percent=90, threshold=3))
    app_icon_path = out_dir / "app_icon_184x184.jpg"
    app_icon.save(app_icon_path, "JPEG", quality=95, subsampling=0)
    generated.append(app_icon_path)

    # 2. Shortcut Icon (PNG, 512x512, opaque dark backdrop as Steam strips alpha to black)
    shortcut_png = cover_crop(raw_logo, 512, 512, focal_x=0.5, focal_y=0.5, zoom=1.05)
    shortcut_png_path = out_dir / "shortcut_icon_512x512.png"
    shortcut_png.save(shortcut_png_path, "PNG")
    generated.append(shortcut_png_path)

    # 3. Client / Windows Shortcut Icon (.ico with transparent outer corners, multi-res)
    ico_base = make_square_icon_rgba(crest, 256, padding_ratio=0.03)
    ico_path = out_dir / "client_icon.ico"
    ico_base.save(
        ico_path,
        format="ICO",
        sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    generated.append(ico_path)

    # 4. macOS Desktop Shortcut Icon (.icns via Pillow native ICNS writer)
    icns_path = out_dir / "mac_icon.icns"
    icns_base = make_square_icon_rgba(crest, 1024, padding_ratio=0.04)
    icns_base.save(
        icns_path,
        format="ICNS",
        sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)],
    )
    generated.append(icns_path)

    # 5. Linux Client Icons (.zip with standard square PNGs)
    linux_zip_path = out_dir / "linux_icons.zip"
    with zipfile.ZipFile(linux_zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for sz in (16, 24, 32, 48, 64, 96, 128, 256):
            icon_img = make_square_icon_rgba(crest, sz, padding_ratio=0.04)
            with tempfile.NamedTemporaryFile(suffix=".png") as tf:
                icon_img.save(tf.name, "PNG")
                zf.write(tf.name, arcname=f"{sz}x{sz}.png")
    generated.append(linux_zip_path)

    return generated


def generate_library_assets(crest: Image.Image, out_dir: Path) -> list[Path]:
    """Generate the 4 required Steam Library assets."""
    out_dir.mkdir(parents=True, exist_ok=True)
    generated: list[Path] = []

    stronghold = Image.open(ART_STRONGHOLD).convert("RGBA")
    tower_cover = Image.open(ART_TOWER_COVER if ART_TOWER_COVER.exists() else ART_TOWER).convert(
        "RGBA"
    )

    # 1. Library Capsule (600x900) — Vertical cover art (custom 2:3 tower & knight painting)
    lib_cap = cover_crop(tower_cover, 600, 900, focal_x=0.50, focal_y=0.52, zoom=1.0)
    lib_cap = apply_gradient_band(lib_cap, "top", strength=0.62, coverage=0.38, color=(8, 12, 20))
    lib_cap = apply_gradient_band(lib_cap, "bottom", strength=0.32, coverage=0.16, color=(8, 10, 14))
    stacked_title = render_title_lockup(515, style="stacked")
    lib_cap.alpha_composite(stacked_title, ((600 - stacked_title.width) // 2, 18))
    lib_cap_path = out_dir / "library_capsule_600x900.png"
    lib_cap.convert("RGB").save(lib_cap_path, "PNG")
    generated.append(lib_cap_path)

    # 2. Library Header (920x430) — Horizontal tile using Black Stronghold
    lib_hdr = cover_crop(stronghold, 920, 430, focal_x=0.50, focal_y=0.56, zoom=1.0)
    lib_hdr = apply_gradient_band(lib_hdr, "top", strength=0.74, coverage=0.52, color=(8, 9, 14))
    lib_hdr = apply_gradient_band(lib_hdr, "bottom", strength=0.38, coverage=0.22, color=(8, 9, 14))
    hdr_title = render_title_lockup(860, style="wide")
    lib_hdr.alpha_composite(hdr_title, ((920 - hdr_title.width) // 2, 16))
    lib_hdr_path = out_dir / "library_header_920x430.png"
    lib_hdr.convert("RGB").save(lib_hdr_path, "PNG")
    generated.append(lib_hdr_path)

    # 3. Library Hero (3840x1240) — STRICTLY NO TEXT OR LOGO!
    # Uses login_black_stronghold.png framed across the gothic archway, glowing sanctum,
    # hero on the steps, and lurking undead on both sides — natural panoramic framing.
    hero = cover_crop(stronghold, 3840, 1240, focal_x=0.50, focal_y=0.64, zoom=1.0)
    hero = hero.filter(ImageFilter.UnsharpMask(radius=1.8, percent=75, threshold=3))
    hero = apply_gradient_band(hero, "vignette", strength=0.50, coverage=0.45, color=(6, 7, 11))
    hero = apply_gradient_band(hero, "bottom", strength=0.48, coverage=0.30, color=(6, 7, 11))
    hero_path = out_dir / "library_hero_3840x1240.png"
    hero.convert("RGB").save(hero_path, "PNG")
    generated.append(hero_path)

    # 4. Library Logo (1280x720 transparent PNG) — Crest + chiseled metallic logotype
    lib_logo = render_title_lockup(1280, style="library_logo", crest=crest)
    # Trim extra transparent margin? Keep exact 1280x720 (Steam recommends 1280w and/or 720h)
    lib_logo_path = out_dir / "library_logo_1280x720.png"
    lib_logo.save(lib_logo_path, "PNG")
    generated.append(lib_logo_path)

    return generated


def generate_store_capsules(out_dir: Path) -> list[Path]:
    """Generate all required Store Graphical Assets + optional Page Background."""
    out_dir.mkdir(parents=True, exist_ok=True)
    generated: list[Path] = []

    stronghold = Image.open(ART_STRONGHOLD).convert("RGBA")
    last_gate = Image.open(ART_LAST_GATE).convert("RGBA")
    pents = Image.open(ART_PENTS).convert("RGBA")

    # 1. Header Capsule (920x430) — Stronghold archway + warrior + bold title at top
    header = cover_crop(stronghold, 920, 430, focal_x=0.50, focal_y=0.56, zoom=1.0)
    header = apply_gradient_band(header, "top", strength=0.74, coverage=0.52, color=(8, 9, 14))
    header = apply_gradient_band(header, "bottom", strength=0.38, coverage=0.22, color=(8, 9, 14))
    h_title = render_title_lockup(860, style="wide")
    header.alpha_composite(h_title, ((920 - h_title.width) // 2, 16))
    header_path = out_dir / "header_capsule_920x430.png"
    header.convert("RGB").save(header_path, "PNG")
    generated.append(header_path)

    # 2. Small Capsule (462x174) — Extra-large high-contrast title so it stays crisp at 184x69!
    small = cover_crop(stronghold, 462, 174, focal_x=0.50, focal_y=0.54, zoom=1.04)
    small = apply_gradient_band(small, "vignette", strength=0.66, coverage=0.70, color=(6, 7, 12))
    small = apply_gradient_band(small, "center_radial", strength=0.54, coverage=0.95, color=(6, 7, 12))
    s_title = render_title_lockup(452, style="wide")
    small.alpha_composite(s_title, ((462 - s_title.width) // 2, (174 - s_title.height) // 2 + 2))
    small_path = out_dir / "small_capsule_462x174.png"
    small.convert("RGB").save(small_path, "PNG")
    generated.append(small_path)

    # 3. Main Capsule (1232x706) — Front-page showcase using fiery pentagram battle scene
    main_cap = cover_crop(pents, 1232, 706, focal_x=0.50, focal_y=0.43, zoom=1.0)
    main_cap = apply_gradient_band(main_cap, "top", strength=0.80, coverage=0.38, color=(8, 5, 6))
    main_cap = apply_gradient_band(main_cap, "vignette", strength=0.42, coverage=0.45, color=(8, 5, 6))
    m_title = render_title_lockup(920, style="wide")
    main_cap.alpha_composite(m_title, ((1232 - m_title.width) // 2, 12))
    main_path = out_dir / "main_capsule_1232x706.png"
    main_cap.convert("RGB").save(main_path, "PNG")
    generated.append(main_path)

    # 4. Vertical Capsule (748x896) — Seasonal sale / browse poster using Last Gate
    vert = cover_crop(last_gate, 748, 896, focal_x=0.50, focal_y=0.39, zoom=1.0)
    vert = apply_gradient_band(vert, "top", strength=0.80, coverage=0.42, color=(6, 8, 16))
    vert = apply_gradient_band(vert, "bottom", strength=0.38, coverage=0.20, color=(6, 8, 16))
    v_title = render_title_lockup(600, style="stacked")
    vert.alpha_composite(v_title, ((748 - v_title.width) // 2, 18))
    vert_path = out_dir / "vertical_capsule_748x896.png"
    vert.convert("RGB").save(vert_path, "PNG")
    generated.append(vert_path)

    # 5. Page Background (1438x810) — Optional subtle darkened/desaturated store backdrop (NO TEXT)
    bg = cover_crop(stronghold, 1438, 810, focal_x=0.50, focal_y=0.48, zoom=1.0).convert("RGB")
    bg = ImageEnhance.Color(bg).enhance(0.55)
    bg = ImageEnhance.Brightness(bg).enhance(0.42)
    bg = apply_gradient_band(bg.convert("RGBA"), "vignette", strength=0.75, coverage=0.65, color=(10, 14, 20))
    bg_path = out_dir / "page_background_1438x810.png"
    bg.convert("RGB").save(bg_path, "PNG")
    generated.append(bg_path)

    return generated


def generate_store_screenshots(out_dir: Path) -> list[Path]:
    """Export 5 clean 1920x1080 (16:9) gameplay screenshots from existing captures."""
    out_dir.mkdir(parents=True, exist_ok=True)
    generated: list[Path] = []

    for filename, src_path in SCREENSHOT_SOURCES:
        if not src_path.exists():
            print(f"Warning: screenshot source missing, skipping: {src_path}", file=sys.stderr)
            continue
        img = Image.open(src_path).convert("RGB")
        # Fit 16:10 (3456x2168) cleanly into 16:9 (1920x1080) with black pillarboxes
        # so neither top borders/Chat headers nor bottom HUD/version labels get clipped.
        scale = min(1920 / img.width, 1080 / img.height)
        nw = int(round(img.width * scale))
        nh = int(round(img.height * scale))
        resized = img.resize((nw, nh), Image.Resampling.LANCZOS)
        shot = Image.new("RGB", (1920, 1080), (0, 0, 0))
        shot.paste(resized, ((1920 - nw) // 2, (1080 - nh) // 2))
        dest = out_dir / filename
        shot.save(dest, "PNG")
        generated.append(dest)

    return generated


def main() -> None:
    if not ART_LOGO.exists():
        sys.exit(f"Missing required artwork: {ART_LOGO}")

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    crest = extract_transparent_crest(ART_LOGO)

    all_files: list[Path] = []
    all_files.extend(generate_icons(crest, OUT_DIR / "01_client_and_community_icons"))
    all_files.extend(generate_library_assets(crest, OUT_DIR / "02_library_assets"))
    all_files.extend(generate_store_capsules(OUT_DIR / "03_store_capsules"))
    all_files.extend(generate_store_screenshots(OUT_DIR / "04_store_screenshots"))

    print(f"Generated {len(all_files)} Steamworks assets under {OUT_DIR.relative_to(REPO_ROOT)}:\n")
    for p in all_files:
        rel = p.relative_to(OUT_DIR)
        kb = p.stat().st_size / 1024.0
        if p.suffix.lower() in {".png", ".jpg", ".jpeg"}:
            with Image.open(p) as im:
                print(f"  {str(rel):<58} {im.width:>4}x{im.height:<4} {im.mode:<5} {kb:7.1f} KB")
        else:
            print(f"  {str(rel):<58} {'(bundle)':<15} {kb:7.1f} KB")


if __name__ == "__main__":
    main()
