//! Shared Valkey key schema and helpers for live map-tile editing.
//!
//! Mirrors [`crate::template_store`] for the `Map` slice. The `api` crate
//! exposes admin endpoints that read/write individual tiles and enqueue
//! [`MapPatch`] entries; the running server drains the queue between ticks
//! and merges the static fields into its in-memory map while preserving
//! dynamic fields (`ch`, `to_ch`, `it`, `light`, `dlight`).

use crate::constants::{SERVER_MAPX, SERVER_MAPY};
use crate::types::Map;
use bincode::{Decode, Encode};

// ---------------------------------------------------------------------------
//  Key schema
// ---------------------------------------------------------------------------

/// Edge length, in tiles, of one square map chunk.
///
/// The world is persisted as `MAP_CHUNKS_X * MAP_CHUNKS_Y` chunk keys instead
/// of one key per tile, which keeps the key count (and per-key memory
/// overhead) small and makes full-map loads/saves a few hundred round-trips.
pub const MAP_CHUNK_SIZE: usize = 64;

/// Number of tiles stored in one chunk.
pub const MAP_CHUNK_TILES: usize = MAP_CHUNK_SIZE * MAP_CHUNK_SIZE;

/// Number of chunk columns across the world.
pub const MAP_CHUNKS_X: usize = SERVER_MAPX as usize / MAP_CHUNK_SIZE;

/// Number of chunk rows down the world.
pub const MAP_CHUNKS_Y: usize = SERVER_MAPY as usize / MAP_CHUNK_SIZE;

/// Number of tiles in one full-width band of chunks (`MAP_CHUNK_SIZE` rows).
pub const MAP_CHUNK_BAND_TILES: usize = MAP_CHUNK_SIZE * SERVER_MAPX as usize;

const _: () = assert!(
    (SERVER_MAPX as usize).is_multiple_of(MAP_CHUNK_SIZE)
        && (SERVER_MAPY as usize).is_multiple_of(MAP_CHUNK_SIZE),
    "world dimensions must be multiples of MAP_CHUNK_SIZE"
);

/// Valkey key prefix for map chunks: `game:map_chunk:{cx}:{cy}`.
pub const MAP_CHUNK_KEY_PREFIX: &str = "game:map_chunk:";

/// Valkey list key holding queued [`MapPatch`] entries (RPUSH/LPOP).
pub const MAP_PATCH_QUEUE_KEY: &str = "game:map:patch_queue";

/// Valkey key the API writes a JSON reload payload into to flush the queue.
///
/// Carries `{ request_id, requested_at }`. The server's map-patch watcher
/// drains it via `GETDEL`, applies all queued patches synchronously on the
/// tick thread, and writes a status entry under [`map_patch_status_key`].
pub const MAP_PATCH_REQUEST_KEY: &str = "game:map:patch_request";

/// Pub/sub channel name reserved for future automatic patch signalling.
pub const MAP_PATCH_PUBSUB_CHANNEL: &str = "game:map:patch";

/// Valkey counter incremented after every map-tile write through the admin API.
pub const MAP_VERSION_KEY: &str = "game:meta:map:version";

/// Build the Valkey key for one map chunk.
///
/// # Arguments
///
/// * `cx` - Chunk column (`0..MAP_CHUNKS_X`).
/// * `cy` - Chunk row (`0..MAP_CHUNKS_Y`).
///
/// # Returns
///
/// * The fully-formatted key (e.g. `"game:map_chunk:3:7"`).
pub fn map_chunk_key(cx: usize, cy: usize) -> String {
    format!("{}{}:{}", MAP_CHUNK_KEY_PREFIX, cx, cy)
}

/// Locate the chunk holding tile `(x, y)` and the tile's index inside it.
///
/// # Arguments
///
/// * `x` - Tile X coordinate.
/// * `y` - Tile Y coordinate.
///
/// # Returns
///
/// * `(cx, cy, local_index)` where `local_index` is row-major within the chunk.
pub fn chunk_location(x: usize, y: usize) -> (usize, usize, usize) {
    let local = (y % MAP_CHUNK_SIZE) * MAP_CHUNK_SIZE + (x % MAP_CHUNK_SIZE);
    (x / MAP_CHUNK_SIZE, y / MAP_CHUNK_SIZE, local)
}

