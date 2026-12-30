use std::{collections::HashMap, fs::File, io::Read, path::PathBuf};

use sdl2::{
    image::{ImageRWops, LoadTexture},
    pixels::PixelFormatEnum,
    render::{BlendMode, Texture, TextureCreator, TextureQuery},
    rwops::RWops,
    video::WindowContext,
};
use zip::ZipArchive;

/// Whether a cached circle mask texture is a solid disc or a 1-pixel ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CircleStyle {
    /// Solid filled disc.
    Filled,
    /// 1-pixel-wide outline ring.
    Outline,
}

/// Edge rasterization style for cached circle mask textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CircleEdge {
    /// Crisp integer midpoint-circle pixels with hard binary alpha (0 or 255).
    PixelExact,
    /// Smooth analytical signed-distance coverage along the circle boundary.
    AntiAliased,
}

/// Pre-decoded RGBA pixel data for a single sprite image.
///
/// Used for CPU-side operations (e.g. average-color calculation) that do not
/// require a GPU texture.
pub struct CachedRgbaImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Lazy-loading sprite and texture cache backed by a ZIP archive.
///
/// Textures are loaded from `images.zip` on first access and kept in memory
/// for the lifetime of the cache. Average per-sprite colors and raw RGBA
/// pixel data are also cached for minimap and hit-test use.
///
/// The lifetime `'tc` ties all GPU textures to the [`TextureCreator`] that
/// produced them, ensuring they cannot outlive the renderer.
pub struct GraphicsCache<'tc> {
    sprite_cache: HashMap<usize, Texture<'tc>>,
    /// Greyscale copies of sprites (see [`GraphicsCache::get_white_texture`]).
    white_sprite_cache: HashMap<usize, Texture<'tc>>,
    /// Cached white circle mask textures keyed by `(diameter, style, edge)`.
    circle_cache: HashMap<(u32, CircleStyle, CircleEdge), Texture<'tc>>,
    avg_color_cache: HashMap<usize, (u8, u8, u8)>,
    rgba_image_cache: HashMap<usize, CachedRgbaImage>,
    creator: &'tc TextureCreator<WindowContext>,
    archive: ZipArchive<File>,
    index_to_filename: HashMap<usize, String>,
    /// Streaming texture used for minimap rendering (128x128 RGBA).
    pub minimap_texture: Option<Texture<'tc>>,
    /// Streaming texture for the smooth-lighting floor lightmap (see
    /// [`GraphicsCache::lightmap_texture`]).
    lightmap_texture: Option<Texture<'tc>>,
    /// Next synthetic sprite ID for textures loaded from the filesystem.
    next_custom_id: usize,
}

impl<'tc> GraphicsCache<'tc> {
    /// Opens `images.zip` at the given path and builds a sprite-ID-to-filename
    /// index for lazy texture loading.
    ///
    /// # Arguments
    /// * `path_to_zip` - Filesystem path to the `images.zip` archive.
    /// * `creator` - SDL2 texture creator bound to the window.
    ///
    /// # Returns
    /// * A new `GraphicsCache`. Panics if the archive cannot be opened.
    pub fn new(path_to_zip: PathBuf, creator: &'tc TextureCreator<WindowContext>) -> Self {
        let file = match File::open(path_to_zip) {
            Ok(f) => f,
            Err(e) => {
                log::error!("Failed to open gfx.zip: {}", e);
                panic!("Failed to open gfx.zip: {}", e);
            }
        };

        let mut archive = match ZipArchive::new(file) {
            Ok(archive) => archive,
            Err(e) => {
                log::error!("Failed to read gfx.zip: {}", e);
                panic!("Failed to read gfx.zip: {}", e);
            }
        };

        log::info!("Building index of gfx.zip contents...");
        let mut index_to_filename = HashMap::new();
        for i in 0..archive.len() {
            if let Ok(file) = archive.by_index(i) {
                let name = file.name().to_owned();
                // Skip directory entries
                if !name.ends_with('/') {
                    // Our sprite IDs are numeric filenames (e.g. 00031.png). Some zip builds
                    // include a directory prefix (e.g. images/00031.png), so parse only the
                    // final path component.
                    let file_name = std::path::Path::new(&name)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    let stem = file_name.split('.').next().unwrap_or("");
                    if let Ok(id) = stem.parse::<usize>() {
                        index_to_filename.insert(id, name);
                    }
                }
            }
        }

        log::info!("Successfully loaded gfx.zip with {} files", archive.len());

        GraphicsCache {
            sprite_cache: HashMap::new(),
            white_sprite_cache: HashMap::new(),
            circle_cache: HashMap::new(),
            avg_color_cache: HashMap::new(),
            rgba_image_cache: HashMap::new(),
            creator,
            archive,
            index_to_filename,
            minimap_texture: None,
            lightmap_texture: None,
            next_custom_id: 100_000,
        }
    }

