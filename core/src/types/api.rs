use bincode::{Decode, Encode};
use serde::{Deserialize, Serialize};

pub use crate::traits::{Class, Sex};

/// Client login credentials.
#[derive(Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Deserialize, Serialize)]
pub struct JwtClaims {
    pub sub: String,
    pub exp: usize,
}

#[derive(Deserialize)]
pub struct UpdateCharacterRequest {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// JWT token returned on successful login.
#[derive(Serialize, Deserialize)]
pub struct LoginResponse {
    /// JWT bearer token. `None` when login fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Optional player-facing error message when login fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// New account registration payload.
#[derive(Serialize, Deserialize)]
pub struct CreateAccountRequest {
    pub email: String,
    pub username: String,
    pub password: String,
}

/// Result of creating a new account.
#[derive(Serialize, Deserialize)]
pub struct CreateAccountResponse {
    pub id: Option<u64>,
    pub error: Option<String>,
    pub username: String,
    pub email: String,
}

/// Request a one-time ticket to log into the game server.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CreateGameLoginTicketRequest {
    /// API character ID the client wants to enter the game with.
    pub character_id: u64,
    /// Client protocol version reported before the game-server TCP login.
    pub client_version: u32,
}

/// Response containing a one-time game login ticket.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CreateGameLoginTicketResponse {
    pub ticket: Option<u64>,
    pub error: Option<String>,
    /// Bearer token for the `/diag/*` endpoints, scoped to this character's
    /// game session. Outlives the account JWT so in-game diagnostics keep
    /// working after it expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diag_token: Option<String>,
}

/// Upload payload for client diagnostics logs.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UploadClientLogRequest {
    /// Character ID associated with the log-producing game session.
    pub character_id: u64,
    /// Gzip-compressed client log data encoded as base64.
    pub compressed_log_b64: String,
    /// Optional PNG screenshot of the client window, encoded as base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_png_b64: Option<String>,
    /// Optional plain-text summary of the client's OS, hardware, display, and
    /// settings, at most [`MAX_SYSTEM_INFO_BYTES`] long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_info: Option<String>,
}

/// Maximum accepted size of [`UploadClientLogRequest::system_info`] in bytes.
pub const MAX_SYSTEM_INFO_BYTES: usize = 256 * 1024;

/// Response returned after the API stores a diagnostics log upload.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UploadClientLogResponse {
    /// Relative output file name that was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_file: Option<String>,
    /// Optional error text when the upload fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Probe request payload for diagnostics network testing.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NetworkTestProbeRequest {
    /// Character ID associated with the active game session.
    pub character_id: u64,
    /// Client-generated run identifier used to correlate all probe samples.
    pub run_id: String,
    /// Zero-based sample index within this run.
    pub sample_index: u32,
    /// Base64-encoded probe payload used to approximate a gameplay client packet.
    pub client_payload_b64: String,
    /// Requested size in bytes for the response payload.
    pub requested_server_payload_bytes: u16,
}

/// Probe response payload returned by diagnostics network-test endpoint.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NetworkTestProbeResponse {
    /// Server timestamp in unix milliseconds when the probe was handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_unix_ms: Option<u64>,
    /// Base64-encoded response payload used to approximate a gameplay tick payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_payload_b64: Option<String>,
    /// Optional error text when request validation fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Aggregated diagnostics network-test metrics produced by the client.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NetworkTestSummary {
    /// Total wall-clock test duration in milliseconds.
    pub duration_ms: u32,
    /// Number of probe requests attempted.
    pub total_samples: u32,
    /// Number of failed probe requests.
    pub failed_samples: u32,
    /// Minimum round-trip latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_rtt_ms: Option<u32>,
    /// Mean round-trip latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_rtt_ms: Option<u32>,
    /// Maximum round-trip latency in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rtt_ms: Option<u32>,
    /// Jitter estimate in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jitter_ms: Option<u32>,
    /// Human-friendly quality classification (Good/Fair/Poor).
    pub quality_rating: String,
}

/// Summary payload sent by the client after a diagnostics network-test run.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NetworkTestSummaryRequest {
    /// Character ID associated with the active game session.
    pub character_id: u64,
    /// Client-generated run identifier used to correlate this summary to probes.
    pub run_id: String,
    /// Aggregate metrics for the completed run.
    pub summary: NetworkTestSummary,
}

/// Response payload returned after storing/logging network-test summary.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NetworkTestSummaryResponse {
    /// Whether the server accepted and logged the submitted summary.
    pub accepted: bool,
    /// Optional error text when submission failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Metadata stored behind a short-lived game login ticket.
///
/// The API writes this payload into Valkey after authenticating account
/// ownership and validating protocol compatibility. The game server consumes
/// it atomically during TCP login and uses it to initialize the same transient
/// player fields previously carried by the challenge response packet.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct GameLoginTicketMetadata {
    /// API account ID that owns the authorized character.
    pub account_id: u64,
    /// API character ID authorized for the one-time game login.
    pub character_id: u64,
    /// Client protocol version accepted by the API.
    pub client_version: u32,
    /// Server-derived character race/template integer for login state.
    pub race: i32,
}

