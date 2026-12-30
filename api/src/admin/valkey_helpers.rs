//! Shared Valkey coordination, lock, status, and HTTP error helpers for
//! `/admin/*` route handlers.

use crate::admin::types::ErrorResponse;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use log::warn;
use mag_core::admin_store::{
    ADMIN_RELOAD_QUEUE_KEY, AdminReloadKind, AdminReloadRequest, ParsedActionStatus,
    STATUS_APPLIED, STATUS_FAILED, STATUS_PENDING, format_action_status_value,
    parse_action_status_value,
};
use rand::TryRngCore;
use rand::rngs::OsRng;
use redis::AsyncCommands;
use std::time::{SystemTime, UNIX_EPOCH};

/// Result alias for admin route helpers that short-circuit with an HTTP response.
pub(crate) type ResponseResult<T> = Result<T, Box<Response>>;

/// Return the current Unix timestamp in seconds.
pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Maximum accepted byte length for an admin `?request_id=` query parameter.
const MAX_REQUEST_ID_LEN: usize = 64;

/// Validate a caller-supplied `request_id` before interpolating it into a
/// Valkey status key.
pub(crate) fn validate_request_id(request_id: &str) -> Result<(), Box<Response>> {
    if request_id.is_empty() {
        return Err(Box::new(bad_request(
            "missing_request_id",
            "Provide ?request_id=<id>",
        )));
    }
    if request_id.len() > MAX_REQUEST_ID_LEN
        || !request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Box::new(bad_request(
            "invalid_request_id",
            "Invalid request_id format",
        )));
    }
    Ok(())
}

/// Generate a 24-character lowercase hex request identifier using `OsRng`.
pub(crate) fn generate_request_id() -> String {
    let mut bytes = [0u8; 12];
    OsRng
        .try_fill_bytes(&mut bytes)
        .expect("OS random source unavailable");
    let mut out = String::with_capacity(24);
    for byte in bytes {
        out.push_str(&format!("{:02x}", byte));
    }
    out
}

/// Build a `400 Bad Request` JSON error response.
pub(crate) fn bad_request(code: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ErrorResponse::new(code, message.into())),
    )
        .into_response()
}

/// Build a `409 Conflict` JSON error response.
pub(crate) fn conflict(code: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(ErrorResponse::new(code, message.into())),
    )
        .into_response()
}

/// Build a `404 Not Found` JSON error response.
pub(crate) fn not_found(code: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorResponse::new(code, message.into())),
    )
        .into_response()
}

/// Build a `500 Internal Server Error` JSON error response.
pub(crate) fn internal_error(code: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorResponse::new(code, message.into())),
    )
        .into_response()
}

/// Acquire a short-lived Valkey mutation lock via `SET key token NX PX ttl_ms`.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `lock_key` - Lock key name.
/// * `ttl_ms` - Lock expiry in milliseconds.
/// * `label` - Subsystem name for log/error messages.
///
/// # Returns
///
/// * `Ok(Some(token))` if the lock was acquired.
/// * `Ok(None)` if another holder currently owns the lock.
/// * `Err(Box<Response>)` on Valkey error.
pub(crate) async fn acquire_lock(
    con: &mut redis::aio::ConnectionManager,
    lock_key: &str,
    ttl_ms: u64,
    label: &str,
) -> ResponseResult<Option<String>> {
    let token = generate_request_id();
    let result: Option<String> = redis::cmd("SET")
        .arg(lock_key)
        .arg(&token)
        .arg("NX")
        .arg("PX")
        .arg(ttl_ms)
        .query_async(con)
        .await
        .map_err(|error| {
            warn!("admin {label} lock SET failed: {error}");
            Box::new(internal_error(
                "valkey_error",
                format!("Failed to acquire {label} lock"),
            ))
        })?;
    Ok(result.map(|_| token))
}

/// Release a Valkey lock acquired by [`acquire_lock`] using Valkey 9 `DELIFEQ`.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `lock_key` - Lock key name.
/// * `token` - Owner token returned by [`acquire_lock`].
pub(crate) async fn release_lock(
    con: &mut redis::aio::ConnectionManager,
    lock_key: &str,
    token: &str,
) {
    let _: Result<i64, _> = redis::cmd("DELIFEQ")
        .arg(lock_key)
        .arg(token)
        .query_async(con)
        .await;
}

/// Read an integer version counter from Valkey, defaulting to `0` when absent.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `key` - Version key name.
/// * `label` - Subsystem name for log/error messages.
///
/// # Returns
///
/// * `Ok(version)` or `Err(Box<Response>)` on Valkey error.
pub(crate) async fn read_version(
    con: &mut redis::aio::ConnectionManager,
    key: &str,
    label: &str,
) -> ResponseResult<u64> {
    con.get::<_, Option<u64>>(key)
        .await
        .map(|value| value.unwrap_or(0))
        .map_err(|error| {
            warn!("admin {label} version GET {key} failed: {error}");
            Box::new(internal_error(
                "valkey_error",
                format!("Failed to read {label} version"),
            ))
        })
}