    /// Returns the alpha-weighted average color of a sprite.
    ///
    /// If the color has not been calculated yet, the sprite is loaded from
    /// the ZIP archive as a side-effect.
    ///
    /// # Arguments
    /// * `id` - Numeric sprite ID.
    ///
    /// # Returns
    /// * `(r, g, b)` tuple. Returns `(0, 0, 0)` for fully-transparent or
    ///   missing sprites.
    pub fn get_avg_color(&mut self, id: usize) -> (u8, u8, u8) {
        if let Some(color) = self.avg_color_cache.get(&id) {
            return *color;
        }

        // If the average color isn't cached, load the texture to calculate it (this will cache it for next time)
        self.get_texture(id);
        *self.avg_color_cache.get(&id).unwrap_or_else(|| {
            log::warn!(
                "Average color not found for sprite ID {}. Returning (0, 0, 0).",
                id
            );
            &(0, 0, 0)
        })
    }

    /// Ensure the minimap streaming texture exists (128×128, ABGR8888).
    /// ABGR8888 stores bytes in memory as [R,G,B,A] on little-endian, which
    /// matches the xmap buffer layout directly.
    pub fn ensure_minimap_texture(&mut self) {
        if self.minimap_texture.is_none() {
            match self
                .creator
                .create_texture_streaming(Some(PixelFormatEnum::ABGR8888), 128, 128)
            {
                Ok(mut tex) => {
                    tex.set_blend_mode(sdl2::render::BlendMode::BLEND);
                    self.minimap_texture = Some(tex);
                }
                Err(e) => {
                    log::error!("Failed to create minimap texture: {}", e);
                }
            }
        }
    }

    /// Returns the floor lightmap streaming texture, (re)creating it when it
    /// does not exist yet or has a different size.
    ///
    /// The texture is ABGR8888 (`[r, g, b, a]` bytes in memory), multiplies
    /// whatever it is drawn over (`BlendMode::MOD`) and is linearly filtered so
    /// the light is interpolated smoothly between texels when it is stretched.
    ///
    /// # Arguments
    /// * `width` - Width in texels.
    /// * `height` - Height in texels.
    ///
    /// # Returns
    /// * The texture, or the SDL error if it cannot be created.
    pub fn lightmap_texture(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<&mut Texture<'tc>, String> {
        let size_ok = self.lightmap_texture.as_ref().is_some_and(|t| {
            let q = t.query();
            q.width == width && q.height == height
        });
        if !size_ok {
            let mut tex = self
                .creator
                .create_texture_streaming(Some(PixelFormatEnum::ABGR8888), width, height)
                .map_err(|e| e.to_string())?;
            tex.set_blend_mode(sdl2::render::BlendMode::MOD);
            tex.set_scale_mode(sdl2::render::ScaleMode::Linear);
            self.lightmap_texture = Some(tex);
        }
        Ok(self
            .lightmap_texture
            .as_mut()
            .expect("lightmap texture was just created"))
    }