/// Copy chunk column `cx` out of one full-width band of map rows.
///
/// # Arguments
///
/// * `band` - Exactly [`MAP_CHUNK_BAND_TILES`] tiles: `MAP_CHUNK_SIZE`
///   consecutive full-width world rows in row-major order.
/// * `cx` - Chunk column to copy (`0..MAP_CHUNKS_X`).
///
/// # Returns
///
/// * The chunk's [`MAP_CHUNK_TILES`] tiles in chunk-local row-major order.
///
/// # Panics
///
/// * Panics if `band` is shorter than [`MAP_CHUNK_BAND_TILES`] or `cx` is
///   out of range.
pub fn gather_chunk(band: &[Map], cx: usize) -> Vec<Map> {
    let width = SERVER_MAPX as usize;
    let x0 = cx * MAP_CHUNK_SIZE;
    let mut tiles = Vec::with_capacity(MAP_CHUNK_TILES);
    for row in 0..MAP_CHUNK_SIZE {
        let start = row * width + x0;
        tiles.extend_from_slice(&band[start..start + MAP_CHUNK_SIZE]);
    }
    tiles
}

/// Write a chunk's tiles back into one full-width band of map rows.
///
/// Inverse of [`gather_chunk`].
///
/// # Arguments
///
/// * `band` - Exactly [`MAP_CHUNK_BAND_TILES`] tiles to write into.
/// * `cx` - Chunk column being written (`0..MAP_CHUNKS_X`).
/// * `chunk` - [`MAP_CHUNK_TILES`] tiles in chunk-local row-major order.
///
/// # Panics
///
/// * Panics if `band` or `chunk` are too short or `cx` is out of range.
pub fn scatter_chunk(band: &mut [Map], cx: usize, chunk: &[Map]) {
    let width = SERVER_MAPX as usize;
    let x0 = cx * MAP_CHUNK_SIZE;
    for (row, src) in chunk.chunks_exact(MAP_CHUNK_SIZE).enumerate() {
        let start = row * width + x0;
        band[start..start + MAP_CHUNK_SIZE].copy_from_slice(src);
    }
}

/// Encode one chunk's tiles to the canonical bincode representation.
///
/// # Arguments
///
/// * `tiles` - Chunk tiles in chunk-local row-major order.
///
/// # Returns
///
/// * `Ok(bytes)` on success.
/// * `Err(MapStoreError::Encode)` if `tiles` is not exactly
///   [`MAP_CHUNK_TILES`] long or bincode fails.
pub fn encode_map_chunk(tiles: &[Map]) -> Result<Vec<u8>, MapStoreError> {
    if tiles.len() != MAP_CHUNK_TILES {
        return Err(MapStoreError::Encode(format!(
            "map chunk has {} tiles (expected {})",
            tiles.len(),
            MAP_CHUNK_TILES
        )));
    }
    bincode::encode_to_vec(tiles, bincode::config::standard())
        .map_err(|e| MapStoreError::Encode(e.to_string()))
}

/// Decode one chunk from its canonical bincode representation.
///
/// # Arguments
///
/// * `bytes` - Payload produced by [`encode_map_chunk`].
///
/// # Returns
///
/// * `Ok(tiles)` with exactly [`MAP_CHUNK_TILES`] tiles.
/// * `Err(MapStoreError::Decode)` on bincode failure, trailing bytes, or a
///   wrong tile count.
pub fn decode_map_chunk(bytes: &[u8]) -> Result<Vec<Map>, MapStoreError> {
    let (tiles, consumed): (Vec<Map>, usize) =
        bincode::decode_from_slice(bytes, bincode::config::standard())
            .map_err(|e| MapStoreError::Decode(e.to_string()))?;
    if consumed != bytes.len() {
        return Err(MapStoreError::Decode(format!(
            "trailing bytes after map chunk (consumed {}, total {})",
            consumed,
            bytes.len()
        )));
    }
    if tiles.len() != MAP_CHUNK_TILES {
        return Err(MapStoreError::Decode(format!(
            "map chunk has {} tiles (expected {})",
            tiles.len(),
            MAP_CHUNK_TILES
        )));
    }
    Ok(tiles)
}