impl GameLoginTicketMetadata {
    /// Encodes this ticket metadata to the canonical bincode byte representation.
    ///
    /// # Returns
    ///
    /// * `Ok(Vec<u8>)` containing the encoded payload.
    /// * `Err(bincode::error::EncodeError)` when bincode encoding fails.
    pub fn to_bytes(&self) -> Result<Vec<u8>, bincode::error::EncodeError> {
        bincode::encode_to_vec(self, bincode::config::standard())
    }

    /// Decodes ticket metadata from the canonical bincode byte representation.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Raw bincode bytes loaded from Valkey.
    ///
    /// # Returns
    ///
    /// * `Ok(GameLoginTicketMetadata)` when decoding consumes the entire input.
    /// * `Err(bincode::error::DecodeError)` when decoding fails or trailing bytes remain.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
        let (metadata, consumed): (Self, usize) =
            bincode::decode_from_slice(bytes, bincode::config::standard())?;
        if consumed != bytes.len() {
            return Err(bincode::error::DecodeError::OtherString(
                "trailing bytes in game login ticket metadata".to_owned(),
            ));
        }
        Ok(metadata)
    }
}

/// Summary of a character owned by an account.
// TODO: Set max lengths for name and description, and enforce them in the database and API validation
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CharacterSummary {
    /// Unique character ID assigned by the database
    pub id: u64,

    /// Character name
    pub name: String,

    /// Character description
    pub description: String,

    /// Current sex used for character selection and game login.
    pub sex: Sex,

    /// Current class used for character selection and game login.
    pub class: Class,

    /// Server-authored sprite ID for the character-selection screen.
    ///
    /// This is optional during rollout so older Valkey hashes can still be
    /// loaded before the selection metadata backfill has been applied.
    pub selection_sprite_id: Option<u16>,

    /// Server id
    pub server_id: Option<u32>,

    /// Rank index (0–23) derived from `points_tot` by the server, written to the
    /// `character:{id}` hash when selection metadata is synced.  `None` for
    /// characters that have never been loaded by the game server.
    #[serde(default)]
    pub rank_index: Option<u8>,
}

impl CharacterSummary {
    /// Parses a [`CharacterSummary`] from a Valkey `character:{id}` hash map.
    ///
    /// # Arguments
    ///
    /// * `id` - API character ID corresponding to the hash key.
    /// * `map` - Field-value pairs returned by `HGETALL`.
    ///
    /// # Returns
    ///
    /// * `Ok(None)` when `map` is empty (key absent).
    /// * `Ok(Some(summary))` when all required fields (`sex`, `class`) parse cleanly.
    /// * `Err(message)` when required fields are missing or invalid.
    pub fn from_hash_map(
        id: u64,
        map: &std::collections::HashMap<String, String>,
    ) -> Result<Option<Self>, String> {
        if map.is_empty() {
            return Ok(None);
        }

        let name = map.get("name").cloned().unwrap_or_default();
        let description = map.get("description").cloned().unwrap_or_default();

        let sex_value = map
            .get("sex")
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or_else(|| "Missing character sex".to_owned())?;
        let sex = Sex::from_u32(sex_value).ok_or_else(|| "Invalid character sex".to_owned())?;

        let class_value = map
            .get("class")
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or_else(|| "Missing character class".to_owned())?;
        let class =
            Class::from_u32(class_value).ok_or_else(|| "Invalid character class".to_owned())?;

        let server_id = map
            .get("server_id")
            .and_then(|value| value.parse::<u32>().ok());
        let selection_sprite_id = map
            .get("selection_sprite_id")
            .and_then(|value| value.parse::<u16>().ok());
        let rank_index = map
            .get("rank_index")
            .and_then(|value| value.parse::<u8>().ok());

        Ok(Some(Self {
            id,
            name,
            description,
            sex,
            class,
            selection_sprite_id,
            server_id,
            rank_index,
        }))
    }
}

impl Default for CharacterSummary {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            description: String::new(),
            sex: Sex::Male,
            class: Class::Mercenary,
            selection_sprite_id: None,
            server_id: None,
            rank_index: None,
        }
    }
}

/// List of characters belonging to an account.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct GetCharactersResponse {
    pub characters: Vec<CharacterSummary>,
}

/// Error envelope returned by the character routes when a request is rejected.
///
/// This lets the client display the precise validation failure (for example
/// which description rule was broken) instead of a generic status-code message.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CharacterErrorResponse {
    /// Human-readable reason the request was rejected.
    pub error: String,
}

impl CharacterErrorResponse {
    /// Builds a character error envelope.
    ///
    /// # Arguments
    ///
    /// * `error` - Human-readable reason the request was rejected.
    ///
    /// # Returns
    ///
    /// * The constructed [`CharacterErrorResponse`].
    pub fn new(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
        }
    }
}