    /// Returns a mutable reference to the GPU texture for the given sprite ID.
    ///
    /// The texture is loaded from `images.zip` on first access and cached.
    /// If the sprite cannot be loaded, a fallback error texture (ID 128) is
    /// used instead.
    ///
    /// # Arguments
    /// * `id` - Numeric sprite ID.
    ///
    /// # Returns
    /// * `&mut Texture<'tc>` — the caller may set blend/color/alpha modulation
    ///   but must reset it before yielding control.
    pub fn get_texture(&mut self, id: usize) -> &mut Texture<'tc> {
        const ERROR_SPRITE_ID: usize = 128;
        if !self.sprite_cache.contains_key(&id) {
            let texture = self.load_texture_from_zip(id);
            let final_texture = if let Some(tex) = texture {
                tex
            } else {
                log::warn!(
                    "Failed to load texture for sprite ID {}. Using error texture.",
                    id
                );
                self.load_texture_from_zip(ERROR_SPRITE_ID)
                    .unwrap_or_else(|| {
                        panic!(
                            "Failed to load error texture with ID {}. gfx.zip may be corrupted.",
                            ERROR_SPRITE_ID
                        );
                    })
            };
            self.sprite_cache.insert(id, final_texture);
        }

        self.sprite_cache.get_mut(&id).unwrap()
    }

    /// Returns a greyscale ("white") copy of a sprite, building it on first use.
    ///
    /// Colour modulation multiplies the texture's own colours, so tinting a
    /// coloured sprite (e.g. the yellow bitmap font) can never reach arbitrary
    /// colours. The white copy replaces each pixel's RGB with its normalised
    /// brightness (see [`whiten_rgba`]) so a tint renders as that exact colour
    /// while shading and black outlines are preserved.
    ///
    /// # Arguments
    /// * `id` - Numeric sprite ID.
    ///
    /// # Returns
    /// * `&mut Texture<'tc>` — falls back to the original sprite if the white
    ///   copy cannot be built. The caller must reset any modulation it sets.
    pub fn get_white_texture(&mut self, id: usize) -> &mut Texture<'tc> {
        if !self.white_sprite_cache.contains_key(&id) {
            self.get_texture(id);
            let Some(texture) = self.build_white_texture(id) else {
                log::warn!("Failed to build white texture for sprite ID {id}; using original.");
                return self.get_texture(id);
            };
            self.white_sprite_cache.insert(id, texture);
        }

        self.white_sprite_cache.get_mut(&id).unwrap()
    }

    /// Builds a static texture from the whitened RGBA pixels of a loaded sprite.
    ///
    /// # Arguments
    /// * `id` - Numeric sprite ID whose RGBA pixels are already cached.
    ///
    /// # Returns
    /// * `Some(Texture)` on success, `None` if the pixels are not cached or
    ///   texture creation fails.
    fn build_white_texture(&self, id: usize) -> Option<Texture<'tc>> {
        let image = self.rgba_image_cache.get(&id)?;
        let mut pixels = image.pixels.clone();
        whiten_rgba(&mut pixels);
        let mut texture = self
            .creator
            .create_texture_static(
                PixelFormatEnum::RGBA32,
                image.width as u32,
                image.height as u32,
            )
            .ok()?;
        texture.update(None, &pixels, image.width * 4).ok()?;
        texture.set_blend_mode(BlendMode::BLEND);
        Some(texture)
    }

    /// Returns a cached pure-white RGBA mask texture for a circle of the given
    /// pixel diameter, fill style, and edge style.
    ///
    /// The texture has dimensions `diameter × diameter`:
    /// - Odd diameters (`2 * r + 1`) are centered on texel `(r, r)` to match
    ///   integer-centered midpoint circles.
    /// - Even diameters (`2 * r`) are centered on `(r - 0.5, r - 0.5)` so they
    ///   align symmetrically inside a `2r × 2r` bounding square without
    ///   overhanging the right or bottom edge.
    ///
    /// Callers may set color/alpha modulation and blend mode before drawing,
    /// and must reset them afterward.
    ///
    /// # Arguments
    /// * `diameter` - Circle width and height in logical pixels (must be >= 1).
    /// * `style` - Filled disc or 1-pixel outline.
    /// * `edge` - Pixel-exact or anti-aliased edge rendering.
    ///
    /// # Returns
    /// * `&mut Texture<'tc>` on success, or an SDL2 error string.
    pub fn get_circle_texture(
        &mut self,
        diameter: u32,
        style: CircleStyle,
        edge: CircleEdge,
    ) -> Result<&mut Texture<'tc>, String> {
        if diameter == 0 {
            return Err("Circle texture diameter must be at least 1".to_owned());
        }
        let key = (diameter, style, edge);
        if !self.circle_cache.contains_key(&key) {
            let pixels = rasterize_circle_mask(diameter, style, edge);
            let mut texture = self
                .creator
                .create_texture_static(PixelFormatEnum::RGBA32, diameter, diameter)
                .map_err(|e| e.to_string())?;
            texture
                .update(None, &pixels, (diameter as usize) * 4)
                .map_err(|e| e.to_string())?;
            texture.set_blend_mode(BlendMode::BLEND);
            texture.set_scale_mode(match edge {
                CircleEdge::PixelExact => sdl2::render::ScaleMode::Nearest,
                CircleEdge::AntiAliased => sdl2::render::ScaleMode::Linear,
            });
            self.circle_cache.insert(key, texture);
        }

        Ok(self
            .circle_cache
            .get_mut(&key)
            .expect("circle texture was just inserted"))
    }

    /// Loads a texture from a filesystem path (not from the ZIP archive).
    ///
    /// The texture is assigned a synthetic sprite ID (starting at 100 000)
    /// and cached like any other sprite.  Subsequent calls with the same ID
    /// use the cached texture.
    ///
    /// # Arguments
    ///
    /// * `path` - Filesystem path to a PNG (or other SDL2_image-supported) file.
    ///
    /// # Returns
    ///
    /// The assigned sprite ID on success, or an error message.
    pub fn load_texture_from_path(&mut self, path: &std::path::Path) -> Result<usize, String> {
        let mut file =
            File::open(path).map_err(|e| format!("Failed to open {}: {}", path.display(), e))?;
        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        let texture = self
            .creator
            .load_texture_bytes(&buffer)
            .map_err(|e| format!("Failed to decode texture from {}: {}", path.display(), e))?;
        let id = self.next_custom_id;
        self.next_custom_id += 1;
        self.sprite_cache.insert(id, texture);
        Ok(id)
    }

    /// Returns the pixel dimensions of a cached texture.
    ///
    /// # Arguments
    ///
    /// * `id` - Sprite ID (must already be loaded).
    ///
    /// # Returns
    ///
    /// `(width, height)` in pixels, or `(0, 0)` if the ID is not cached.
    pub fn query_texture_size(&self, id: usize) -> (u32, u32) {
        if let Some(tex) = self.sprite_cache.get(&id) {
            let TextureQuery { width, height, .. } = tex.query();
            (width, height)
        } else {
            (0, 0)
        }
    }

    /// Loads and decodes a single sprite from the ZIP archive, caching its
    /// average color and RGBA pixels as a side-effect.
    ///
    /// # Arguments
    /// * `id` - Numeric sprite ID.
    ///
    /// # Returns
    /// * `Some(Texture)` on success, `None` if the sprite is not in the archive
    ///   or decoding fails.
    fn load_texture_from_zip(&mut self, id: usize) -> Option<Texture<'tc>> {
        if let Some(filename) = self.index_to_filename.get(&id)
            && let Ok(mut file) = self.archive.by_name(filename)
        {
            let mut buffer = Vec::new();
            file.read_to_end(&mut buffer).ok()?;
            if let Ok(texture) = self.creator.load_texture_bytes(&buffer) {
                self.avg_color_cache
                    .insert(id, Self::calculate_avg_color(&buffer));
                if let Some(rgba_image) = Self::decode_rgba_image(&buffer) {
                    self.rgba_image_cache.insert(id, rgba_image);
                }
                return Some(texture);
            }
        }

        None
    }

    /// Computes the alpha-weighted average RGB color of raw PNG/image bytes.
    ///
    /// # Arguments
    /// * `image_bytes` - Raw image file bytes (e.g. PNG).
    ///
    /// # Returns
    /// * `(r, g, b)` average color. Returns `(0, 0, 0)` on decode failure
    ///   or if all pixels are fully transparent.
    fn calculate_avg_color(image_bytes: &[u8]) -> (u8, u8, u8) {
        let rgba_image = match Self::decode_rgba_image(image_bytes) {
            Some(image) => image,
            None => {
                log::warn!(
                    "Failed to decode image for average color calculation. Returning (0, 0, 0)."
                );
                return (0, 0, 0);
            }
        };

        if rgba_image.width == 0 || rgba_image.height == 0 {
            log::warn!(
                "Image has zero width or height for average color calculation. Returning (0, 0, 0)."
            );
            return (0, 0, 0);
        }

        let pixels = &rgba_image.pixels;

        let mut total_r: u64 = 0;
        let mut total_g: u64 = 0;
        let mut total_b: u64 = 0;

        let mut pixels_counted: u64 = 0;
        for pixel in pixels.as_chunks::<4>().0 {
            if pixel[3] == 0 {
                continue; // Skip fully transparent pixels
            }

            let r = u64::from(pixel[0]);
            let g = u64::from(pixel[1]);
            let b = u64::from(pixel[2]);

            total_r += r;
            total_g += g;
            total_b += b;
            pixels_counted += 1;
        }

        if pixels_counted == 0 {
            log::warn!(
                "All pixels are fully transparent for average color calculation. Returning (0, 0, 0)."
            );
            return (0, 0, 0); // Avoid division by zero if all pixels are transparent
        }

        (
            (total_r / pixels_counted) as u8,
            (total_g / pixels_counted) as u8,
            (total_b / pixels_counted) as u8,
        )
    }

    /// Decodes raw image bytes into a contiguous RGBA pixel buffer.
    ///
    /// # Arguments
    /// * `image_bytes` - Raw image file bytes (e.g. PNG).
    ///
    /// # Returns
    /// * `Some(CachedRgbaImage)` on success, `None` on decode failure.
    fn decode_rgba_image(image_bytes: &[u8]) -> Option<CachedRgbaImage> {
        let rwops = match RWops::from_bytes(image_bytes) {
            Ok(rwops) => rwops,
            Err(error) => {
                log::warn!("Failed to create RWops for image decode: {}", error);
                return None;
            }
        };

        let surface = match rwops.load() {
            Ok(surface) => surface,
            Err(error) => {
                log::warn!("Failed to decode image: {}", error);
                return None;
            }
        };

        let surface = match surface.convert_format(PixelFormatEnum::RGBA32) {
            Ok(surface) => surface,
            Err(error) => {
                log::warn!("Failed to convert image format to RGBA32: {}", error);
                return None;
            }
        };

        let width = surface.width() as usize;
        let height = surface.height() as usize;
        if width == 0 || height == 0 {
            return None;
        }

        let pixels = match surface.without_lock() {
            Some(pixels) => pixels,
            None => {
                log::warn!("Failed to access pixel buffer for image decode");
                return None;
            }
        };

        let pitch = surface.pitch() as usize;
        let row_size = width * 4;
        let mut contiguous = Vec::with_capacity(height * row_size);

        for y in 0..height {
            let row_start = y * pitch;
            let row_end = row_start + row_size;
            contiguous.extend_from_slice(&pixels[row_start..row_end]);
        }

        Some(CachedRgbaImage {
            width,
            height,
            pixels: contiguous,
        })
    }
}