/// Build the Valkey key for a map-patch reload-status response.
///
/// # Arguments
///
/// * `request_id` - Identifier returned by the admin API.
///
/// # Returns
///
/// * The fully-formatted status key.
pub fn map_patch_status_key(request_id: &str) -> String {
    format!("game:map:patch_status:{}", request_id)
}

// ---------------------------------------------------------------------------
//  Errors
// ---------------------------------------------------------------------------

/// Error returned by map-store helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapStoreError {
    /// Either `x` or `y` falls outside the world bounds.
    OutOfRange {
        /// Offending X coordinate.
        x: usize,
        /// Offending Y coordinate.
        y: usize,
        /// Allowed exclusive upper bound on X (`SERVER_MAPX`).
        max_x: usize,
        /// Allowed exclusive upper bound on Y (`SERVER_MAPY`).
        max_y: usize,
    },
    /// Encoding the patch or tile to bytes failed.
    Encode(String),
    /// Decoding bytes into a patch or tile failed.
    Decode(String),
}

impl std::fmt::Display for MapStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfRange { x, y, max_x, max_y } => write!(
                f,
                "map coordinates ({}, {}) out of range (max {}x{})",
                x, y, max_x, max_y
            ),
            Self::Encode(msg) => write!(f, "map encode failed: {}", msg),
            Self::Decode(msg) => write!(f, "map decode failed: {}", msg),
        }
    }
}

impl std::error::Error for MapStoreError {}

/// Validate that `(x, y)` falls within the world bounds.
///
/// # Arguments
///
/// * `x` - Tile X coordinate.
/// * `y` - Tile Y coordinate.
///
/// # Returns
///
/// * `Ok(())` when inside `[0, SERVER_MAPX) x [0, SERVER_MAPY)`.
/// * `Err(MapStoreError::OutOfRange { .. })` otherwise.
pub fn validate_map_coords(x: usize, y: usize) -> Result<(), MapStoreError> {
    let max_x = SERVER_MAPX as usize;
    let max_y = SERVER_MAPY as usize;
    if x < max_x && y < max_y {
        Ok(())
    } else {
        Err(MapStoreError::OutOfRange { x, y, max_x, max_y })
    }
}

// ---------------------------------------------------------------------------
//  MapPatch
// ---------------------------------------------------------------------------

/// Static-field overrides for a single map tile.
///
/// The admin API accepts these as the `PUT /admin/world/map/{x}/{y}` body.
/// Only fields managed by world-builders are present; dynamic runtime fields
/// (`ch`, `to_ch`, `it`, `light`, `dlight`) are owned by the tick loop and
/// preserved by the server when the patch is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub struct MapPatch {
    /// Tile X coordinate.
    pub x: u32,
    /// Tile Y coordinate.
    pub y: u32,
    /// Background sprite id.
    pub sprite: u16,
    /// Foreground sprite id.
    pub fsprite: u16,
    /// Tile flags bitset.
    pub flags: u64,
}

