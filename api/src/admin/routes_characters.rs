//! Admin route handlers for live character-slot editing.
//!
//! `GET /admin/world/characters` and per-slot GET respond with raw bincode
//! (`application/octet-stream`); per-slot PUT accepts a bincode
//! [`CharacterPatch`] body. Listing and coordination endpoints use JSON.

use crate::ApiState;
use crate::admin::types::{
    PutWorldEntityResponse, WorldEntityListQuery, WorldEntityListResponse,
    WorldEntityReloadRequest, WorldEntityReloadResponse, WorldEntityReloadStatusResponse,
    WorldEntitySummary, WorldEntityVersionResponse,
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
use mag_core::character_store::{
    self, CHARACTER_PATCH_QUEUE_KEY, CHARACTER_SLOT_COUNT, CHARACTER_VERSION_KEY, CharacterPatch,
};
use mag_core::string_operations;
use mag_core::types::Character;
use redis::AsyncCommands;
use redis::pipe;

/// Maximum number of `GET` commands to pipeline in a single round-trip.
const PIPELINE_BATCH_SIZE: usize = 4096;

/// Default `limit` for the listing endpoint when the caller does not supply one.
const DEFAULT_LIST_LIMIT: usize = 256;

/// Hard cap on `limit` for the listing endpoint.
const MAX_LIST_LIMIT: usize = 4096;

// ---------------------------------------------------------------------------
//  Bulk character fetch
// ---------------------------------------------------------------------------

/// GET `/admin/world/characters` — returns bincode `Vec<Character>` in slot order.
pub(crate) async fn get_characters_bulk(State(state): State<ApiState>) -> Response {
    let total = CHARACTER_SLOT_COUNT;
    let mut con = state.con.clone();
    let mut chars: Vec<Character> = Vec::with_capacity(total);

    for batch_start in (0..total).step_by(PIPELINE_BATCH_SIZE) {
        let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(total);
        let mut pipeline = pipe();
        for idx in batch_start..batch_end {
            pipeline.cmd("GET").arg(character_store::character_key(idx));
        }

        let bytes_batch: Vec<Option<Vec<u8>>> =
            match pipeline.query_async::<Vec<Option<Vec<u8>>>>(&mut con).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("admin get_characters_bulk pipeline failed: {}", e);
                    return internal_error("valkey_error", "Failed to read characters");
                }
            };

        for (rel, bytes_opt) in bytes_batch.into_iter().enumerate() {
            let abs = batch_start + rel;
            match bytes_opt {
                Some(bytes) => match Character::from_bytes(&bytes) {
                    Some(ch) => chars.push(ch),
                    None => {
                        warn!("admin get_characters_bulk decode failed for slot {}", abs);
                        return internal_error("decode_error", "Failed to decode character");
                    }
                },
                None => {
                    return not_found(
                        "not_seeded",
                        format!(
                            "Missing character slot {}; the world snapshot has not been seeded into Valkey",
                            abs
                        ),
                    );
                }
            }
        }
    }

    let body = match bincode::encode_to_vec(&chars, bincode::config::standard()) {
        Ok(b) => b,
        Err(e) => {
            warn!(
                "admin get_characters_bulk encode Vec<Character> failed: {}",
                e
            );
            return internal_error("encode_error", "Failed to encode characters");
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
//  Listing
// ---------------------------------------------------------------------------

/// GET `/admin/world/characters/list?from=&limit=` — paginated JSON summaries.
pub(crate) async fn list_characters(
    State(state): State<ApiState>,
    Query(q): Query<WorldEntityListQuery>,
) -> Response {
    let total = CHARACTER_SLOT_COUNT;
    let from = q.from.unwrap_or(0);
    if from >= total {
        return bad_request(
            "out_of_range",
            format!("from={} exceeds total={}", from, total),
        );
    }
    let limit = q.limit.unwrap_or(DEFAULT_LIST_LIMIT).min(MAX_LIST_LIMIT);
    let end = (from + limit).min(total);
    let count = end - from;

    let mut con = state.con.clone();
    let mut summaries: Vec<WorldEntitySummary> = Vec::with_capacity(count);

    for batch_start in (from..end).step_by(PIPELINE_BATCH_SIZE) {
        let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(end);
        let mut pipeline = pipe();
        for idx in batch_start..batch_end {
            pipeline.cmd("GET").arg(character_store::character_key(idx));
        }

        let bytes_batch: Vec<Option<Vec<u8>>> =
            match pipeline.query_async::<Vec<Option<Vec<u8>>>>(&mut con).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("admin list_characters pipeline failed: {}", e);
                    return internal_error("valkey_error", "Failed to read characters");
                }
            };

        for (rel, bytes_opt) in bytes_batch.into_iter().enumerate() {
            let abs = batch_start + rel;
            match bytes_opt {
                Some(bytes) => match Character::from_bytes(&bytes) {
                    Some(ch) => summaries.push(character_summary(abs, &ch)),
                    None => {
                        warn!("admin list_characters decode failed for slot {}", abs);
                        return internal_error("decode_error", "Failed to decode character");
                    }
                },
                None => {
                    return not_found("not_seeded", format!("Missing character slot {}", abs));
                }
            }
        }
    }

    Json(WorldEntityListResponse {
        total,
        from,
        count,
        items: summaries,
    })
    .into_response()
}

fn character_summary(id: usize, ch: &Character) -> WorldEntitySummary {
    WorldEntitySummary {
        id,
        used: ch.used != 0,
        name: string_operations::c_string_to_str(&ch.name).to_owned(),
        reference: string_operations::c_string_to_str(&ch.reference).to_owned(),
    }
}

// ---------------------------------------------------------------------------
//  Single-slot GET
// ---------------------------------------------------------------------------

