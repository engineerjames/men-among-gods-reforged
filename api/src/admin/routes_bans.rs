//! Admin route handlers for durable ban management.

use crate::ApiState;
use crate::admin::types::{
    BanCreateRequest, BanListResponse, BanMutationResponse, BanRecordResponse, BanTargetRequest,
    BanTargetResponse, CharacterSearchResponse, CharacterSearchResult,
};
use crate::admin::valkey_helpers::{
    ResponseResult, acquire_lock, bad_request, conflict, enqueue_action, generate_request_id,
    internal_error, not_found, now_secs, read_action_status, read_version, release_lock,
    validate_request_id,
};
use crate::pipelines;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use mag_core::ban_action_store::{
    BAN_ACTION_QUEUE_KEY, BAN_ACTION_STATUS_TTL_SECS, BanActionKind, BanActionRequest,
    BanActionStatusResponse, ban_action_status_key,
};
use mag_core::ban_store::{
    BAN_ACTIVE_INDEX_KEY, BAN_EXPIRED_RETENTION_SECS, BAN_MUTATION_LOCK_KEY,
    BAN_MUTATION_LOCK_TTL_MS, BAN_VERSION_KEY, BanRecord, BanTarget, parse_ipv4,
};
use redis::AsyncCommands;
use serde::Deserialize;
use std::sync::LazyLock;

/// Atomically deletes a ban record, removes it from the active index, and
/// increments the ban version counter only when a key was actually deleted.
static REMOVE_BAN_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"local removed = redis.call('DEL', KEYS[1])
          redis.call('SREM', KEYS[2], KEYS[1])
          if removed > 0 then
              return {removed, redis.call('INCR', KEYS[3])}
          end
          local ver = tonumber(redis.call('GET', KEYS[3]) or '0')
          return {0, ver}",
    )
});

/// Maximum number of ban keys fetched in a single `MGET` batch.
const BAN_MGET_BATCH_SIZE: usize = 1024;

/// Query parameters for listing bans.
#[derive(Debug, Deserialize)]
pub(crate) struct BanListQuery {
    /// Optional scope filter: `account`, `character`, or `ipv4`.
    scope: Option<String>,
    /// Include expired active-key records in the response.
    include_expired: Option<bool>,
}

/// Query parameters for live ban-action status.
#[derive(Debug, Deserialize)]
pub(crate) struct BanActionStatusQuery {
    /// Live action request id.
    request_id: String,
}

/// Query parameters for character-name search.
#[derive(Debug, Deserialize)]
pub(crate) struct CharacterSearchQuery {
    /// Name or partial name to search for.
    name: String,
    /// Maximum number of matches to return.
    limit: Option<usize>,
}

const DEFAULT_CHARACTER_SEARCH_LIMIT: usize = 20;
const MAX_CHARACTER_SEARCH_LIMIT: usize = 50;

/// GET `/admin/bans`.
pub(crate) async fn list_bans(
    State(state): State<ApiState>,
    Query(query): Query<BanListQuery>,
) -> Response {
    let mut con = state.con.clone();
    let records = match load_bans(&mut con).await {
        Ok(records) => records,
        Err(response) => return *response,
    };
    let version = match load_ban_version(&mut con).await {
        Ok(version) => version,
        Err(response) => return *response,
    };
    let now = now_secs();
    let scope = query
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let bans: Vec<BanRecordResponse> = records
        .into_iter()
        .filter(|record| query.include_expired.unwrap_or(false) || record.is_active_at(now))
        .filter(|record| {
            scope
                .map(|scope| scope == record.target.scope())
                .unwrap_or(true)
        })
        .map(|record| record_response(record, now))
        .collect();

    Json(BanListResponse {
        count: bans.len(),
        bans,
        version,
    })
    .into_response()
}

/// GET `/admin/bans/account/{account_id}`.
pub(crate) async fn get_account_ban(
    State(state): State<ApiState>,
    Path(account_id): Path<u64>,
) -> Response {
    get_ban(state, BanTarget::Account { account_id }).await
}

/// GET `/admin/bans/character/{character_id}`.
pub(crate) async fn get_character_ban(
    State(state): State<ApiState>,
    Path(character_id): Path<u64>,
) -> Response {
    get_ban(state, BanTarget::Character { character_id }).await
}

