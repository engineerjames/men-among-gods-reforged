//! Shared Valkey contract for admin reload signaling and action status values.
//!
//! Consolidates reload/flush signaling across templates, badwords, map
//! patches, item patches, and character patches into a single FIFO queue
//! ([`ADMIN_RELOAD_QUEUE_KEY`]) carrying typed bincode [`AdminReloadRequest`]
//! values. Using an `RPUSH`/`LPOP` queue instead of per-subsystem scalar
//! keys guarantees concurrent reload requests cannot overwrite each other and
//! removes hand-rolled JSON parsing on the server side.

use bincode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::{character_store, item_store, map_store, template_store, text_store};

/// Valkey list key holding queued [`AdminReloadRequest`] entries (`RPUSH`/`LPOP`).
pub const ADMIN_RELOAD_QUEUE_KEY: &str = "game:admin:reload_queue";

/// Default TTL in seconds for admin reload/patch/action status keys.
pub const ADMIN_STATUS_TTL_SECS: u64 = 300;

/// Status string written when an admin request is queued but not yet applied.
pub const STATUS_PENDING: &str = "pending";

/// Status string written when the server starts executing an admin action.
pub const STATUS_RUNNING: &str = "running";

/// Status string written after the server applies an admin request.
pub const STATUS_APPLIED: &str = "applied";

/// Status string written when the server rejects or fails an admin action.
pub const STATUS_FAILED: &str = "failed";

/// Which reload or patch-flush operation an [`AdminReloadRequest`] triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
pub enum AdminReloadKind {
    /// Reload item and/or character templates from Valkey.
    Templates {
        /// Whether to reload `game:titem:*`.
        reload_items: bool,
        /// Whether to reload `game:tchar:*`.
        reload_characters: bool,
    },
    /// Reload the badwords list from `game:badwords`.
    BadWords,
    /// Flush queued map patches and mark this reload request applied.
    MapPatches,
    /// Flush queued item patches and mark this reload request applied.
    ItemPatches,
    /// Flush queued character patches and mark this reload request applied.
    CharacterPatches,
}

impl AdminReloadKind {
    /// Return the Valkey status key for a reload request of this kind.
    ///
    /// # Arguments
    ///
    /// * `request_id` - Opaque identifier returned to the caller.
    ///
    /// # Returns
    ///
    /// * The formatted status key matching the subsystem's status endpoint.
    pub fn status_key(self, request_id: &str) -> String {
        match self {
            Self::Templates { .. } => template_store::reload_status_key(request_id),
            Self::BadWords => text_store::text_reload_status_key(request_id),
            Self::MapPatches => map_store::map_patch_status_key(request_id),
            Self::ItemPatches => item_store::item_patch_status_key(request_id),
            Self::CharacterPatches => character_store::character_patch_status_key(request_id),
        }
    }
}

/// Typed reload/flush request queued on [`ADMIN_RELOAD_QUEUE_KEY`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
pub struct AdminReloadRequest {
    /// Opaque identifier returned to the caller for status polling.
    pub request_id: String,
    /// Subsystem reload or patch-flush operation to execute.
    pub kind: AdminReloadKind,
    /// Unix timestamp (seconds) when the request was enqueued.
    pub requested_at: u64,
}

impl AdminReloadRequest {
    /// Encode this request to canonical bincode bytes.
    ///
    /// # Returns
    ///
    /// * `Ok(bytes)` on success.
    /// * `Err(AdminStoreError::Encode)` on bincode failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, AdminStoreError> {
        bincode::encode_to_vec(self, bincode::config::standard())
            .map_err(|error| AdminStoreError::Encode(error.to_string()))
    }

    /// Decode a request from canonical bincode bytes.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Encoded request payload.
    ///
    /// # Returns
    ///
    /// * `Ok(request)` when decoding consumes the entire slice.
    /// * `Err(AdminStoreError::Decode)` on failure or trailing bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, AdminStoreError> {
        let (value, consumed): (Self, usize) =
            bincode::decode_from_slice(bytes, bincode::config::standard())
                .map_err(|error| AdminStoreError::Decode(error.to_string()))?;
        if consumed != bytes.len() {
            return Err(AdminStoreError::Decode(format!(
                "trailing bytes after AdminReloadRequest (consumed {}, total {})",
                consumed,
                bytes.len()
            )));
        }
        Ok(value)
    }
}

/// Error returned by admin-store encode/decode helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminStoreError {
    /// Encoding failed.
    Encode(String),
    /// Decoding failed.
    Decode(String),
}

impl std::fmt::Display for AdminStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encode(message) => write!(f, "admin request encode failed: {message}"),
            Self::Decode(message) => write!(f, "admin request decode failed: {message}"),
        }
    }
}

impl std::error::Error for AdminStoreError {}