/// GET `/admin/world/characters/{id}` — returns raw bincode `Character` bytes.
pub(crate) async fn get_character(
    State(state): State<ApiState>,
    Path(id): Path<usize>,
) -> Response {
    if let Err(e) = character_store::validate_character_index(id) {
        return character_error_response(e);
    }
    let key = character_store::character_key(id);
    let mut con = state.con.clone();
    let bytes: Option<Vec<u8>> = match con.get(&key).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin get_character GET {} failed: {}", key, e);
            return internal_error("valkey_error", "Failed to read character");
        }
    };

    let bytes = match bytes {
        Some(b) => b,
        None => {
            return not_found(
                "not_found",
                format!("Character slot {} has no stored bytes", id),
            );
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
//  Single-slot PUT
// ---------------------------------------------------------------------------

/// PUT `/admin/world/characters/{id}` — body is bincode [`CharacterPatch`].
pub(crate) async fn put_character(
    State(state): State<ApiState>,
    Path(id): Path<usize>,
    body: Bytes,
) -> Response {
    if let Err(e) = character_store::validate_character_index(id) {
        return character_error_response(e);
    }

    let patch = match CharacterPatch::from_bytes(&body) {
        Ok(p) => p,
        Err(e) => return character_error_response(e),
    };

    if patch.id as usize != id {
        return character_error_response(character_store::CharacterStoreError::Mismatch {
            expected: id,
            actual: patch.id as usize,
        });
    }

    let canonical = match patch.to_bytes() {
        Ok(b) => b,
        Err(e) => return character_error_response(e),
    };

    let mut con = state.con.clone();

    let queued: u64 = match con
        .rpush::<_, _, u64>(CHARACTER_PATCH_QUEUE_KEY, canonical)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            warn!("admin put_character RPUSH failed: {}", e);
            return internal_error("valkey_error", "Failed to enqueue character patch");
        }
    };

    let version: u64 = match con.incr(CHARACTER_VERSION_KEY, 1_i64).await {
        Ok(v) => v,
        Err(e) => {
            warn!(
                "admin put_character INCR {} failed: {}",
                CHARACTER_VERSION_KEY, e
            );
            return internal_error("valkey_error", "Failed to bump version");
        }
    };

    info!(
        "admin queued character patch {} (version {}, queue depth {})",
        id, version, queued
    );
    Json(PutWorldEntityResponse { version, queued }).into_response()
}

// ---------------------------------------------------------------------------
//  Version
// ---------------------------------------------------------------------------

/// GET `/admin/world/characters/version`.
pub(crate) async fn get_characters_version(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    let version = match read_version(&mut con, CHARACTER_VERSION_KEY, "characters").await {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    Json(WorldEntityVersionResponse { version }).into_response()
}

// ---------------------------------------------------------------------------
//  Reload coordination
// ---------------------------------------------------------------------------

/// POST `/admin/world/characters/reload`.
pub(crate) async fn request_characters_reload(
    State(state): State<ApiState>,
    body: Option<Json<WorldEntityReloadRequest>>,
) -> Response {
    let _ = body;

    let mut con = state.con.clone();
    let request_id =
        match enqueue_reload(&mut con, AdminReloadKind::CharacterPatches, "characters").await {
            Ok(id) => id,
            Err(resp) => return *resp,
        };

    info!("admin enqueued characters reload request {}", request_id);
    (
        StatusCode::ACCEPTED,
        Json(WorldEntityReloadResponse { request_id }),
    )
        .into_response()
}

/// Query for [`get_characters_reload_status`].
#[derive(Debug, serde::Deserialize)]
pub(crate) struct ReloadStatusQuery {
    request_id: String,
}

/// GET `/admin/world/characters/reload/status?request_id=…`.
pub(crate) async fn get_characters_reload_status(
    State(state): State<ApiState>,
    Query(q): Query<ReloadStatusQuery>,
) -> Response {
    if q.request_id.is_empty() {
        return bad_request("missing_request_id", "Provide ?request_id=<id>");
    }

    let key = character_store::character_patch_status_key(&q.request_id);
    let mut con = state.con.clone();
    let status = match read_reload_status(&mut con, &key, "characters_reload").await {
        Ok(status) => status,
        Err(resp) => return *resp,
    };

    Json(WorldEntityReloadStatusResponse {
        status,
        request_id: q.request_id,
    })
    .into_response()
}

// ---------------------------------------------------------------------------
//  Helpers
// ---------------------------------------------------------------------------

fn character_error_response(err: character_store::CharacterStoreError) -> Response {
    use character_store::CharacterStoreError;
    match err {
        CharacterStoreError::OutOfRange { index, slot_count } => bad_request(
            "out_of_range",
            format!(
                "Character slot {} out of range (slot_count {})",
                index, slot_count
            ),
        ),
        CharacterStoreError::Mismatch { expected, actual } => bad_request(
            "id_mismatch",
            format!("Patch id {} does not match URL slot {}", actual, expected),
        ),
        CharacterStoreError::Decode(msg) => bad_request("decode_error", msg),
        CharacterStoreError::Encode(msg) => internal_error("encode_error", msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_error_out_of_range_is_400() {
        let resp = character_error_response(character_store::CharacterStoreError::OutOfRange {
            index: 999_999,
            slot_count: CHARACTER_SLOT_COUNT,
        });
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn character_error_mismatch_is_400() {
        let resp = character_error_response(character_store::CharacterStoreError::Mismatch {
            expected: 1usize,
            actual: 2usize,
        });
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn character_error_decode_is_400() {
        let resp =
            character_error_response(character_store::CharacterStoreError::Decode("bad".into()));
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn character_error_encode_is_500() {
        let resp =
            character_error_response(character_store::CharacterStoreError::Encode("oops".into()));
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