impl MapPatch {
    /// Encode this patch to the canonical bincode byte representation.
    ///
    /// # Returns
    ///
    /// * `Ok(bytes)` on success.
    /// * `Err(MapStoreError::Encode)` on bincode failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, MapStoreError> {
        bincode::encode_to_vec(self, bincode::config::standard())
            .map_err(|e| MapStoreError::Encode(e.to_string()))
    }

    /// Decode a patch from canonical bincode bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Encoded patch payload.
    ///
    /// # Returns
    ///
    /// * `Ok(patch)` on success.
    /// * `Err(MapStoreError::Decode)` when bincode decoding fails or trailing
    ///   bytes remain.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MapStoreError> {
        let (value, consumed): (Self, usize) =
            bincode::decode_from_slice(bytes, bincode::config::standard())
                .map_err(|e| MapStoreError::Decode(e.to_string()))?;
        if consumed != bytes.len() {
            return Err(MapStoreError::Decode(format!(
                "trailing bytes after MapPatch (consumed {}, total {})",
                consumed,
                bytes.len()
            )));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a full world where every tile is distinguishable by position.
    fn numbered_world() -> Vec<Map> {
        (0..(SERVER_MAPX as usize * SERVER_MAPY as usize))
            .map(|i| Map {
                sprite: (i % 65_521) as u16,
                flags: i as u64,
                ..Map::default()
            })
            .collect()
    }

    #[test]
    fn map_chunk_key_formats_coords() {
        assert_eq!(map_chunk_key(0, 0), "game:map_chunk:0:0");
        assert_eq!(map_chunk_key(3, 15), "game:map_chunk:3:15");
    }

    #[test]
    fn chunk_location_maps_tile_into_chunk() {
        assert_eq!(chunk_location(0, 0), (0, 0, 0));
        assert_eq!(chunk_location(63, 0), (0, 0, 63));
        assert_eq!(chunk_location(64, 1), (1, 0, MAP_CHUNK_SIZE));
        assert_eq!(
            chunk_location(1023, 1023),
            (MAP_CHUNKS_X - 1, MAP_CHUNKS_Y - 1, MAP_CHUNK_TILES - 1)
        );
    }

    #[test]
    fn gather_scatter_roundtrip_rebuilds_world() {
        let world = numbered_world();
        let mut rebuilt = vec![Map::default(); world.len()];
        for (cy, (src, dst)) in world
            .chunks_exact(MAP_CHUNK_BAND_TILES)
            .zip(rebuilt.chunks_exact_mut(MAP_CHUNK_BAND_TILES))
            .enumerate()
        {
            for cx in 0..MAP_CHUNKS_X {
                let chunk = gather_chunk(src, cx);
                let (x, y) = (cx * MAP_CHUNK_SIZE + 5, cy * MAP_CHUNK_SIZE + 7);
                let (_, _, local) = chunk_location(x, y);
                assert_eq!(chunk[local], world[y * SERVER_MAPX as usize + x]);
                scatter_chunk(dst, cx, &chunk);
            }
        }
        assert!(rebuilt == world);
    }

    #[test]
    fn map_chunk_encode_decode_roundtrip() {
        let world = numbered_world();
        let chunk = gather_chunk(&world[MAP_CHUNK_BAND_TILES..], 2);
        let bytes = encode_map_chunk(&chunk).expect("encode");
        assert_eq!(decode_map_chunk(&bytes).expect("decode"), chunk);
    }

    #[test]
    fn map_chunk_rejects_wrong_tile_count() {
        assert!(matches!(
            encode_map_chunk(&[Map::default(); 3]),
            Err(MapStoreError::Encode(_))
        ));
        let short = bincode::encode_to_vec(vec![Map::default(); 3], bincode::config::standard())
            .expect("encode");
        assert!(matches!(
            decode_map_chunk(&short),
            Err(MapStoreError::Decode(_))
        ));
    }

    #[test]
    fn map_chunk_decode_rejects_trailing_bytes() {
        let mut bytes = encode_map_chunk(&vec![Map::default(); MAP_CHUNK_TILES]).expect("encode");
        bytes.push(0);
        assert!(decode_map_chunk(&bytes).is_err());
    }

    #[test]
    fn map_patch_status_key_includes_id() {
        assert_eq!(map_patch_status_key("abc"), "game:map:patch_status:abc");
    }

    #[test]
    fn validate_coords_accepts_in_range() {
        assert!(validate_map_coords(0, 0).is_ok());
        assert!(
            validate_map_coords((SERVER_MAPX as usize) - 1, (SERVER_MAPY as usize) - 1).is_ok()
        );
    }

    #[test]
    fn validate_coords_rejects_out_of_range() {
        assert!(matches!(
            validate_map_coords(SERVER_MAPX as usize, 0),
            Err(MapStoreError::OutOfRange { .. })
        ));
        assert!(matches!(
            validate_map_coords(0, SERVER_MAPY as usize),
            Err(MapStoreError::OutOfRange { .. })
        ));
    }

    #[test]
    fn map_patch_roundtrip() {
        let patch = MapPatch {
            x: 10,
            y: 20,
            sprite: 42,
            fsprite: 99,
            flags: 0xDEADBEEFCAFEBABE,
        };
        let bytes = patch.to_bytes().expect("encode");
        let decoded = MapPatch::from_bytes(&bytes).expect("decode");
        assert_eq!(patch, decoded);
    }

    #[test]
    fn map_patch_decode_rejects_trailing_bytes() {
        let patch = MapPatch {
            x: 1,
            y: 2,
            sprite: 3,
            fsprite: 4,
            flags: 5,
        };
        let mut bytes = patch.to_bytes().expect("encode");
        bytes.push(0);
        assert!(MapPatch::from_bytes(&bytes).is_err());
    }
}
