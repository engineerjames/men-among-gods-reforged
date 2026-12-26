//! Admin route handlers for the message of the day.
//!
//! The MOTD is a plain UTF-8 string under [`MOTD_KEY`] written in the markup
//! described in [`mag_core::motd`]. Clients read it through the public
//! `GET /world/motd` route; the game server does not cache it, so writes take
//! effect on the next client fetch without a reload request.

use crate::ApiState;
use crate::admin::types::ErrorResponse;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use mag_core::motd::{self, MOTD_KEY, MotdPayload};
use redis::AsyncCommands;

/// GET `/admin/text/motd`.
pub(crate) async fn get_motd(State(state): State<ApiState>) -> Response {
    let mut con = state.con.clone();
    match con.get::<_, Option<String>>(MOTD_KEY).await {
        Ok(motd) => Json(MotdPayload {
            motd: motd.unwrap_or_default(),
        })
        .into_response(),
        Err(err) => {
            warn!("admin GET {MOTD_KEY} failed: {err}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "valkey_error",
                "Failed to read the message of the day".to_owned(),
            )
        }
    }
}

/// PUT `/admin/text/motd` — replaces the MOTD after validating its size and
/// characters. Line endings are normalized to `\n`.
pub(crate) async fn put_motd(
    State(state): State<ApiState>,
    Json(req): Json<MotdPayload>,
) -> Response {
    let text = req.motd.replace("\r\n", "\n");
    if let Err(err) = motd::validate(&text) {
        return error(StatusCode::BAD_REQUEST, "invalid_motd", err.to_string());
    }

    let mut con = state.con.clone();
    if let Err(err) = con.set::<_, _, ()>(MOTD_KEY, &text).await {
        warn!("admin SET {MOTD_KEY} failed: {err}");
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "valkey_error",
            "Failed to write the message of the day".to_owned(),
        );
    }

    info!("admin updated MOTD ({} bytes)", text.len());
    Json(MotdPayload { motd: text }).into_response()
}

/// Builds a JSON error response.
///
/// # Arguments
///
/// * `status` - HTTP status code.
/// * `code` - Machine-readable error code.
/// * `message` - Human-readable description.
///
/// # Returns
///
/// * The error response.
fn error(status: StatusCode, code: &str, message: String) -> Response {
    (status, Json(ErrorResponse::new(code, message))).into_response()
}
