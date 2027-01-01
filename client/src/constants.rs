use std::sync::atomic::{AtomicU32, Ordering};

// Baseline logical 16:9 render resolution.
// At 16:9, the top `540 px` renders the isometric game world (matching the
// original 960×540 vertical height) and the bottom `108 px` forms a dedicated
// black HUD dock enclosing the 100 px skill bar.
// On non-16:9 windows (16:10, ultrawide, resized windows), the logical canvas
// expands to fill 100% of the window so there are no dead outer letterbox
// bars; all extra top/side space is usable UI canvas around the framed world.
pub const TARGET_WIDTH: f32 = 1152.0;
pub const TARGET_HEIGHT: f32 = 648.0;

pub const TARGET_WIDTH_INT: u32 = TARGET_WIDTH as u32;
pub const TARGET_HEIGHT_INT: u32 = TARGET_HEIGHT as u32;

/// Height in logical pixels of the black HUD bar along the bottom of the
/// in-game screen (fully encloses the 100 px skill bar below the frame trim).
pub const HUD_BOTTOM_BAR_HEIGHT_INT: u32 = 108;
pub const HUD_BOTTOM_BAR_HEIGHT: f32 = HUD_BOTTOM_BAR_HEIGHT_INT as f32;

/// Maximum playable isometric world width in logical pixels (capped so screen
/// corners stay safely inside the server's populated tile grid).
pub const MAX_WORLD_WIDTH_INT: u32 = TARGET_WIDTH_INT;

/// Maximum playable isometric world height in logical pixels (matches the
/// original 540 px vertical world height).
pub const MAX_WORLD_HEIGHT_INT: u32 = TARGET_HEIGHT_INT - HUD_BOTTOM_BAR_HEIGHT_INT;

/// Maximum dynamic logical canvas dimensions (safety cap for extreme aspect
/// ratios so render targets never exceed GPU texture limits).
pub const MAX_LOGICAL_WIDTH_INT: u32 = 2560;
pub const MAX_LOGICAL_HEIGHT_INT: u32 = 1600;

static LIVE_LOGICAL_WIDTH: AtomicU32 = AtomicU32::new(TARGET_WIDTH_INT);
static LIVE_LOGICAL_HEIGHT: AtomicU32 = AtomicU32::new(TARGET_HEIGHT_INT);

/// Layout of the live logical canvas and the framed playable world viewport
/// inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportLayout {
    /// Total logical canvas width (fills the window horizontally).
    pub width: u32,
    /// Total logical canvas height (fills the window vertically).
    pub height: u32,
    /// Left edge (inclusive) of the playable isometric world viewport.
    pub world_x: u32,
    /// Top edge (inclusive) of the playable isometric world viewport.
    pub world_y: u32,
    /// Width of the playable isometric world viewport.
    pub world_w: u32,
    /// Height of the playable isometric world viewport.
    pub world_h: u32,
}

impl ViewportLayout {
    /// Computes the world/HUD split for a logical canvas of `width × height`.
    ///
    /// Keeps the bottom HUD bar snug at [`HUD_BOTTOM_BAR_HEIGHT_INT`] flush
    /// with the bottom of the canvas, centers the playable world horizontally,
    /// and turns any extra vertical height (16:10 / tall windows) or horizontal
    /// width (ultrawides) into usable black HUD space around the world.
    pub const fn from_logical_size(width: u32, height: u32) -> Self {
        let width = if width < TARGET_WIDTH_INT {
            TARGET_WIDTH_INT
        } else {
            width
        };
        let height = if height < TARGET_HEIGHT_INT {
            TARGET_HEIGHT_INT
        } else {
            height
        };
        let avail_h = height - HUD_BOTTOM_BAR_HEIGHT_INT;
        let world_w = if width < MAX_WORLD_WIDTH_INT {
            width
        } else {
            MAX_WORLD_WIDTH_INT
        };
        let world_h = if avail_h < MAX_WORLD_HEIGHT_INT {
            avail_h
        } else {
            MAX_WORLD_HEIGHT_INT
        };
        let world_x = (width - world_w) / 2;
        let world_y = avail_h - world_h;
        Self {
            width,
            height,
            world_x,
            world_y,
            world_w,
            world_h,
        }
    }

    /// Right edge (exclusive) of the playable world viewport.
    pub const fn world_right(&self) -> u32 {
        self.world_x + self.world_w
    }

    /// Bottom edge (exclusive) of the playable world viewport.
    pub const fn world_bottom(&self) -> u32 {
        self.world_y + self.world_h
    }
}

/// Updates the active logical canvas dimensions (called by the main loop on
/// startup and whenever the window size or display settings change).
pub fn set_logical_size(width: u32, height: u32) {
    let w = width.clamp(TARGET_WIDTH_INT, MAX_LOGICAL_WIDTH_INT);
    let h = height.clamp(TARGET_HEIGHT_INT, MAX_LOGICAL_HEIGHT_INT);
    LIVE_LOGICAL_WIDTH.store(w, Ordering::Relaxed);
    LIVE_LOGICAL_HEIGHT.store(h, Ordering::Relaxed);
}

/// Returns the active logical canvas width in logical pixels.
pub fn logical_width() -> u32 {
    LIVE_LOGICAL_WIDTH.load(Ordering::Relaxed)
}

/// Returns the active logical canvas height in logical pixels.
pub fn logical_height() -> u32 {
    LIVE_LOGICAL_HEIGHT.load(Ordering::Relaxed)
}

/// Returns the active [`ViewportLayout`] for the current logical canvas size.
pub fn viewport_layout() -> ViewportLayout {
    ViewportLayout::from_logical_size(logical_width(), logical_height())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_16_9_has_no_top_or_side_bars() {
        let layout = ViewportLayout::from_logical_size(TARGET_WIDTH_INT, TARGET_HEIGHT_INT);
        assert_eq!(layout.width, 1152);
        assert_eq!(layout.height, 648);
        assert_eq!(layout.world_x, 0);
        assert_eq!(layout.world_y, 0);
        assert_eq!(layout.world_w, 1152);
        assert_eq!(layout.world_h, 540);
        assert_eq!(layout.world_bottom(), 540);
    }

    #[test]
    fn tall_window_expands_top_bar_and_keeps_bottom_bar_flush() {
        let layout = ViewportLayout::from_logical_size(1152, 800);
        assert_eq!(layout.world_x, 0);
        assert_eq!(layout.world_w, 1152);
        assert_eq!(layout.world_h, 540);
        assert_eq!(layout.world_y, 152);
        assert_eq!(layout.world_bottom(), 692);
        assert_eq!(layout.height - layout.world_bottom(), HUD_BOTTOM_BAR_HEIGHT_INT);
    }

    #[test]
    fn ultrawide_window_centers_world_with_usable_side_wings() {
        let layout = ViewportLayout::from_logical_size(1512, 648);
        assert_eq!(layout.world_w, 1152);
        assert_eq!(layout.world_h, 540);
        assert_eq!(layout.world_x, 180);
        assert_eq!(layout.world_right(), 1332);
        assert_eq!(layout.world_y, 0);
    }
}