/// Parsed representation of a pipe-delimited admin action status stored in Valkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedActionStatus {
    /// Lifecycle state (`pending`, `running`, `applied`, `failed`).
    pub status: String,
    /// Stable action name when known.
    pub action: String,
    /// Unix timestamp when this status was written.
    pub updated_at: u64,
    /// Optional human-readable detail.
    pub message: String,
}

/// Format a pipe-delimited status string stored in Valkey for admin actions.
///
/// Shared by the game server (writer) and admin API (writer for `pending` and
/// reader via [`parse_action_status_value`]).
///
/// # Arguments
///
/// * `status` - Lifecycle status string.
/// * `action` - Stable snake-case action name.
/// * `message` - Human-readable detail.
/// * `updated_at` - Unix timestamp in seconds.
///
/// # Returns
///
/// * Pipe-delimited string with delimiters sanitized out of `message`.
pub fn format_action_status_value(
    status: &str,
    action: &str,
    message: &str,
    updated_at: u64,
) -> String {
    format!(
        "{}|{}|{}|{}",
        status,
        action,
        updated_at,
        message.replace(['|', '\n', '\r'], " ")
    )
}

/// Parse a pipe-delimited status string written by [`format_action_status_value`].
///
/// Missing entries default to `pending` with empty metadata so callers can
/// poll immediately after enqueueing.
///
/// # Arguments
///
/// * `stored` - Raw string read from Valkey, or `None` when absent.
///
/// # Returns
///
/// * A [`ParsedActionStatus`] structure.
pub fn parse_action_status_value(stored: Option<&str>) -> ParsedActionStatus {
    let Some(raw) = stored else {
        return ParsedActionStatus {
            status: STATUS_PENDING.to_owned(),
            action: String::new(),
            updated_at: 0,
            message: String::new(),
        };
    };

    let mut parts = raw.splitn(4, '|');
    let status = parts.next().unwrap_or(STATUS_PENDING).to_owned();
    let action = parts.next().unwrap_or_default().to_owned();
    let updated_at = parts
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let message = parts.next().unwrap_or_default().to_owned();

    ParsedActionStatus {
        status,
        action,
        updated_at,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_request_roundtrips_all_kinds() {
        let kinds = [
            AdminReloadKind::Templates {
                reload_items: true,
                reload_characters: false,
            },
            AdminReloadKind::BadWords,
            AdminReloadKind::MapPatches,
            AdminReloadKind::ItemPatches,
            AdminReloadKind::CharacterPatches,
        ];
        for kind in kinds {
            let req = AdminReloadRequest {
                request_id: "req-123".to_owned(),
                kind,
                requested_at: 1_700_000_000,
            };
            let bytes = req.to_bytes().expect("encode");
            let decoded = AdminReloadRequest::from_bytes(&bytes).expect("decode");
            assert_eq!(decoded, req);
        }
    }

    #[test]
    fn reload_request_rejects_trailing_bytes() {
        let req = AdminReloadRequest {
            request_id: "req-1".to_owned(),
            kind: AdminReloadKind::BadWords,
            requested_at: 1,
        };
        let mut bytes = req.to_bytes().expect("encode");
        bytes.push(0xFF);
        assert!(AdminReloadRequest::from_bytes(&bytes).is_err());
    }

    #[test]
    fn action_status_format_and_parse_roundtrip() {
        let raw = format_action_status_value("failed", "wipe_runtime", "bad|thing\nhere", 42);
        assert_eq!(raw, "failed|wipe_runtime|42|bad thing here");
        let parsed = parse_action_status_value(Some(&raw));
        assert_eq!(
            parsed,
            ParsedActionStatus {
                status: "failed".to_owned(),
                action: "wipe_runtime".to_owned(),
                updated_at: 42,
                message: "bad thing here".to_owned(),
            }
        );
    }

    #[test]
    fn action_status_missing_defaults_to_pending() {
        assert_eq!(
            parse_action_status_value(None),
            ParsedActionStatus {
                status: STATUS_PENDING.to_owned(),
                action: String::new(),
                updated_at: 0,
                message: String::new(),
            }
        );
    }

    #[test]
    fn status_keys_match_subsystem_helpers() {
        assert_eq!(
            AdminReloadKind::Templates {
                reload_items: true,
                reload_characters: true,
            }
            .status_key("a"),
            template_store::reload_status_key("a")
        );
        assert_eq!(
            AdminReloadKind::BadWords.status_key("a"),
            text_store::text_reload_status_key("a")
        );
        assert_eq!(
            AdminReloadKind::MapPatches.status_key("a"),
            map_store::map_patch_status_key("a")
        );
        assert_eq!(
            AdminReloadKind::ItemPatches.status_key("a"),
            item_store::item_patch_status_key("a")
        );
        assert_eq!(
            AdminReloadKind::CharacterPatches.status_key("a"),
            character_store::character_patch_status_key("a")
        );
    }
}
