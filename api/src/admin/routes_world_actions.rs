//! Admin endpoints for executing live world actions on the running server.

use crate::ApiState;
use crate::admin::valkey_helpers::{
    bad_request, enqueue_action, generate_request_id, internal_error, now_secs, read_action_status,
};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use mag_core::world_action_store::{
    WORLD_ACTION_QUEUE_KEY, WORLD_ACTION_STATUS_TTL_SECS, WorldActionKind, WorldActionRequest,
    WorldActionResponse, WorldActionStatusResponse, world_action_status_key,
};

/// POST `/admin/world/actions`.
pub(crate) async fn request_world_action(
    State(state): State<ApiState>,
    Json(action): Json<WorldActionKind>,
) -> Response {
    if let Err(reason) = action.validate() {
        return bad_request("invalid_action", reason);
    }
    let request_id = generate_request_id();
    let requested_at = now_secs();
    let action_name = action.name().to_owned();
    let request = WorldActionRequest {
        request_id: request_id.clone(),
        action,
        requested_at,
    };
    let bytes = match request.to_bytes() {
        Ok(bytes) => bytes,
        Err(error) => return internal_error("encode_error", error.to_string()),
    };

    let status_key = world_action_status_key(&request_id);
    let mut con = state.con.clone();
    if let Err(error) = enqueue_action(
        &mut con,
        WORLD_ACTION_QUEUE_KEY,
        &status_key,
        WORLD_ACTION_STATUS_TTL_SECS,
        &action_name,
        requested_at,
        bytes,
    )
    .await
    {
        warn!("admin request_world_action failed: {error}");
        return internal_error("valkey_error", "Failed to enqueue world action");
    }

    info!(
        "admin enqueued world action {} ({})",
        request_id, action_name
    );
    (
        StatusCode::ACCEPTED,
        Json(WorldActionResponse {
            request_id,
            action: action_name,
        }),
    )
        .into_response()
}

/// Query for [`get_world_action_status`].
#[derive(Debug, serde::Deserialize)]
pub(crate) struct WorldActionStatusQuery {
    request_id: String,
}

/// GET `/admin/world/actions/status?request_id=…`.
pub(crate) async fn get_world_action_status(
    State(state): State<ApiState>,
    Query(q): Query<WorldActionStatusQuery>,
) -> Response {
    if q.request_id.is_empty() {
        return bad_request("missing_request_id", "Provide ?request_id=<id>");
    }

    let key = world_action_status_key(&q.request_id);
    let mut con = state.con.clone();
    let parsed = match read_action_status(&mut con, &key, "world_action").await {
        Ok(parsed) => parsed,
        Err(resp) => return *resp,
    };

    Json(WorldActionStatusResponse {
        request_id: q.request_id,
        action: parsed.action,
        status: parsed.status,
        message: parsed.message,
        updated_at: parsed.updated_at,
    })
    .into_response()
}
