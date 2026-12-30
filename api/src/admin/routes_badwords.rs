//! Admin route handlers for badwords text-data CRUD.
//!
//! Badwords are stored as a single bincode-encoded `Vec<String>` under
//! `game:badwords`. These endpoints expose JSON so operator scripts can list,
//! add, replace, remove, and refresh the running server's cached copy without
//! speaking bincode directly.

use crate::ApiState;
use crate::admin::types::{
    BadwordEntryResponse, BadwordsListResponse, BadwordsMutationRequest, BadwordsMutationResponse,
    ErrorResponse, TextReloadRequest, TextReloadResponse, TextReloadStatusResponse,
};
use crate::admin::valkey_helpers::{
    ResponseResult, acquire_lock, bad_request, conflict, enqueue_reload, internal_error,
    read_reload_status, read_version, release_lock,
};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use mag_core::admin_store::AdminReloadKind;
use mag_core::text_store::{
    BADWORDS_KEY, BADWORDS_VERSION_KEY, TextStoreError, decode_badwords, encode_badwords,
    normalize_badword, normalize_badwords, text_reload_status_key,
};
use redis::AsyncCommands;

/// Key used to serialize whole-list badwords mutations.
const BADWORDS_LOCK_KEY: &str = "admin:text:badwords:lock";

/// Milliseconds before a stale badwords mutation lock expires.
const BADWORDS_LOCK_TTL_MS: u64 = 5_000;

/// Query for `GET /admin/text/badwords/entry`.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct BadwordEntryQuery {
    word: String,
}

/// Query for `GET /admin/text/reload/status`.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct TextReloadStatusQuery {
    request_id: String,
}

#[derive(Debug, Clone, Copy)]
enum MutationKind {
    Add,
    Replace,
    Remove,
}

/// GET `/admin/text/badwords`.
pub(crate) async fn get_badwords(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    let words = match load_badwords(&mut con).await {
        Ok(words) => words,
        Err(resp) => return *resp,
    };
    let version = match load_badwords_version(&mut con).await {
        Ok(version) => version,
        Err(resp) => return *resp,
    };

    Json(BadwordsListResponse {
        count: words.len(),
        words,
        version,
    })
    .into_response()
}

/// GET `/admin/text/badwords/entry?word=...`.
pub(crate) async fn get_badword_entry(
    State(state): State<ApiState>,
    Query(q): Query<BadwordEntryQuery>,
) -> Response {
    let word = match normalize_badword(&q.word) {
        Ok(word) => word,
        Err(err) => return text_error_response(err),
    };

    let mut con = state.con.clone();
    let words = match load_badwords(&mut con).await {
        Ok(words) => words,
        Err(resp) => return *resp,
    };

    Json(BadwordEntryResponse {
        exists: words.iter().any(|entry| entry == &word),
        word,
    })
    .into_response()
}

/// POST `/admin/text/badwords`.
pub(crate) async fn add_badwords(
    State(state): State<ApiState>,
    Json(req): Json<BadwordsMutationRequest>,
) -> Response {
    if req.words.is_empty() {
        return bad_request("missing_words", "Provide at least one word to add");
    }
    mutate_badwords(state, MutationKind::Add, req.words).await
}

/// PUT `/admin/text/badwords`.
pub(crate) async fn replace_badwords(
    State(state): State<ApiState>,
    Json(req): Json<BadwordsMutationRequest>,
) -> Response {
    mutate_badwords(state, MutationKind::Replace, req.words).await
}

/// DELETE `/admin/text/badwords`.
pub(crate) async fn remove_badwords(
    State(state): State<ApiState>,
    Json(req): Json<BadwordsMutationRequest>,
) -> Response {
    if req.words.is_empty() {
        return bad_request("missing_words", "Provide at least one word to remove");
    }
    mutate_badwords(state, MutationKind::Remove, req.words).await
}

/// POST `/admin/text/reload`.
pub(crate) async fn request_text_reload(
    State(state): State<ApiState>,
    Json(req): Json<TextReloadRequest>,
) -> Response {
    if req.kinds.is_empty() {
        return bad_request(
            "missing_kinds",
            "Provide at least one kind in `kinds` (\"badwords\")",
        );
    }
    for kind in &req.kinds {
        if kind != "badwords" {
            return bad_request(
                "unknown_kind",
                format!("unknown text reload kind \"{}\"", kind),
            );
        }
    }

    let mut con = state.con.clone();
    let request_id = match enqueue_reload(&mut con, AdminReloadKind::BadWords, "text").await {
        Ok(id) => id,
        Err(resp) => return *resp,
    };

    info!(
        "admin enqueued text reload request {} kinds={:?}",
        request_id, req.kinds
    );
    (
        StatusCode::ACCEPTED,
        Json(TextReloadResponse {
            request_id,
            kinds: req.kinds,
        }),
    )
        .into_response()
}

