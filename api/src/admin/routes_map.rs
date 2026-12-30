//! Admin route handlers for live map-tile editing.
//!
//! The bulk fetch (`GET /admin/world/map`) and per-tile GET respond with raw
//! bincode (`application/octet-stream`); per-tile PUT accepts a bincode
//! [`MapPatch`] body. Coordination endpoints use JSON.

use crate::ApiState;
use crate::admin::types::{
    MapReloadRequest, MapReloadResponse, MapReloadStatusResponse, MapVersionResponse,
    PutMapTileResponse,
};
use crate::admin::valkey_helpers::{
    bad_request, enqueue_reload, internal_error, not_found, read_reload_status, read_version,
};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use mag_core::admin_store::AdminReloadKind;
use mag_core::map_store::{self, MAP_PATCH_QUEUE_KEY, MAP_VERSION_KEY, MapPatch, MapStoreError};
use mag_core::types::Map;
use redis::AsyncCommands;
use redis::pipe;

// ---------------------------------------------------------------------------
//  Bulk map fetch
// ---------------------------------------------------------------------------

/// GET `/admin/world/map` — returns bincode `Vec<Map>` in row-major order.
///
/// Reads the world from its `game:map_chunk:{cx}:{cy}` keys, one full-width
/// band of chunks per pipeline, and reassembles row-major order.
pub(crate) async fn get_map_bulk(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    let mut tiles = vec![Map::default(); map_store::MAP_CHUNKS_Y * map_store::MAP_CHUNK_BAND_TILES];

    for (cy, band) in tiles
        .chunks_exact_mut(map_store::MAP_CHUNK_BAND_TILES)
        .enumerate()
    {
        let mut pipeline = pipe();
        for cx in 0..map_store::MAP_CHUNKS_X {
            pipeline.cmd("GET").arg(map_store::map_chunk_key(cx, cy));
        }

        let chunks: Vec<Option<Vec<u8>>> = match pipeline.query_async(&mut con).await {
            Ok(v) => v,
            Err(e) => {
                warn!("admin get_map_bulk pipeline failed: {}", e);
                return internal_error("valkey_error", "Failed to read map chunks");
            }
        };

        for (cx, bytes_opt) in chunks.into_iter().enumerate() {
            let Some(bytes) = bytes_opt else {
                // Missing chunk means the world has not been seeded; return
                // 404 with a clear message rather than partial data.
                return not_seeded(cx, cy);
            };
            match map_store::decode_map_chunk(&bytes) {
                Ok(chunk) => map_store::scatter_chunk(band, cx, &chunk),
                Err(e) => {
                    warn!(
                        "admin get_map_bulk decode failed for chunk {}:{}: {}",
                        cx, cy, e
                    );
                    return internal_error("decode_error", "Failed to decode map chunk");
                }
            }
        }
    }

    let body = match bincode::encode_to_vec(&tiles, bincode::config::standard()) {
        Ok(b) => b,
        Err(e) => {
            warn!("admin get_map_bulk encode Vec<Map> failed: {}", e);
            return internal_error("encode_error", "Failed to encode map");
        }
    };

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    (StatusCode::OK, headers, body).into_response()
}

// ---------------------------------------------------------------------------
//  Single-tile GET
// ---------------------------------------------------------------------------

/// GET `/admin/world/map/{x}/{y}` — returns raw bincode `Map` bytes.
pub(crate) async fn get_map_tile(
    State(state): State<ApiState>,
    Path((x, y)): Path<(usize, usize)>,
) -> Response {
    if let Err(e) = map_store::validate_map_coords(x, y) {
        return map_error_response(e);
    }
    let (cx, cy, local) = map_store::chunk_location(x, y);
    let key = map_store::map_chunk_key(cx, cy);
    let mut con = state.con.clone();
    let bytes: Option<Vec<u8>> = match con.get(&key).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin get_map_tile GET {} failed: {}", key, e);
            return internal_error("valkey_error", "Failed to read tile");
        }
    };

    let Some(bytes) = bytes else {
        return not_seeded(cx, cy);
    };
    let bytes = match map_store::decode_map_chunk(&bytes) {
        Ok(chunk) => chunk[local].to_bytes(),
        Err(e) => {
            warn!("admin get_map_tile decode {} failed: {}", key, e);
            return internal_error("decode_error", "Failed to decode map chunk");
        }
    };

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    (StatusCode::OK, headers, bytes).into_response()
}

// ---------------------------------------------------------------------------
//  Single-tile PUT
// ---------------------------------------------------------------------------