/// Enqueue a typed [`AdminReloadRequest`] onto [`ADMIN_RELOAD_QUEUE_KEY`].
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `kind` - Reload or patch-flush kind.
/// * `label` - Subsystem name for log/error messages.
///
/// # Returns
///
/// * `Ok(request_id)` on success.
/// * `Err(Box<Response>)` on encode or Valkey error.
pub(crate) async fn enqueue_reload(
    con: &mut redis::aio::ConnectionManager,
    kind: AdminReloadKind,
    label: &str,
) -> ResponseResult<String> {
    let request_id = generate_request_id();
    let req = AdminReloadRequest {
        request_id: request_id.clone(),
        kind,
        requested_at: now_secs(),
    };
    let bytes = req.to_bytes().map_err(|error| {
        warn!("admin {label} reload encode failed: {error}");
        Box::new(internal_error(
            "encode_error",
            format!("Failed to encode {label} reload request"),
        ))
    })?;
    con.rpush::<_, _, i64>(ADMIN_RELOAD_QUEUE_KEY, bytes)
        .await
        .map_err(|error| {
            warn!("admin {label} reload RPUSH failed: {error}");
            Box::new(internal_error(
                "valkey_error",
                format!("Failed to enqueue {label} reload request"),
            ))
        })?;
    Ok(request_id)
}

/// Read a reload/patch status key and normalize it to `"applied"` or `"pending"`.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `status_key` - Full Valkey status key.
/// * `label` - Subsystem name for log messages.
///
/// # Returns
///
/// * `Ok("applied" | "pending")` or `Err(Box<Response>)` on Valkey error.
pub(crate) async fn read_reload_status(
    con: &mut redis::aio::ConnectionManager,
    status_key: &str,
    label: &str,
) -> ResponseResult<String> {
    let stored: Option<String> = con.get(status_key).await.map_err(|error| {
        warn!("admin {label} status GET {status_key} failed: {error}");
        Box::new(internal_error("valkey_error", "Failed to read status"))
    })?;
    let status = match stored {
        Some(value) if value.starts_with(STATUS_APPLIED) => STATUS_APPLIED,
        Some(value) if value.starts_with(STATUS_FAILED) => STATUS_FAILED,
        Some(_) | None => STATUS_PENDING,
    };
    Ok(status.to_owned())
}

/// Write an initial `pending` status key and `RPUSH` an encoded action request.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `queue_key` - Target Valkey list key.
/// * `status_key` - Target Valkey status key.
/// * `status_ttl_secs` - TTL in seconds for the status key.
/// * `action_name` - Stable snake-case action name.
/// * `requested_at` - Unix timestamp when accepted.
/// * `bytes` - Encoded request bytes.
///
/// # Returns
///
/// * `Ok(())` on success, or `Err(String)` describing the failing Valkey step.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn enqueue_action(
    con: &mut redis::aio::ConnectionManager,
    queue_key: &str,
    status_key: &str,
    status_ttl_secs: u64,
    action_name: &str,
    requested_at: u64,
    bytes: Vec<u8>,
) -> Result<(), String> {
    let status_value =
        format_action_status_value(STATUS_PENDING, action_name, "queued", requested_at);
    con.set_ex::<_, _, ()>(status_key, status_value, status_ttl_secs)
        .await
        .map_err(|error| format!("status SET {status_key} failed: {error}"))?;
    redis::cmd("RPUSH")
        .arg(queue_key)
        .arg(bytes)
        .query_async::<i64>(con)
        .await
        .map_err(|error| format!("RPUSH {queue_key} failed: {error}"))?;
    Ok(())
}

/// Read and parse a pipe-delimited admin action status entry.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `status_key` - Full Valkey status key.
/// * `label` - Subsystem name for log messages.
///
/// # Returns
///
/// * `Ok(ParsedActionStatus)` or `Err(Box<Response>)` on Valkey error.
pub(crate) async fn read_action_status(
    con: &mut redis::aio::ConnectionManager,
    status_key: &str,
    label: &str,
) -> ResponseResult<ParsedActionStatus> {
    let stored: Option<String> = con.get(status_key).await.map_err(|error| {
        warn!("admin {label} status GET {status_key} failed: {error}");
        Box::new(internal_error("valkey_error", "Failed to read status"))
    })?;
    Ok(parse_action_status_value(stored.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_request_id_is_24_hex() {
        let id = generate_request_id();
        assert_eq!(id.len(), 24);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn validate_request_id_accepts_hex_and_tsync_and_rejects_bad_input() {
        assert!(validate_request_id("0123456789abcdef01234567").is_ok());
        assert!(validate_request_id("tsync-123456789").is_ok());
        assert!(validate_request_id("").is_err());
        assert!(validate_request_id("bad:key").is_err());
        assert!(validate_request_id("bad space").is_err());
        assert!(validate_request_id(&"a".repeat(65)).is_err());
    }
}
