use std::{collections::HashMap, fs::File, io::Read, path::PathBuf};

use sdl2::{
    image::{ImageRWops, LoadTexture},
    pixels::PixelFormatEnum,
    render::{BlendMode, Texture, TextureCreator, TextureQuery},
    rwops::RWops,
    video::WindowContext,
};
use zip::ZipArchive;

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
}
