//! Diagnostics route group.
//!
//! Endpoints under this module are intended for client diagnostics and support
//! tooling uploads. Routes are mounted at `/diag/*` by `main.rs`.
//!
//! These routes authenticate with a [`DiagSession`] token rather than the
//! account JWT: players typically reach for "Send logs" long after the
//! 1-hour JWT has expired. The token is minted alongside the game login
//! ticket (while the JWT is still valid), is bound to one account/character,
//! and grants nothing outside `/diag/*`.

pub mod routes;

use crate::{ApiState, helpers};
use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRef, FromRequestParts};
use axum::http::{StatusCode, request::Parts};
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use log::{error, warn};
use mag_core::account_store::diag_token_key;
use rand::TryRngCore;
use rand::rngs::OsRng;
use redis::AsyncCommands;

/// Lifetime of a diagnostics token, long enough to cover any play session.
const DIAG_TOKEN_TTL_SECS: u64 = 24 * 60 * 60;

/// Expected length of a 32-byte URL-safe base64 (no-pad) diagnostics token.
const DIAG_TOKEN_ENCODED_LEN: usize = 43;

/// Validates that a presented bearer token matches the format of tokens minted
/// by [`issue_diag_token`] before interpolating it into a Valkey key.
fn is_valid_diag_token(token: &str) -> bool {
    token.len() == DIAG_TOKEN_ENCODED_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Builds the diagnostics sub-router mounted under `/diag`.
///
/// # Returns
///
/// * A router containing diagnostics endpoints.
pub fn router() -> Router<ApiState> {
    Router::new()
        .route("/client-log", post(routes::upload_client_log))
        .route("/network-test/probe", post(routes::network_test_probe))
        .route("/network-test/summary", post(routes::network_test_summary))
        .layer(DefaultBodyLimit::max(
            routes::MAX_COMPRESSED_LOG_B64_LEN + routes::MAX_SCREENSHOT_B64_LEN + 1024,
        ))
}

/// Game session resolved from a `Authorization: Bearer <diag token>` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiagSession {
    /// Account that minted the token.
    pub account_id: u64,
    /// Character the token is bound to.
    pub character_id: u64,
}

impl DiagSession {
    /// Parses the `"{account_id}:{character_id}"` value stored in Valkey.
    ///
    /// # Arguments
    ///
    /// * `value` - Raw stored value.
    ///
    /// # Returns
    ///
    /// * `Some(DiagSession)` when well-formed, `None` otherwise.
    fn parse(value: &str) -> Option<Self> {
        let (account_id, character_id) = value.split_once(':')?;
        Some(Self {
            account_id: account_id.parse().ok()?,
            character_id: character_id.parse().ok()?,
        })
    }
}

/// Mints a random diagnostics token bound to `account_id`/`character_id`.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `account_id` - Authenticated account that owns `character_id`.
/// * `character_id` - Character entering the game.
///
/// # Returns
///
/// * `Ok(token)` on success, or the Valkey write error.
///
/// # Panics
///
/// * If the OS random source is unavailable.
pub(crate) async fn issue_diag_token(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    character_id: u64,
) -> redis::RedisResult<String> {
    let mut bytes = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .expect("OS random source unavailable");
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let () = con
        .set_ex(
            diag_token_key(&token),
            format!("{account_id}:{character_id}"),
            DIAG_TOKEN_TTL_SECS,
        )
        .await?;
    Ok(token)
}

impl<S> FromRequestParts<S> for DiagSession
where
    ApiState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Some(token) = helpers::get_token_from_headers(&parts.headers) else {
            warn!("Diagnostics request rejected: missing Authorization header");
            return Err(StatusCode::UNAUTHORIZED);
        };
        if !is_valid_diag_token(&token) {
            warn!("Diagnostics request rejected: malformed diagnostics token");
            return Err(StatusCode::UNAUTHORIZED);
        }

        let mut con = ApiState::from_ref(state).con;
        let value: Option<String> = con.get(diag_token_key(&token)).await.map_err(|err| {
            error!("Redis read failed during diagnostics auth: {err}");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

        value
            .as_deref()
            .and_then(DiagSession::parse)
            .ok_or_else(|| {
                warn!("Diagnostics request rejected: unknown or expired diagnostics token");
                StatusCode::UNAUTHORIZED
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{DiagSession, is_valid_diag_token};

    #[test]
    fn diag_session_parse_roundtrip_and_rejects_garbage() {
        assert_eq!(
            DiagSession::parse("12:345"),
            Some(DiagSession {
                account_id: 12,
                character_id: 345
            })
        );
        assert_eq!(DiagSession::parse("12"), None);
        assert_eq!(DiagSession::parse("a:1"), None);
        assert_eq!(DiagSession::parse("1:2:3"), None);
    }

    #[test]
    fn diag_token_validation_enforces_length_and_charset() {
        let valid = "a".repeat(43);
        assert!(is_valid_diag_token(&valid));
        assert!(is_valid_diag_token(&format!("a-_0{}", "Z".repeat(39))));
        assert!(!is_valid_diag_token("too-short"));
        assert!(!is_valid_diag_token(&"a".repeat(44)));
        assert!(!is_valid_diag_token(&format!("{} ", "a".repeat(42))));
        assert!(!is_valid_diag_token(&format!("{}:", "a".repeat(42))));
    }
}