/// Request to create a new character.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CreateCharacterRequest {
    pub name: String,
    pub description: Option<String>,
    pub sex: Sex,
    pub class: Class,
}

impl CreateCharacterRequest {
    /// Validates that the requested class is eligible for creation.
    ///
    /// Advanced classes that can only be achieved in-game are rejected.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if the request passes validation.
    /// * `Err(String)` with a human-readable reason when the class cannot be chosen.
    pub fn validate(&self) -> Result<(), String> {
        if [
            Class::SeyanDu,
            Class::Sorcerer,
            Class::Warrior,
            Class::ArchHarakim,
            Class::ArchTemplar,
        ]
        .contains(&self.class)
        {
            log::error!(
                "Invalid class selection: {:?}; Can only be achieved in-game.",
                self.class
            );
            return Err(format!(
                "The {:?} class cannot be chosen at character creation; it can only be achieved in-game",
                self.class
            ));
        }

        Ok(())
    }
}

/// Request to initiate a password reset by providing username and email.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResetPasswordRequest {
    pub username: String,
    pub email: String,
}

/// Response to a password reset request.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResetPasswordRequestResponse {
    pub message: String,
}

/// Confirms a password reset using the emailed code and a new password.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResetPasswordConfirm {
    pub username: String,
    pub code: String,
    pub new_password: String,
}

/// Response to a password reset confirmation.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResetPasswordConfirmResponse {
    pub message: String,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_summary_rank_index_serde_roundtrip() {
        let original = CharacterSummary {
            id: 42,
            name: "TestChar".to_owned(),
            description: "desc".to_owned(),
            sex: Sex::Female,
            class: Class::Harakim,
            selection_sprite_id: Some(4048),
            server_id: Some(7),
            rank_index: Some(5),
        };
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: CharacterSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.rank_index, Some(5));
        assert_eq!(decoded.id, 42);
    }

    #[test]
    fn character_summary_rank_index_none_serde_roundtrip() {
        let original = CharacterSummary::default();
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: CharacterSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.rank_index, None);
    }

    #[test]
    fn character_summary_missing_rank_index_deserializes_as_none() {
        // Simulate an older API response that omits rank_index.
        let json = r#"{
            "id": 1,
            "name": "OldChar",
            "description": "",
            "sex": "Male",
            "class": "Mercenary",
            "selection_sprite_id": null,
            "server_id": null
        }"#;
        let decoded: CharacterSummary = serde_json::from_str(json).expect("deserialize");
        assert_eq!(decoded.rank_index, None);
    }

    #[test]
    fn game_login_ticket_metadata_bincode_roundtrip() {
        let metadata = GameLoginTicketMetadata {
            account_id: 7,
            character_id: 42,
            client_version: 0x020E07,
            race: 12,
        };

        let encoded = metadata.to_bytes().expect("metadata should encode");
        let decoded =
            GameLoginTicketMetadata::from_bytes(&encoded).expect("metadata should decode");

        assert_eq!(decoded, metadata);
    }

    #[test]
    fn game_login_ticket_metadata_rejects_trailing_bytes() {
        let metadata = GameLoginTicketMetadata {
            account_id: 7,
            character_id: 42,
            client_version: 0x020E07,
            race: 12,
        };
        let mut encoded = metadata.to_bytes().expect("metadata should encode");
        encoded.push(0);

        assert!(GameLoginTicketMetadata::from_bytes(&encoded).is_err());
    }

    #[test]
    fn character_summary_from_hash_map_parses_and_validates() {
        use std::collections::HashMap;

        let empty = HashMap::new();
        assert!(
            CharacterSummary::from_hash_map(1, &empty)
                .unwrap()
                .is_none()
        );

        let mut map = HashMap::new();
        map.insert("name".to_owned(), "Piltur".to_owned());
        map.insert("description".to_owned(), "A hero".to_owned());
        map.insert("sex".to_owned(), (Sex::Female as u32).to_string());
        map.insert("class".to_owned(), (Class::Harakim as u32).to_string());
        map.insert("server_id".to_owned(), "17".to_owned());
        map.insert("selection_sprite_id".to_owned(), "4048".to_owned());
        map.insert("rank_index".to_owned(), "5".to_owned());

        let summary = CharacterSummary::from_hash_map(42, &map)
            .unwrap()
            .expect("some");
        assert_eq!(summary.id, 42);
        assert_eq!(summary.name, "Piltur");
        assert_eq!(summary.description, "A hero");
        assert_eq!(summary.sex, Sex::Female);
        assert_eq!(summary.class, Class::Harakim);
        assert_eq!(summary.server_id, Some(17));
        assert_eq!(summary.selection_sprite_id, Some(4048));
        assert_eq!(summary.rank_index, Some(5));

        map.remove("sex");
        assert!(CharacterSummary::from_hash_map(42, &map).is_err());
    }
}