/// Rasterizes a `diameter × diameter` RGBA8 white circle mask.
///
/// Every texel has `RGB = (255, 255, 255)` so color modulation tints cleanly
/// without dark fringes under linear filtering, and the alpha channel encodes
/// the circle mask:
/// - [`CircleEdge::PixelExact`]: midpoint circle algorithm for odd diameters
///   (`2r + 1`, centered on `(r, r)`) and exact symmetric integer disc/boundary
///   for even diameters (`2r`, centered on `(r - 0.5, r - 0.5)`), with binary
///   alpha (`0` or `255`) and no double-draw.
/// - [`CircleEdge::AntiAliased`]: analytical signed-distance coverage along
///   the boundary.
///
/// # Arguments
/// * `diameter` - Circle width and height in pixels. `0` yields an empty buffer;
///   `1` yields a single opaque white pixel.
/// * `style` - Filled disc or 1-pixel outline.
/// * `edge` - Pixel-exact or anti-aliased edges.
///
/// # Returns
/// * Tightly packed RGBA8 pixel buffer of length `diameter² * 4`.
pub fn rasterize_circle_mask(diameter: u32, style: CircleStyle, edge: CircleEdge) -> Vec<u8> {
    if diameter == 0 {
        return Vec::new();
    }

    let dim = diameter as usize;
    let mut pixels = vec![0u8; dim * dim * 4];
    for px in pixels.chunks_exact_mut(4) {
        px[0] = 255;
        px[1] = 255;
        px[2] = 255;
    }

    if diameter == 1 {
        pixels[3] = 255;
        return pixels;
    }

    let set_alpha = |buf: &mut [u8], x: i32, y: i32, alpha: u8| {
        if x >= 0 && y >= 0 && (x as usize) < dim && (y as usize) < dim {
            buf[(y as usize * dim + x as usize) * 4 + 3] = alpha;
        }
    };

    match edge {
        CircleEdge::PixelExact if diameter % 2 == 1 => {
            let r = (diameter / 2) as i32;
            let cx = r;
            let cy = r;
            let mut x = r;
            let mut y = 0i32;
            let mut err = 1 - r;

            while x >= y {
                match style {
                    CircleStyle::Filled => {
                        for (row_y, half_w) in
                            [(cy + y, x), (cy - y, x), (cy + x, y), (cy - x, y)]
                        {
                            for px in (cx - half_w)..=(cx + half_w) {
                                set_alpha(&mut pixels, px, row_y, 255);
                            }
                        }
                    }
                    CircleStyle::Outline => {
                        for (px, py) in [
                            (cx + x, cy + y),
                            (cx - x, cy + y),
                            (cx + x, cy - y),
                            (cx - x, cy - y),
                            (cx + y, cy + x),
                            (cx - y, cy + x),
                            (cx + y, cy - x),
                            (cx - y, cy - x),
                        ] {
                            set_alpha(&mut pixels, px, py, 255);
                        }
                    }
                }

                y += 1;
                if err < 0 {
                    err += 2 * y + 1;
                } else {
                    x -= 1;
                    err += 2 * (y - x) + 1;
                }
            }
        }
        CircleEdge::PixelExact => {
            // Even diameter `d = 2r`: center sits at `(r - 0.5, r - 0.5)`.
            // Using doubled coordinates `dx = 2*x + 1 - d`, a pixel center is
            // inside the inscribed circle iff `dx² + dy² <= d²`.
            let d = i64::from(diameter);
            let d2 = d * d;
            let inside = |x: i64, y: i64| -> bool {
                if x < 0 || y < 0 || x >= d || y >= d {
                    return false;
                }
                let dx = 2 * x + 1 - d;
                let dy = 2 * y + 1 - d;
                dx * dx + dy * dy <= d2
            };
            for py in 0..d {
                for px in 0..d {
                    if !inside(px, py) {
                        continue;
                    }
                    let lit = match style {
                        CircleStyle::Filled => true,
                        CircleStyle::Outline => {
                            !inside(px - 1, py)
                                || !inside(px + 1, py)
                                || !inside(px, py - 1)
                                || !inside(px, py + 1)
                        }
                    };
                    if lit {
                        set_alpha(&mut pixels, px as i32, py as i32, 255);
                    }
                }
            }
        }
        CircleEdge::AntiAliased => {
            let center = (diameter as f32 - 1.0) * 0.5;
            let fill_r = (diameter / 2) as f32;
            let outline_r = center;
            for py in 0..dim {
                let dy = py as f32 - center;
                for px in 0..dim {
                    let dx = px as f32 - center;
                    let dist = dx.hypot(dy);
                    let coverage = match style {
                        CircleStyle::Filled => (fill_r + 0.5 - dist).clamp(0.0, 1.0),
                        CircleStyle::Outline => (1.0 - (dist - outline_r).abs()).clamp(0.0, 1.0),
                    };
                    pixels[(py * dim + px) * 4 + 3] = (coverage * 255.0).round() as u8;
                }
            }
        }
    }

    pixels
}

