//! Admin route handlers for live item-slot editing.
//!
//! `GET /admin/world/items` and per-slot GET respond with raw bincode
//! (`application/octet-stream`); per-slot PUT accepts a bincode
//! [`ItemPatch`] body. Listing and coordination endpoints use JSON.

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
use mag_core::item_store::{
    self, ITEM_PATCH_QUEUE_KEY, ITEM_SLOT_COUNT, ITEM_VERSION_KEY, ItemPatch, ItemStoreError,
};
use mag_core::string_operations;
use mag_core::types::Item;
use redis::AsyncCommands;
use redis::pipe;

/// Maximum number of `GET` commands to pipeline in a single round-trip.
const PIPELINE_BATCH_SIZE: usize = 4096;

/// Default `limit` for the listing endpoint when the caller does not supply one.
const DEFAULT_LIST_LIMIT: usize = 256;

/// Hard cap on `limit` for the listing endpoint.
const MAX_LIST_LIMIT: usize = 4096;

// ---------------------------------------------------------------------------
//  Bulk item fetch
// ---------------------------------------------------------------------------

/// GET `/admin/world/items` — returns bincode `Vec<Item>` in slot order.
pub(crate) async fn get_items_bulk(State(state): State<ApiState>) -> Response {
    let total = ITEM_SLOT_COUNT;
    let mut con = state.con.clone();
    let mut items: Vec<Item> = Vec::with_capacity(total);

    for batch_start in (0..total).step_by(PIPELINE_BATCH_SIZE) {
        let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(total);
        let mut pipeline = pipe();
        for idx in batch_start..batch_end {
            pipeline.cmd("GET").arg(item_store::item_key(idx));
        }

        let bytes_batch: Vec<Option<Vec<u8>>> =
            match pipeline.query_async::<Vec<Option<Vec<u8>>>>(&mut con).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("admin get_items_bulk pipeline failed: {}", e);
                    return internal_error("valkey_error", "Failed to read items");
                }
            };

        for (rel, bytes_opt) in bytes_batch.into_iter().enumerate() {
            let abs = batch_start + rel;
            match bytes_opt {
                Some(bytes) => match Item::from_bytes(&bytes) {
                    Some(item) => items.push(item),
                    None => {
                        warn!("admin get_items_bulk decode failed for slot {}", abs);
                        return internal_error("decode_error", "Failed to decode item");
                    }
                },
                None => {
                    return not_found(
                        "not_seeded",
                        format!(
                            "Missing item slot {}; the world snapshot has not been seeded into Valkey",
                            abs
                        ),
                    );
                }
            }
        }
    }

    let body = match bincode::encode_to_vec(&items, bincode::config::standard()) {
        Ok(b) => b,
        Err(e) => {
            warn!("admin get_items_bulk encode Vec<Item> failed: {}", e);
            return internal_error("encode_error", "Failed to encode items");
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

/// GET `/admin/world/items/list?from=&limit=` — paginated JSON summaries.
pub(crate) async fn list_items(
    State(state): State<ApiState>,
    Query(q): Query<WorldEntityListQuery>,
) -> Response {
    let total = ITEM_SLOT_COUNT;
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
            pipeline.cmd("GET").arg(item_store::item_key(idx));
        }

        let bytes_batch: Vec<Option<Vec<u8>>> =
            match pipeline.query_async::<Vec<Option<Vec<u8>>>>(&mut con).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("admin list_items pipeline failed: {}", e);
                    return internal_error("valkey_error", "Failed to read items");
                }
            };

        for (rel, bytes_opt) in bytes_batch.into_iter().enumerate() {
            let abs = batch_start + rel;
            match bytes_opt {
                Some(bytes) => match Item::from_bytes(&bytes) {
                    Some(item) => summaries.push(item_summary(abs, &item)),
                    None => {
                        warn!("admin list_items decode failed for slot {}", abs);
                        return internal_error("decode_error", "Failed to decode item");
                    }
                },
                None => {
                    return not_found("not_seeded", format!("Missing item slot {}", abs));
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

fn item_summary(id: usize, item: &Item) -> WorldEntitySummary {
    WorldEntitySummary {
        id,
        used: item.used != 0,
        name: string_operations::c_string_to_str(&item.name).to_owned(),
        reference: string_operations::c_string_to_str(&item.reference).to_owned(),
    }
}

// ---------------------------------------------------------------------------
//  Single-slot GET
// ---------------------------------------------------------------------------

/// GET `/admin/world/items/{id}` — returns raw bincode `Item` bytes.
pub(crate) async fn get_item(State(state): State<ApiState>, Path(id): Path<usize>) -> Response {
    if let Err(e) = item_store::validate_item_index(id) {
        return item_error_response(e);
    }
    let key = item_store::item_key(id);
    let mut con = state.con.clone();
    let bytes: Option<Vec<u8>> = match con.get(&key).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin get_item GET {} failed: {}", key, e);
            return internal_error("valkey_error", "Failed to read item");
        }
    };

    let bytes = match bytes {
        Some(b) => b,
        None => {
            return not_found("not_found", format!("Item slot {} has no stored bytes", id));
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

/// PUT `/admin/world/items/{id}` — body is bincode [`ItemPatch`].
pub(crate) async fn put_item(
    State(state): State<ApiState>,
    Path(id): Path<usize>,
    body: Bytes,
) -> Response {
    if let Err(e) = item_store::validate_item_index(id) {
        return item_error_response(e);
    }

    let patch = match ItemPatch::from_bytes(&body) {
        Ok(p) => p,
        Err(e) => return item_error_response(e),
    };

    if patch.id as usize != id {
        return item_error_response(ItemStoreError::Mismatch {
            expected: id,
            actual: patch.id as usize,
        });
    }

    let canonical = match patch.to_bytes() {
        Ok(b) => b,
        Err(e) => return item_error_response(e),
    };

    let mut con = state.con.clone();

    let queued: u64 = match con
        .rpush::<_, _, u64>(ITEM_PATCH_QUEUE_KEY, canonical)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            warn!("admin put_item RPUSH failed: {}", e);
            return internal_error("valkey_error", "Failed to enqueue item patch");
        }
    };

    let version: u64 = match con.incr(ITEM_VERSION_KEY, 1_i64).await {
        Ok(v) => v,
        Err(e) => {
            warn!("admin put_item INCR {} failed: {}", ITEM_VERSION_KEY, e);
            return internal_error("valkey_error", "Failed to bump version");
        }
    };

    info!(
        "admin queued item patch {} (version {}, queue depth {})",
        id, version, queued
    );
    Json(PutWorldEntityResponse { version, queued }).into_response()
}

// ---------------------------------------------------------------------------
//  Version
// ---------------------------------------------------------------------------

/// GET `/admin/world/items/version`.
pub(crate) async fn get_items_version(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    let version = match read_version(&mut con, ITEM_VERSION_KEY, "items").await {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    Json(WorldEntityVersionResponse { version }).into_response()
}

// ---------------------------------------------------------------------------
//  Reload coordination
// ---------------------------------------------------------------------------

/// POST `/admin/world/items/reload`.
pub(crate) async fn request_items_reload(
    State(state): State<ApiState>,
    body: Option<Json<WorldEntityReloadRequest>>,
) -> Response {
    let _ = body;

    let mut con = state.con.clone();
    let request_id = match enqueue_reload(&mut con, AdminReloadKind::ItemPatches, "items").await {
        Ok(id) => id,
        Err(resp) => return *resp,
    };

    info!("admin enqueued items reload request {}", request_id);
    (
        StatusCode::ACCEPTED,
        Json(WorldEntityReloadResponse { request_id }),
    )
        .into_response()
}

/// Query for [`get_items_reload_status`].
#[derive(Debug, serde::Deserialize)]
pub(crate) struct ReloadStatusQuery {
    request_id: String,
}

/// GET `/admin/world/items/reload/status?request_id=…`.
pub(crate) async fn get_items_reload_status(
    State(state): State<ApiState>,
    Query(q): Query<ReloadStatusQuery>,
) -> Response {
    if q.request_id.is_empty() {
        return bad_request("missing_request_id", "Provide ?request_id=<id>");
    }

    let key = item_store::item_patch_status_key(&q.request_id);
    let mut con = state.con.clone();
    let status = match read_reload_status(&mut con, &key, "items_reload").await {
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

fn item_error_response(err: ItemStoreError) -> Response {
    match err {
        ItemStoreError::OutOfRange { index, slot_count } => bad_request(
            "out_of_range",
            format!(
                "Item slot {} out of range (slot_count {})",
                index, slot_count
            ),
        ),
        ItemStoreError::Mismatch { expected, actual } => bad_request(
            "id_mismatch",
            format!("Patch id {} does not match URL slot {}", actual, expected),
        ),
        ItemStoreError::Decode(msg) => bad_request("decode_error", msg),
        ItemStoreError::Encode(msg) => internal_error("encode_error", msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_error_out_of_range_is_400() {
        let resp = item_error_response(ItemStoreError::OutOfRange {
            index: 999_999,
            slot_count: ITEM_SLOT_COUNT,
        });
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn item_error_mismatch_is_400() {
        let resp = item_error_response(ItemStoreError::Mismatch {
            expected: 1usize,
            actual: 2usize,
        });
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn item_error_decode_is_400() {
        let resp = item_error_response(ItemStoreError::Decode("bad".into()));
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn item_error_encode_is_500() {
        let resp = item_error_response(ItemStoreError::Encode("oops".into()));
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