/// GET `/admin/bans/ip/{address}`.
pub(crate) async fn get_ipv4_ban(
    State(state): State<ApiState>,
    Path(address): Path<String>,
) -> Response {
    let address = match parse_ipv4(&address) {
        Ok(address) => address,
        Err(error) => return bad_request("invalid_ipv4", error.to_string()),
    };
    get_ban(state, BanTarget::Ipv4 { address }).await
}

/// POST `/admin/bans`.
pub(crate) async fn create_ban(
    State(state): State<ApiState>,
    Json(request): Json<BanCreateRequest>,
) -> Response {
    let mut con = state.con.clone();
    let target = match resolve_target(&mut con, request.target).await {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let now = now_secs();
    let expires_at = match resolve_expires_at(now, request.expires_at, request.duration_seconds) {
        Ok(expires_at) => expires_at,
        Err(response) => return *response,
    };
    let record = BanRecord {
        id: generate_request_id(),
        target: target.clone(),
        reason: request.reason.unwrap_or_default(),
        created_by: request.created_by.unwrap_or_else(|| "admin_api".to_owned()),
        created_at: now,
        expires_at,
        source: "admin_api".to_owned(),
    };

    let lock_token = match acquire_lock(
        &mut con,
        BAN_MUTATION_LOCK_KEY,
        BAN_MUTATION_LOCK_TTL_MS,
        "bans",
    )
    .await
    {
        Ok(Some(token)) => token,
        Ok(None) => return conflict("busy", "Another ban mutation is already in progress"),
        Err(response) => return *response,
    };

    let result = upsert_ban(&mut con, &record).await;
    release_lock(&mut con, BAN_MUTATION_LOCK_KEY, &lock_token).await;
    let version = match result {
        Ok(version) => version,
        Err(response) => return *response,
    };
    let live_request_id = enqueue_live_action(
        &mut con,
        BanActionKind::ApplyBan {
            target,
            kick_online: request.kick_online.unwrap_or(true),
        },
    )
    .await;

    info!("admin created ban {}", record.id);
    Json(BanMutationResponse {
        ban: Some(record_response(record, now)),
        changed: true,
        version,
        live_request_id,
    })
    .into_response()
}

/// DELETE `/admin/bans/account/{account_id}`.
pub(crate) async fn delete_account_ban(
    State(state): State<ApiState>,
    Path(account_id): Path<u64>,
) -> Response {
    delete_ban(state, BanTarget::Account { account_id }).await
}

/// DELETE `/admin/bans/character/{character_id}`.
pub(crate) async fn delete_character_ban(
    State(state): State<ApiState>,
    Path(character_id): Path<u64>,
) -> Response {
    delete_ban(state, BanTarget::Character { character_id }).await
}

/// DELETE `/admin/bans/ip/{address}`.
pub(crate) async fn delete_ipv4_ban(
    State(state): State<ApiState>,
    Path(address): Path<String>,
) -> Response {
    let address = match parse_ipv4(&address) {
        Ok(address) => address,
        Err(error) => return bad_request("invalid_ipv4", error.to_string()),
    };
    delete_ban(state, BanTarget::Ipv4 { address }).await
}

/// GET `/admin/bans/actions/status?request_id=...`.
pub(crate) async fn get_ban_action_status(
    State(state): State<ApiState>,
    Query(query): Query<BanActionStatusQuery>,
) -> Response {
    if let Err(resp) = validate_request_id(&query.request_id) {
        return *resp;
    }

    let key = ban_action_status_key(&query.request_id);
    let mut con = state.con.clone();
    let parsed = match read_action_status(&mut con, &key, "ban_action").await {
        Ok(parsed) => parsed,
        Err(resp) => return *resp,
    };

    Json(BanActionStatusResponse {
        request_id: query.request_id,
        action: parsed.action,
        status: parsed.status,
        message: parsed.message,
        updated_at: parsed.updated_at,
    })
    .into_response()
}

/// GET `/admin/bans/characters/search?name=...`.
pub(crate) async fn search_characters(
    State(state): State<ApiState>,
    Query(query): Query<CharacterSearchQuery>,
) -> Response {
    let name = query.name.trim();
    if name.is_empty() {
        return bad_request("missing_name", "Provide ?name=<character name>");
    }

    let limit = query
        .limit
        .unwrap_or(DEFAULT_CHARACTER_SEARCH_LIMIT)
        .min(MAX_CHARACTER_SEARCH_LIMIT);
    let mut con = state.bulk_con.clone();
    let matches = match pipelines::search_characters_by_name_scan(&mut con, name, limit).await {
        Ok(matches) => matches,
        Err(error) => {
            warn!("admin character search failed: {}", error);
            return internal_error("valkey_error", "Failed to search characters");
        }
    };

    let characters: Vec<CharacterSearchResult> = matches
        .into_iter()
        .map(|value| CharacterSearchResult {
            id: value.id,
            name: value.name,
            account_id: value.account_id,
            account_username: value.account_username,
            server_id: value.server_id,
        })
        .collect();

    Json(CharacterSearchResponse {
        query: name.to_owned(),
        count: characters.len(),
        characters,
    })
    .into_response()
}

/// Return whether an account has an active ban.
pub(crate) async fn account_is_banned(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
) -> Result<bool, String> {
    target_is_banned(con, &BanTarget::Account { account_id }).await
}

async fn get_ban(state: ApiState, target: BanTarget) -> Response {
    let mut con = state.con.clone();
    match load_ban(&mut con, &target).await {
        Ok(Some(record)) => Json(record_response(record, now_secs())).into_response(),
        Ok(None) => not_found("not_found", "No active ban for target"),
        Err(response) => *response,
    }
}

async fn delete_ban(state: ApiState, target: BanTarget) -> Response {
    let mut con = state.con.clone();
    let lock_token = match acquire_lock(
        &mut con,
        BAN_MUTATION_LOCK_KEY,
        BAN_MUTATION_LOCK_TTL_MS,
        "bans",
    )
    .await
    {
        Ok(Some(token)) => token,
        Ok(None) => return conflict("busy", "Another ban mutation is already in progress"),
        Err(response) => return *response,
    };

    let result = remove_ban(&mut con, &target).await;
    release_lock(&mut con, BAN_MUTATION_LOCK_KEY, &lock_token).await;
    let (removed, changed, version) = match result {
        Ok(value) => value,
        Err(response) => return *response,
    };
    let live_request_id = enqueue_live_action(
        &mut con,
        BanActionKind::RemoveBan {
            target: target.clone(),
        },
    )
    .await;
    let ban = removed.map(|record| record_response(record, now_secs()));

    Json(BanMutationResponse {
        changed,
        ban,
        version,
        live_request_id,
    })
    .into_response()
}

async fn resolve_target(
    con: &mut redis::aio::ConnectionManager,
    request: BanTargetRequest,
) -> ResponseResult<BanTarget> {
    match request {
        BanTargetRequest::Account {
            account_id,
            username,
        } => {
            if let Some(account_id) = account_id {
                return Ok(BanTarget::Account { account_id });
            }
            let Some(username) = username.map(|value| value.trim().to_ascii_lowercase()) else {
                return Err(Box::new(bad_request(
                    "missing_account_target",
                    "Provide account_id or username",
                )));
            };
            match pipelines::get_account_id_by_username(con, &username).await {
                Ok(Some(account_id)) => Ok(BanTarget::Account { account_id }),
                Ok(None) => Err(Box::new(not_found(
                    "account_not_found",
                    "Account username not found",
                ))),
                Err(error) => {
                    warn!("admin ban account lookup failed: {}", error);
                    Err(Box::new(internal_error(
                        "valkey_error",
                        "Failed to resolve account",
                    )))
                }
            }
        }
        BanTargetRequest::Character { character_id } => Ok(BanTarget::Character { character_id }),
        BanTargetRequest::Ipv4 { address } => parse_ipv4(&address)
            .map(|address| BanTarget::Ipv4 { address })
            .map_err(|error| Box::new(bad_request("invalid_ipv4", error.to_string()))),
    }
}

fn resolve_expires_at(
    now: u64,
    expires_at: Option<u64>,
    duration_seconds: Option<u64>,
) -> ResponseResult<Option<u64>> {
    match (expires_at, duration_seconds) {
        (Some(_), Some(_)) => Err(Box::new(bad_request(
            "conflicting_expiration",
            "Provide expires_at or duration_seconds, not both",
        ))),
        (Some(value), None) if value <= now => Err(Box::new(bad_request(
            "expired_ban",
            "expires_at must be in the future",
        ))),
        (Some(value), None) => Ok(Some(value)),
        (None, Some(0)) => Err(Box::new(bad_request(
            "invalid_duration",
            "duration_seconds must be greater than zero",
        ))),
        (None, Some(value)) => Ok(Some(now.saturating_add(value))),
        (None, None) => Ok(None),
    }
}

async fn load_bans(con: &mut redis::aio::ConnectionManager) -> ResponseResult<Vec<BanRecord>> {
    let keys: Vec<String> = con.smembers(BAN_ACTIVE_INDEX_KEY).await.map_err(|error| {
        warn!("admin bans SMEMBERS failed: {}", error);
        Box::new(internal_error("valkey_error", "Failed to read bans"))
    })?;
    if keys.is_empty() {
        return Ok(Vec::new());
    }

    let mut records = Vec::with_capacity(keys.len());
    let mut stale_keys: Vec<&String> = Vec::new();

    for key_batch in keys.chunks(BAN_MGET_BATCH_SIZE) {
        let entries: Vec<Option<Vec<u8>>> = redis::cmd("MGET")
            .arg(key_batch)
            .query_async(con)
            .await
            .map_err(|error| {
                warn!("admin bans MGET failed: {}", error);
                Box::new(internal_error("valkey_error", "Failed to read bans"))
            })?;

        for (key, bytes_opt) in key_batch.iter().zip(entries) {
            let Some(bytes) = bytes_opt else {
                stale_keys.push(key);
                continue;
            };
            match BanRecord::from_bytes(&bytes) {
                Ok(record) => records.push(record),
                Err(error) => warn!("admin bans decode {} failed: {}", key, error),
            }
        }
    }

    if !stale_keys.is_empty() {
        let _: Result<i64, _> = redis::cmd("SREM")
            .arg(BAN_ACTIVE_INDEX_KEY)
            .arg(&stale_keys)
            .query_async(con)
            .await;
    }

    records.sort_by(|left, right| {
        left.target
            .scope()
            .cmp(right.target.scope())
            .then(left.target.value().cmp(&right.target.value()))
    });
    Ok(records)
}

async fn load_ban_raw(
    con: &mut redis::aio::ConnectionManager,
    target: &BanTarget,
) -> ResponseResult<Option<BanRecord>> {
    let key = target.active_key();
    let bytes: Option<Vec<u8>> = con.get(&key).await.map_err(|error| {
        warn!("admin bans GET {} failed: {}", key, error);
        Box::new(internal_error("valkey_error", "Failed to read ban"))
    })?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let record = BanRecord::from_bytes(&bytes)
        .map_err(|error| Box::new(internal_error("decode_error", error.to_string())))?;
    Ok(Some(record))
}

async fn load_ban(
    con: &mut redis::aio::ConnectionManager,
    target: &BanTarget,
) -> ResponseResult<Option<BanRecord>> {
    let Some(record) = load_ban_raw(con, target).await? else {
        return Ok(None);
    };
    if record.is_active_at(now_secs()) {
        Ok(Some(record))
    } else {
        Ok(None)
    }
}

async fn target_is_banned(
    con: &mut redis::aio::ConnectionManager,
    target: &BanTarget,
) -> Result<bool, String> {
    let key = target.active_key();
    let bytes: Option<Vec<u8>> = con
        .get(&key)
        .await
        .map_err(|error| format!("failed to read ban {}: {}", key, error))?;
    let Some(bytes) = bytes else {
        return Ok(false);
    };
    let record = BanRecord::from_bytes(&bytes).map_err(|error| error.to_string())?;
    Ok(record.is_active_at(now_secs()))
}

async fn upsert_ban(
    con: &mut redis::aio::ConnectionManager,
    record: &BanRecord,
) -> ResponseResult<u64> {
    let key = record.target.active_key();
    let bytes = record
        .to_bytes()
        .map_err(|error| Box::new(internal_error("encode_error", error.to_string())))?;
    let mut pipe = redis::pipe();
    pipe.atomic();
    if let Some(expires_at) = record.expires_at {
        let prune_at = expires_at.saturating_add(BAN_EXPIRED_RETENTION_SECS);
        pipe.cmd("SET")
            .arg(&key)
            .arg(bytes)
            .arg("EXAT")
            .arg(prune_at)
            .ignore();
    } else {
        pipe.set(&key, bytes).ignore();
    }
    let (version,): (u64,) = pipe
        .sadd(BAN_ACTIVE_INDEX_KEY, &key)
        .ignore()
        .incr(BAN_VERSION_KEY, 1_u64)
        .query_async(con)
        .await
        .map_err(|error| {
            warn!("admin bans upsert {} failed: {}", key, error);
            Box::new(internal_error("valkey_error", "Failed to write ban"))
        })?;
    Ok(version)
}

async fn remove_ban(
    con: &mut redis::aio::ConnectionManager,
    target: &BanTarget,
) -> ResponseResult<(Option<BanRecord>, bool, u64)> {
    let key = target.active_key();
    let existing = load_ban_raw(con, target).await?;
    let (removed, version): (u64, u64) = REMOVE_BAN_SCRIPT
        .key(&key)
        .key(BAN_ACTIVE_INDEX_KEY)
        .key(BAN_VERSION_KEY)
        .invoke_async(con)
        .await
        .map_err(|error| {
            warn!("admin bans remove {} failed: {}", key, error);
            Box::new(internal_error("valkey_error", "Failed to delete ban"))
        })?;
    Ok((existing, removed > 0, version))
}

async fn load_ban_version(con: &mut redis::aio::ConnectionManager) -> ResponseResult<u64> {
    read_version(con, BAN_VERSION_KEY, "ban").await
}

async fn enqueue_live_action(
    con: &mut redis::aio::ConnectionManager,
    action: BanActionKind,
) -> Option<String> {
    let request_id = generate_request_id();
    let requested_at = now_secs();
    let action_name = action.name().to_owned();
    let request = BanActionRequest {
        request_id: request_id.clone(),
        action,
        requested_at,
    };
    let bytes = match request.to_bytes() {
        Ok(bytes) => bytes,
        Err(error) => {
            warn!("admin ban action encode failed: {}", error);
            return None;
        }
    };
    let status_key = ban_action_status_key(&request_id);
    if let Err(error) = enqueue_action(
        con,
        BAN_ACTION_QUEUE_KEY,
        &status_key,
        BAN_ACTION_STATUS_TTL_SECS,
        &action_name,
        requested_at,
        bytes,
    )
    .await
    {
        warn!("admin ban action enqueue failed: {error}");
        return None;
    }
    Some(request_id)
}

fn record_response(record: BanRecord, now: u64) -> BanRecordResponse {
    BanRecordResponse {
        active: record.is_active_at(now),
        target: target_response(&record.target),
        id: record.id,
        reason: record.reason,
        created_by: record.created_by,
        created_at: record.created_at,
        expires_at: record.expires_at,
        source: record.source,
    }
}

fn target_response(target: &BanTarget) -> BanTargetResponse {
    match target {
        BanTarget::Account { account_id } => BanTargetResponse {
            scope: target.scope().to_owned(),
            value: target.value(),
            account_id: Some(*account_id),
            character_id: None,
            address: None,
        },
        BanTarget::Character { character_id } => BanTargetResponse {
            scope: target.scope().to_owned(),
            value: target.value(),
            account_id: None,
            character_id: Some(*character_id),
            address: None,
        },
        BanTarget::Ipv4 { .. } => BanTargetResponse {
            scope: target.scope().to_owned(),
            value: target.value(),
            account_id: None,
            character_id: None,
            address: Some(target.value()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_expires_at_rejects_conflicting_inputs() {
        assert!(resolve_expires_at(10, Some(20), Some(5)).is_err());
    }

    #[test]
    fn resolve_expires_at_accepts_relative_duration() {
        assert_eq!(resolve_expires_at(10, None, Some(5)).unwrap(), Some(15));
    }

    #[test]
    fn target_response_formats_ipv4() {
        let response = target_response(&BanTarget::Ipv4 {
            address: 0xcb00_7107,
        });
        assert_eq!(response.scope, "ipv4");
        assert_eq!(response.address.as_deref(), Some("203.0.113.7"));
    }
}