/// PUT `/admin/world/map/{x}/{y}` — body is bincode [`MapPatch`].
///
/// The patch is appended to the server-side queue (`RPUSH game:map:patch_queue`)
/// and the version counter is incremented. The running server applies queued
/// patches between ticks, preserving dynamic fields (`ch`, `it`, `light`, …).
pub(crate) async fn put_map_tile(
    State(state): State<ApiState>,
    Path((x, y)): Path<(usize, usize)>,
    body: Bytes,
) -> Response {
    if let Err(e) = map_store::validate_map_coords(x, y) {
        return map_error_response(e);
    }

    let patch = match MapPatch::from_bytes(&body) {
        Ok(p) => p,
        Err(e) => return map_error_response(e),
    };

    if (patch.x as usize) != x || (patch.y as usize) != y {
        return bad_request(
            "coord_mismatch",
            format!(
                "Patch coordinates ({}, {}) do not match URL ({}, {})",
                patch.x, patch.y, x, y
            ),
        );
    }

    // Re-encode to canonical form before queuing so the server consumer sees
    // a fully-validated payload.
    let canonical = match patch.to_bytes() {
        Ok(b) => b,
        Err(e) => return map_error_response(e),
    };

    let mut con = state.con.clone();

    let queued: u64 = match con.rpush::<_, _, u64>(MAP_PATCH_QUEUE_KEY, canonical).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin put_map_tile RPUSH failed: {}", e);
            return internal_error("valkey_error", "Failed to enqueue map patch");
        }
    };

    let version: u64 = match con.incr(MAP_VERSION_KEY, 1_i64).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin put_map_tile INCR {} failed: {}", MAP_VERSION_KEY, e);
            return internal_error("valkey_error", "Failed to bump version");
        }
    };

    info!(
        "admin queued map patch ({},{}) (version {}, queue depth {})",
        x, y, version, queued
    );
    Json(PutMapTileResponse { version, queued }).into_response()
}

// ---------------------------------------------------------------------------
//  Version
// ---------------------------------------------------------------------------

/// GET `/admin/world/map/version`.
pub(crate) async fn get_map_version(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    let version = match read_version(&mut con, MAP_VERSION_KEY, "map").await {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    Json(MapVersionResponse { version }).into_response()
}

// ---------------------------------------------------------------------------
//  Reload coordination
// ---------------------------------------------------------------------------

/// POST `/admin/world/map/reload`.
///
/// Enqueues a map-patch reload request on `game:admin:reload_queue`; the
/// server's admin watcher flushes every queued [`MapPatch`] into the in-memory
/// map and writes an `applied:{ts}` status entry under
/// [`map_store::map_patch_status_key`].
pub(crate) async fn request_map_reload(
    State(state): State<ApiState>,
    body: Option<Json<MapReloadRequest>>,
) -> Response {
    // Body is optional and currently unused; accept either an empty body or
    // an empty JSON object.
    let _ = body;

    let mut con = state.con.clone();
    let request_id = match enqueue_reload(&mut con, AdminReloadKind::MapPatches, "map").await {
        Ok(id) => id,
        Err(resp) => return *resp,
    };

    info!("admin enqueued map reload request {}", request_id);
    (StatusCode::ACCEPTED, Json(MapReloadResponse { request_id })).into_response()
}

/// Query for [`get_map_reload_status`].
#[derive(Debug, serde::Deserialize)]
pub(crate) struct MapReloadStatusQuery {
    request_id: String,
}

/// GET `/admin/world/map/reload/status?request_id=…`.
pub(crate) async fn get_map_reload_status(
    State(state): State<ApiState>,
    Query(q): Query<MapReloadStatusQuery>,
) -> Response {
    if q.request_id.is_empty() {
        return bad_request("missing_request_id", "Provide ?request_id=<id>");
    }

    let key = map_store::map_patch_status_key(&q.request_id);
    let mut con = state.con.clone();
    let status = match read_reload_status(&mut con, &key, "map_reload").await {
        Ok(status) => status,
        Err(resp) => return *resp,
    };

    Json(MapReloadStatusResponse {
        status,
        request_id: q.request_id,
    })
    .into_response()
}

// ---------------------------------------------------------------------------
//  Helpers
// ---------------------------------------------------------------------------

fn map_error_response(err: MapStoreError) -> Response {
    match err {
        MapStoreError::OutOfRange { x, y, max_x, max_y } => bad_request(
            "out_of_range",
            format!(
                "Map coordinates ({}, {}) out of range (max {}x{})",
                x, y, max_x, max_y
            ),
        ),
        MapStoreError::Decode(msg) => bad_request("decode_error", msg),
        MapStoreError::Encode(msg) => internal_error("encode_error", msg),
    }
}

/// Build the 404 returned when a map chunk has never been seeded.
///
/// # Arguments
///
/// * `cx` - Chunk column of the missing key.
/// * `cy` - Chunk row of the missing key.
///
/// # Returns
///
/// * A `404 not_seeded` JSON response.
fn not_seeded(cx: usize, cy: usize) -> Response {
    not_found(
        "not_seeded",
        format!(
            "Missing map chunk {}; the world snapshot has not been seeded into Valkey",
            map_store::map_chunk_key(cx, cy)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mag_core::constants::{SERVER_MAPX, SERVER_MAPY};

    #[test]
    fn map_error_out_of_range_is_400() {
        let resp = map_error_response(MapStoreError::OutOfRange {
            x: 9999,
            y: 0,
            max_x: SERVER_MAPX as usize,
            max_y: SERVER_MAPY as usize,
        });
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn map_error_decode_is_400() {
        let resp = map_error_response(MapStoreError::Decode("bad".into()));
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn map_error_encode_is_500() {
        let resp = map_error_response(MapStoreError::Encode("bad".into()));
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