/// Converts an RGBA8 pixel buffer to greyscale "white" in place.
///
/// Each visible pixel's RGB becomes its brightest channel, rescaled so the
/// brightest visible pixel in the image is pure white. Alpha is untouched, so
/// shading and black outlines survive and colour modulation then yields the
/// requested tint exactly on the brightest pixels.
///
/// # Arguments
///
/// * `pixels` - Tightly packed RGBA8 pixels (length a multiple of 4).
pub fn whiten_rgba(pixels: &mut [u8]) {
    let (chunks, _) = pixels.as_chunks_mut::<4>();
    let peak = chunks
        .iter()
        .filter(|p| p[3] > 0)
        .map(|p| p[0].max(p[1]).max(p[2]))
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return;
    }
    for p in chunks.iter_mut().filter(|p| p[3] > 0) {
        let v = (u16::from(p[0].max(p[1]).max(p[2])) * 255 / u16::from(peak)) as u8;
        p[0] = v;
        p[1] = v;
        p[2] = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whiten_rgba_normalises_brightness_and_keeps_outline() {
        let mut px = vec![
            255, 228, 106, 255, // brightest glyph pixel
            208, 190, 106, 255, // darker shade
            0, 0, 0, 255, // black outline
            90, 90, 90, 0, // transparent: untouched
        ];
        whiten_rgba(&mut px);
        assert_eq!(
            px,
            vec![
                255, 255, 255, 255, 208, 208, 208, 255, 0, 0, 0, 255, 90, 90, 90, 0
            ]
        );
    }

    #[test]
    fn whiten_rgba_all_transparent_is_noop() {
        let mut px = vec![10, 20, 30, 0, 40, 50, 60, 0];
        whiten_rgba(&mut px);
        assert_eq!(px, vec![10, 20, 30, 0, 40, 50, 60, 0]);
    }

    fn alpha_at(pixels: &[u8], dim: usize, x: usize, y: usize) -> u8 {
        pixels[(y * dim + x) * 4 + 3]
    }

    #[test]
    fn rasterize_circle_mask_diameter_zero_and_one() {
        for style in [CircleStyle::Filled, CircleStyle::Outline] {
            for edge in [CircleEdge::PixelExact, CircleEdge::AntiAliased] {
                assert!(rasterize_circle_mask(0, style, edge).is_empty());
                assert_eq!(
                    rasterize_circle_mask(1, style, edge),
                    vec![255, 255, 255, 255]
                );
            }
        }
    }

    #[test]
    fn rasterize_circle_mask_pixel_exact_filled_is_symmetric_and_binary() {
        let dim = 21usize; // odd diameter (r = 10)
        let px = rasterize_circle_mask(dim as u32, CircleStyle::Filled, CircleEdge::PixelExact);
        assert_eq!(px.len(), dim * dim * 4);

        // RGB is white everywhere and alpha is strictly 0 or 255.
        for chunk in px.chunks_exact(4) {
            assert_eq!(&chunk[0..3], &[255, 255, 255]);
            assert!(chunk[3] == 0 || chunk[3] == 255);
        }

        // Center and cardinal extremes are opaque; corners are transparent.
        assert_eq!(alpha_at(&px, dim, 10, 10), 255);
        assert_eq!(alpha_at(&px, dim, 0, 10), 255);
        assert_eq!(alpha_at(&px, dim, 20, 10), 255);
        assert_eq!(alpha_at(&px, dim, 10, 0), 255);
        assert_eq!(alpha_at(&px, dim, 10, 20), 255);
        assert_eq!(alpha_at(&px, dim, 0, 0), 0);
        assert_eq!(alpha_at(&px, dim, 20, 20), 0);

        // 8-way reflection symmetry.
        for y in 0..dim {
            for x in 0..dim {
                let a = alpha_at(&px, dim, x, y);
                assert_eq!(a, alpha_at(&px, dim, dim - 1 - x, y));
                assert_eq!(a, alpha_at(&px, dim, x, dim - 1 - y));
                assert_eq!(a, alpha_at(&px, dim, y, x));
            }
        }
    }

    #[test]
    fn rasterize_circle_mask_even_diameter_is_symmetric_and_fits_box() {
        let dim = 32usize; // even diameter (2 * 16)
        for style in [CircleStyle::Filled, CircleStyle::Outline] {
            for edge in [CircleEdge::PixelExact, CircleEdge::AntiAliased] {
                let px = rasterize_circle_mask(dim as u32, style, edge);
                assert_eq!(px.len(), dim * dim * 4);
                assert_eq!(alpha_at(&px, dim, 0, 0), 0);
                assert_eq!(alpha_at(&px, dim, dim - 1, dim - 1), 0);
                // Edges mid-span are lit symmetrically on all four sides.
                assert!(alpha_at(&px, dim, 0, dim / 2) > 200);
                assert!(alpha_at(&px, dim, dim - 1, dim / 2) > 200);
                assert!(alpha_at(&px, dim, dim / 2, 0) > 200);
                assert!(alpha_at(&px, dim, dim / 2, dim - 1) > 200);

                for y in 0..dim {
                    for x in 0..dim {
                        let a = alpha_at(&px, dim, x, y);
                        assert_eq!(a, alpha_at(&px, dim, dim - 1 - x, y));
                        assert_eq!(a, alpha_at(&px, dim, x, dim - 1 - y));
                        assert_eq!(a, alpha_at(&px, dim, y, x));
                    }
                }
            }
        }
    }

    #[test]
    fn rasterize_circle_mask_pixel_exact_outline_leaves_center_empty() {
        let dim = 17usize; // odd diameter (r = 8)
        let px = rasterize_circle_mask(dim as u32, CircleStyle::Outline, CircleEdge::PixelExact);

        assert_eq!(alpha_at(&px, dim, 8, 8), 0);
        assert_eq!(alpha_at(&px, dim, 0, 8), 255);
        assert_eq!(alpha_at(&px, dim, 16, 8), 255);
        assert_eq!(alpha_at(&px, dim, 8, 0), 255);
        assert_eq!(alpha_at(&px, dim, 8, 16), 255);
        assert_eq!(alpha_at(&px, dim, 0, 0), 0);
    }

    #[test]
    fn rasterize_circle_mask_antialiased_has_smooth_boundary_alpha() {
        let dim = 25usize; // odd diameter (r = 12)

        let filled =
            rasterize_circle_mask(dim as u32, CircleStyle::Filled, CircleEdge::AntiAliased);
        assert_eq!(alpha_at(&filled, dim, 12, 12), 255);
        assert_eq!(alpha_at(&filled, dim, 0, 0), 0);
        assert!(
            filled.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255),
            "anti-aliased filled circle should have partial alpha boundary pixels"
        );

        let outline =
            rasterize_circle_mask(dim as u32, CircleStyle::Outline, CircleEdge::AntiAliased);
        assert_eq!(alpha_at(&outline, dim, 12, 12), 0);
        assert_eq!(alpha_at(&outline, dim, 0, 12), 255);
        assert_eq!(alpha_at(&outline, dim, 0, 0), 0);
        assert!(
            outline.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255),
            "anti-aliased outline should have partial alpha boundary pixels"
        );
    }
}