/// GET `/admin/text/reload/status?request_id=...`.
pub(crate) async fn get_text_reload_status(
    State(state): State<ApiState>,
    Query(q): Query<TextReloadStatusQuery>,
) -> Response {
    if q.request_id.is_empty() {
        return bad_request("missing_request_id", "Provide ?request_id=<id>");
    }

    let key = text_reload_status_key(&q.request_id);
    let mut con = state.con.clone();
    let status = match read_reload_status(&mut con, &key, "text_reload").await {
        Ok(status) => status,
        Err(resp) => return *resp,
    };

    Json(TextReloadStatusResponse {
        status,
        request_id: q.request_id,
    })
    .into_response()
}

async fn mutate_badwords(state: ApiState, kind: MutationKind, raw_words: Vec<String>) -> Response {
    let requested = match normalize_badwords(&raw_words) {
        Ok(words) => words,
        Err(err) => return text_error_response(err),
    };

    let mut con = state.con.clone();
    let lock_token = match acquire_lock(
        &mut con,
        BADWORDS_LOCK_KEY,
        BADWORDS_LOCK_TTL_MS,
        "badwords",
    )
    .await
    {
        Ok(Some(token)) => token,
        Ok(None) => return conflict("busy", "Another badwords mutation is already in progress"),
        Err(resp) => return *resp,
    };

    let result = apply_badwords_mutation(&mut con, kind, requested).await;
    release_lock(&mut con, BADWORDS_LOCK_KEY, &lock_token).await;

    match result {
        Ok(response) => Json(response).into_response(),
        Err(resp) => *resp,
    }
}

async fn apply_badwords_mutation(
    con: &mut redis::aio::ConnectionManager,
    kind: MutationKind,
    requested: Vec<String>,
) -> ResponseResult<BadwordsMutationResponse> {
    let current = load_badwords(con).await?;
    let mut next = current.clone();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut unchanged = Vec::new();

    match kind {
        MutationKind::Add => {
            for word in requested {
                if next.iter().any(|entry| entry == &word) {
                    unchanged.push(word);
                } else {
                    next.push(word.clone());
                    added.push(word);
                }
            }
        }
        MutationKind::Replace => {
            next = requested;
            for word in &next {
                if current.iter().any(|entry| entry == word) {
                    unchanged.push(word.clone());
                } else {
                    added.push(word.clone());
                }
            }
            for word in &current {
                if !next.iter().any(|entry| entry == word) {
                    removed.push(word.clone());
                }
            }
        }
        MutationKind::Remove => {
            for word in requested {
                if current.iter().any(|entry| entry == &word) {
                    removed.push(word);
                } else {
                    unchanged.push(word);
                }
            }
            next.retain(|entry| !removed.iter().any(|word| word == entry));
        }
    }

    let changed = next != current;
    let version = if changed {
        let bytes = match encode_badwords(&next) {
            Ok(bytes) => bytes,
            Err(err) => return Err(Box::new(text_error_response(err))),
        };
        if let Err(err) = con.set::<_, _, ()>(BADWORDS_KEY, bytes).await {
            warn!("admin badwords SET {} failed: {}", BADWORDS_KEY, err);
            return Err(Box::new(internal_error(
                "valkey_error",
                "Failed to write badwords",
            )));
        }
        match con.incr(BADWORDS_VERSION_KEY, 1_i64).await {
            Ok(version) => version,
            Err(err) => {
                warn!(
                    "admin badwords INCR {} failed: {}",
                    BADWORDS_VERSION_KEY, err
                );
                return Err(Box::new(internal_error(
                    "valkey_error",
                    "Failed to bump version",
                )));
            }
        }
    } else {
        load_badwords_version(con).await?
    };

    info!(
        "admin mutated badwords kind={:?} changed={} version={}",
        kind, changed, version
    );

    Ok(BadwordsMutationResponse {
        count: next.len(),
        words: next,
        version,
        added,
        removed,
        unchanged,
    })
}

async fn load_badwords(con: &mut redis::aio::ConnectionManager) -> ResponseResult<Vec<String>> {
    let bytes: Option<Vec<u8>> = match con.get(BADWORDS_KEY).await {
        Ok(value) => value,
        Err(err) => {
            warn!("admin badwords GET {} failed: {}", BADWORDS_KEY, err);
            return Err(Box::new(internal_error(
                "valkey_error",
                "Failed to read badwords",
            )));
        }
    };

    let Some(bytes) = bytes else {
        return Err(Box::new(
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse::new(
                    "not_seeded",
                    "Missing game:badwords; seed the world snapshot into Valkey first",
                )),
            )
                .into_response(),
        ));
    };

    decode_badwords(&bytes).map_err(|error| Box::new(text_error_response(error)))
}

async fn load_badwords_version(con: &mut redis::aio::ConnectionManager) -> ResponseResult<u64> {
    read_version(con, BADWORDS_VERSION_KEY, "badwords").await
}

fn text_error_response(err: TextStoreError) -> Response {
    match err {
        TextStoreError::Encode(msg) => internal_error("encode_error", msg),
        TextStoreError::Decode(msg) => internal_error("decode_error", msg),
        other => bad_request("invalid_badword", other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_error_validation_is_400() {
        let resp = text_error_response(TextStoreError::EmptyEntry);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn text_error_decode_is_500() {
        let resp = text_error_response(TextStoreError::Decode("bad".into()));
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
