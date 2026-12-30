use core::account_store::{
    account_characters_set_key, api_character_key, character_name_claim_key,
    character_slot_owner_key, game_login_ticket_key,
};
use core::ranks::points2rank;
use core::traits::{Class, Sex, class_from_kindred, sex_from_kindred};
use core::types::api::GameLoginTicketMetadata;
use core::types::{Character, CharacterSummary};
use redis::Commands;
use std::collections::HashMap;
use std::env;
use std::sync::Once;
use std::time::Duration;

static LOAD_DOTENV_ONCE: Once = Once::new();

const VALKEY_IO_TIMEOUT: Duration = Duration::from_secs(3);

/// Load project `.env` exactly once for local utility binaries.
///
/// Docker Compose reads `.env` for interpolation, but binaries run directly on
/// the host (e.g. map/template viewers) do not automatically inherit those
/// variables. Loading `.env` here bridges that gap while preserving explicit
/// environment variable overrides.
fn load_dotenv_once() {
    LOAD_DOTENV_ONCE.call_once(|| {
        let _ = dotenvy::dotenv();
    });
}

/// Resolve the Valkey connection URL from process environment.
///
/// Unit tests intentionally skip `.env` loading so they can control the
/// environment deterministically without host-specific leakage.
///
/// # Arguments
///
/// * `load_dotenv` - Whether to load the project `.env` file first.
///
/// # Returns
///
/// * The resolved connection URL string.
fn valkey_url_with_dotenv(load_dotenv: bool) -> String {
    if load_dotenv {
        load_dotenv_once();
    }

    if let Ok(url) = env::var("MAG_VALKEY_URL") {
        return url;
    }
    if let Ok(password) = env::var("VALKEY_PASSWORD") {
        // Percent-encode raw UTF-8 bytes so special or non-ASCII characters
        // never produce malformed URLs.
        let mut encoded = String::with_capacity(password.len());
        for byte in password.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    encoded.push(byte as char);
                }
                b => {
                    use std::fmt::Write;
                    let _ = write!(&mut encoded, "%{b:02X}");
                }
            }
        }
        return format!("redis://:{encoded}@127.0.0.1:5556/");
    }
    "redis://127.0.0.1:5556/".to_owned()
}

/// Return the Valkey connection URL.
///
/// Resolution order:
///
/// 1. `MAG_VALKEY_URL` — used verbatim when set (covers all deployment
///    environments where the full URL including credentials is provided).
/// 2. `VALKEY_PASSWORD` — when only the password is available (e.g. a
///    developer sourcing the project `.env` file before running a local
///    utility against the docker-compose Valkey), the URL is constructed as
///    `redis://:<password>@127.0.0.1:5556/`.
/// 3. Hard-coded `redis://127.0.0.1:5556/` — unauthenticated local fallback
///    for development environments that run Valkey without a password.
///
/// # Returns
///
/// * The connection URL string.
pub fn valkey_url() -> String {
    valkey_url_with_dotenv(!cfg!(test))
}

/// Open a synchronous Redis/Valkey connection.
///
/// Uses the URL returned by [`valkey_url`].
///
/// # Returns
///
/// * `Ok(Connection)` on success.
/// * `Err` with a human-readable message on failure.
pub fn connect() -> Result<redis::Connection, String> {
    let url = valkey_url();
    let client = redis::Client::open(url.as_str())
        .map_err(|err| format!("Failed to open Valkey client: {err}"))?;
    let connection = client
        .get_connection_with_timeout(VALKEY_IO_TIMEOUT)
        .map_err(|err| format!("Failed to connect to Valkey: {err}"))?;
    connection
        .set_read_timeout(Some(VALKEY_IO_TIMEOUT))
        .map_err(|err| format!("Failed to set Valkey read timeout: {err}"))?;
    connection
        .set_write_timeout(Some(VALKEY_IO_TIMEOUT))
        .map_err(|err| format!("Failed to set Valkey write timeout: {err}"))?;
    Ok(connection)
}

/// Lazily initialized, self-healing synchronous Valkey connection wrapper.
///
/// Consolidates the per-thread reconnect/invalidation logic shared by
/// `BackgroundSaver`, `TickValkeyWorker`, `AdminWatcher`, and
/// `LiveStatusPublisher`.
#[derive(Default)]
pub struct ValkeyConn {
    con: Option<redis::Connection>,
}

impl ValkeyConn {
    /// Create a disconnected [`ValkeyConn`] that will connect lazily on first use.
    ///
    /// # Returns
    ///
    /// * An empty [`ValkeyConn`].
    pub fn new() -> Self {
        Self { con: None }
    }

    /// Return a mutable reference to an open Valkey connection, reconnecting if
    /// none is open.
    ///
    /// # Returns
    ///
    /// * `Ok(&mut Connection)` when connected.
    /// * `Err(String)` when connecting fails.
    pub fn ensure(&mut self) -> Result<&mut redis::Connection, String> {
        if let Some(existing) = self.con.as_ref()
            && !redis::ConnectionLike::is_open(existing)
        {
            self.con = None;
        }
        if self.con.is_none() {
            self.con = Some(connect()?);
        }
        Ok(self.con.as_mut().expect("connection just initialized"))
    }

    /// Return a mutable reference to an open Valkey connection, retrying up to
    /// `max_attempts` times with `retry_delay` between failures.
    ///
    /// # Arguments
    ///
    /// * `max_attempts` - Total connection attempts (minimum 1).
    /// * `retry_delay` - Sleep duration between failed attempts.
    /// * `context` - Label included in error log lines.
    ///
    /// # Returns
    ///
    /// * `Some(&mut Connection)` on success.
    /// * `None` if every attempt failed.
    pub fn ensure_with_retries(
        &mut self,
        max_attempts: usize,
        retry_delay: Duration,
        context: &str,
    ) -> Option<&mut redis::Connection> {
        if let Some(existing) = self.con.as_ref()
            && !redis::ConnectionLike::is_open(existing)
        {
            self.con = None;
        }
        if self.con.is_none() {
            let attempts = max_attempts.max(1);
            for attempt in 1..=attempts {
                match connect() {
                    Ok(con) => {
                        self.con = Some(con);
                        break;
                    }
                    Err(error) => {
                        log::error!(
                            "{context}: Valkey connect attempt {attempt}/{attempts} failed: {error}"
                        );
                        if attempt < attempts {
                            std::thread::sleep(retry_delay);
                        }
                    }
                }
            }
        }
        self.con.as_mut()
    }

    /// Execute `f` against an open connection, automatically dropping the
    /// cached connection if `f` returns `Err`.
    ///
    /// # Arguments
    ///
    /// * `f` - Operation to execute against the connection.
    ///
    /// # Returns
    ///
    /// * The result of `f`, or a connection error.
    pub fn with_connection<T>(
        &mut self,
        f: impl FnOnce(&mut redis::Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let conn = self.ensure()?;
        let result = f(conn);
        if result.is_err() {
            self.con = None;
        }
        result
    }

    /// Drop the cached connection so the next operation reconnects cleanly.
    pub fn invalidate(&mut self) {
        self.con = None;
    }
}

/// Atomically consumes a one-time game login ticket from Valkey.
///
/// # Arguments
///
/// * `ticket` - Login ticket value issued by the API.
///
/// # Returns
///
/// * `Ok(Some(metadata))` when the ticket exists and decodes successfully.
/// * `Ok(None)` when `ticket` is zero or no ticket key exists.
/// * `Err(String)` when Valkey access or metadata decoding fails.
pub fn consume_login_ticket(ticket: u64) -> Result<Option<GameLoginTicketMetadata>, String> {
    if ticket == 0 {
        return Ok(None);
    }

    let mut con = connect()?;
    consume_login_ticket_with_connection(&mut con, ticket)
}

/// Atomically consumes a one-time game login ticket using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `ticket` - Login ticket value issued by the API.
///
/// # Returns
///
/// * `Ok(Some(metadata))` when the ticket exists and decodes successfully.
/// * `Ok(None)` when `ticket` is zero or no ticket key exists.
/// * `Err(String)` when Valkey access or metadata decoding fails.
pub fn consume_login_ticket_with_connection(
    con: &mut redis::Connection,
    ticket: u64,
) -> Result<Option<GameLoginTicketMetadata>, String> {
    if ticket == 0 {
        return Ok(None);
    }

    let key = game_login_ticket_key(ticket);

    // GETDEL reads and deletes atomically, so a ticket can only be used once.
    let value: Option<Vec<u8>> = redis::cmd("GETDEL")
        .arg(&key)
        .query(con)
        .map_err(|err| format!("Failed to consume login ticket: {err}"))?;

    let Some(raw) = value else {
        return Ok(None);
    };

    let metadata = GameLoginTicketMetadata::from_bytes(&raw)
        .map_err(|err| format!("Invalid login ticket metadata: {err}"))?;

    Ok(Some(metadata))
}

/// Loads an account-service character summary from Valkey.
///
/// # Arguments
///
/// * `character_id` - API character id to load.
///
/// # Returns
///
/// * `Ok(Some(CharacterSummary))` when the character hash exists.
/// * `Ok(None)` when no character hash exists.
/// * `Err(String)` when Valkey access or hash parsing fails.
pub fn load_character(character_id: u64) -> Result<Option<CharacterSummary>, String> {
    let mut con = connect()?;
    load_character_with_connection(&mut con, character_id)
}

/// Loads an account-service character summary using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `character_id` - API character id to load.
///
/// # Returns
///
/// * `Ok(Some(CharacterSummary))` when the character hash exists.
/// * `Ok(None)` when no character hash exists.
/// * `Err(String)` when Valkey access or hash parsing fails.
pub fn load_character_with_connection(
    con: &mut redis::Connection,
    character_id: u64,
) -> Result<Option<CharacterSummary>, String> {
    let key = api_character_key(character_id);

    let raw: redis::Value = redis::cmd("HGETALL")
        .arg(&key)
        .query(con)
        .map_err(|err| format!("Failed to load character from Valkey: {err}"))?;

    let character_map: HashMap<String, String> =
        redis::from_redis_value(raw).map_err(|_| "Failed to parse character hash".to_owned())?;

    CharacterSummary::from_hash_map(character_id, &character_map)
}

/// Compact character-selection metadata mirrored from a live gameplay slot to
/// the API's `character:{id}` hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharacterSelectionMetadata {
    /// Current class.
    pub class: Class,
    /// Current sex.
    pub sex: Sex,
    /// Server-authored selection portrait sprite ID.
    pub selection_sprite_id: u16,
    /// Rank index (0–23) derived from `points_tot`.
    pub rank_index: u8,
}

/// Derives character-selection metadata from a live gameplay character slot.
///
/// # Arguments
///
/// * `character` - Live gameplay character whose class, sex, sprite, and rank should be mirrored.
///
/// # Returns
///
/// * `Some(CharacterSelectionMetadata)` when the live character encodes both class and sex.
/// * `None` when the live character does not contain enough metadata to build a selection record.
pub fn derive_character_selection_metadata(
    character: &Character,
) -> Option<CharacterSelectionMetadata> {
    let class = class_from_kindred(character.kindred)?;
    let sex = sex_from_kindred(character.kindred)?;
    let rank_index = points2rank(character.points_tot.max(0) as u32) as u8;
    Some(CharacterSelectionMetadata {
        class,
        sex,
        selection_sprite_id: character.sprite,
        rank_index,
    })
}

/// Writes pre-derived selection metadata fields for an API-side character hash.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `character_id` - API character ID whose `character:{id}` hash should be updated.
/// * `metadata` - Derived class, sex, sprite, and rank fields.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` when updating the hash fails.
pub fn set_character_selection_metadata_with_connection(
    con: &mut redis::Connection,
    character_id: u64,
    metadata: CharacterSelectionMetadata,
) -> Result<(), String> {
    let key = api_character_key(character_id);
    redis::cmd("HSET")
        .arg(&key)
        .arg("class")
        .arg(metadata.class as u32)
        .arg("sex")
        .arg(metadata.sex as u32)
        .arg("selection_sprite_id")
        .arg(metadata.selection_sprite_id)
        .arg("rank_index")
        .arg(metadata.rank_index)
        .query::<()>(con)
        .map_err(|err| format!("Failed to set character selection metadata: {err}"))
}

/// Derives and writes selection metadata for a live gameplay character.
///
/// # Arguments
///
/// * `character_id` - API character ID whose `character:{id}` hash should be updated.
/// * `character` - Live gameplay character whose class, sex, and sprite should be mirrored.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` when the metadata cannot be derived or the Valkey update fails.
pub fn sync_character_selection_metadata(
    character_id: u64,
    character: &Character,
) -> Result<(), String> {
    let mut con = connect()?;
    sync_character_selection_metadata_with_connection(&mut con, character_id, character)
}

/// Derives and writes selection metadata using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `character_id` - API character ID whose `character:{id}` hash should be updated.
/// * `character` - Live gameplay character whose class, sex, and sprite should be mirrored.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` when the metadata cannot be derived or the Valkey update fails.
pub fn sync_character_selection_metadata_with_connection(
    con: &mut redis::Connection,
    character_id: u64,
    character: &Character,
) -> Result<(), String> {
    let metadata = derive_character_selection_metadata(character)
        .ok_or_else(|| "Failed to derive live character selection metadata".to_owned())?;

    set_character_selection_metadata_with_connection(con, character_id, metadata)
}

/// Persists the linked gameplay `server_id` for an API-side character hash and
/// records the reverse `game:char_owner:{server_id}` link.
///
/// # Arguments
///
/// * `character_id` - API character ID whose `character:{id}` hash should be updated.
/// * `server_id` - Internal gameplay slot index stored by the server.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` when connecting to Valkey or updating the hash fails.
pub fn set_character_server_id(character_id: u64, server_id: u32) -> Result<(), String> {
    let mut con = connect()?;
    set_character_server_id_with_connection(&mut con, character_id, server_id)
}

/// Persists the linked gameplay `server_id` using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `character_id` - API character ID whose `character:{id}` hash should be updated.
/// * `server_id` - Internal gameplay slot index stored by the server.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` when updating the hash fails.
pub fn set_character_server_id_with_connection(
    con: &mut redis::Connection,
    character_id: u64,
    server_id: u32,
) -> Result<(), String> {
    let key = api_character_key(character_id);
    redis::pipe()
        .hset(&key, "server_id", server_id)
        .ignore()
        .set(character_slot_owner_key(server_id), character_id)
        .ignore()
        .query::<()>(con)
        .map_err(|err| format!("Failed to set character server_id: {err}"))
}

/// Loads the API character id currently recorded as the owner of a gameplay slot.
///
/// # Arguments
///
/// * `server_id` - Internal gameplay slot index.
///
/// # Returns
///
/// * `Ok(Some(character_id))` when an owner link exists.
/// * `Ok(None)` when the slot has no recorded owner (legacy character or NPC).
/// * `Err(String)` when Valkey access fails.
pub fn load_character_slot_owner(server_id: u32) -> Result<Option<u64>, String> {
    let mut con = connect()?;
    load_character_slot_owner_with_connection(&mut con, server_id)
}

/// Loads the API character id owning a gameplay slot using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `server_id` - Internal gameplay slot index.
///
/// # Returns
///
/// * `Ok(Some(character_id))` when an owner link exists.
/// * `Ok(None)` when the slot has no recorded owner (legacy character or NPC).
/// * `Err(String)` when Valkey access fails.
pub fn load_character_slot_owner_with_connection(
    con: &mut redis::Connection,
    server_id: u32,
) -> Result<Option<u64>, String> {
    con.get(character_slot_owner_key(server_id))
        .map_err(|err| format!("Failed to load character slot owner: {err}"))
}

/// Deletes an API-side character record and its indexes.
///
/// Mirrors `api::pipelines::delete_character`: removes the id from the owning
/// account's `account:{id}:characters` set, releases the `character:name:{lc}`
/// claim when it still points at this character, drops the reverse slot-owner
/// link when it still points at this character, and finally deletes the
/// `character:{id}` hash.
///
/// # Arguments
///
/// * `character_id` - API character ID to delete.
///
/// # Returns
///
/// * `Ok(())` on success (including when the record was already gone).
/// * `Err(String)` when Valkey access fails.
pub fn delete_api_character(character_id: u64) -> Result<(), String> {
    let mut con = connect()?;
    delete_api_character_with_connection(&mut con, character_id)
}

/// Deletes an API-side character record and its indexes using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `character_id` - API character ID to delete.
///
/// # Returns
///
/// * `Ok(())` on success (including when the record was already gone).
/// * `Err(String)` when Valkey access fails.
pub fn delete_api_character_with_connection(
    con: &mut redis::Connection,
    character_id: u64,
) -> Result<(), String> {
    let key = api_character_key(character_id);
    let (account_id, name, server_id): (Option<u64>, Option<String>, Option<u32>) =
        redis::cmd("HMGET")
            .arg(&key)
            .arg("account_id")
            .arg("name")
            .arg("server_id")
            .query(con)
            .map_err(|err| format!("Failed to read character {character_id}: {err}"))?;

    let mut pipe = redis::pipe();
    if let Some(account_id) = account_id {
        pipe.srem(account_characters_set_key(account_id), character_id)
            .ignore();
    }
    pipe.del(&key).ignore();
    pipe.query::<()>(con)
        .map_err(|err| format!("Failed to delete character {character_id}: {err}"))?;

    if let Some(name) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        delete_key_if_value_matches(
            con,
            &character_name_claim_key(&name.to_ascii_lowercase()),
            character_id,
        )?;
    }
    if let Some(server_id) = server_id {
        delete_key_if_value_matches(con, &character_slot_owner_key(server_id), character_id)?;
    }
    Ok(())
}

/// Atomically deletes `key` only when its current value equals `expected`
/// using Valkey 9 `DELIFEQ`.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `key` - Key to conditionally delete.
/// * `expected` - Value the key must hold for the delete to proceed.
///
/// # Returns
///
/// * `Ok(())` whether or not the key was deleted.
/// * `Err(String)` when Valkey access fails.
fn delete_key_if_value_matches(
    con: &mut redis::Connection,
    key: &str,
    expected: u64,
) -> Result<(), String> {
    redis::cmd("DELIFEQ")
        .arg(key)
        .arg(expected)
        .query::<i64>(con)
        .map_err(|err| format!("Failed to conditionally delete {key}: {err}"))?;
    Ok(())
}

/// Removes the API-side character record linked to an erased gameplay slot.
///
/// Called when the server erases a player slot (expiry, invalid data) so the
/// API no longer lists a character whose slot may be recycled by an NPC or
/// another player's new character.
///
/// # Arguments
///
/// * `server_id` - Internal gameplay slot index that was erased.
///
/// # Returns
///
/// * `Ok(Some(character_id))` when a linked API character was deleted.
/// * `Ok(None)` when the slot had no API owner.
/// * `Err(String)` when Valkey access fails.
pub fn erase_character_slot(server_id: u32) -> Result<Option<u64>, String> {
    let mut con = connect()?;
    erase_character_slot_with_connection(&mut con, server_id)
}

/// Removes the API-side character record linked to an erased gameplay slot
/// using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `server_id` - Internal gameplay slot index that was erased.
///
/// # Returns
///
/// * `Ok(Some(character_id))` when a linked API character was deleted.
/// * `Ok(None)` when the slot had no API owner.
/// * `Err(String)` when Valkey access fails.
pub fn erase_character_slot_with_connection(
    con: &mut redis::Connection,
    server_id: u32,
) -> Result<Option<u64>, String> {
    let Some(character_id) = load_character_slot_owner_with_connection(con, server_id)? else {
        return Ok(None);
    };
    delete_api_character_with_connection(con, character_id)?;
    // `delete_api_character_with_connection` only drops the owner link when the hash still pointed
    // here; atomically remove a half-written link without risking a race against a newly assigned
    // slot owner.
    delete_key_if_value_matches(con, &character_slot_owner_key(server_id), character_id)?;
    Ok(Some(character_id))
}

// ---------------------------------------------------------------------------
//  Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use core::traits;
    use core::types::Character;
    use std::ffi::OsString;
    use std::sync::{Mutex, OnceLock};

    /// Global guard to serialize tests that mutate process environment vars.
    fn env_test_guard() -> std::sync::MutexGuard<'static, ()> {
        static ENV_TEST_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
        ENV_TEST_MUTEX
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Save and restore Valkey-related environment variables around a test.
    struct ValkeyEnvScope {
        _guard: std::sync::MutexGuard<'static, ()>,
        mag_valkey_url: Option<OsString>,
        valkey_password: Option<OsString>,
    }

    impl ValkeyEnvScope {
        /// Capture the current Valkey-related environment variables.
        fn capture() -> Self {
            let guard = env_test_guard();
            Self {
                _guard: guard,
                mag_valkey_url: std::env::var_os("MAG_VALKEY_URL"),
                valkey_password: std::env::var_os("VALKEY_PASSWORD"),
            }
        }

        /// Set `MAG_VALKEY_URL` for the current test scope.
        ///
        /// # Arguments
        ///
        /// * `value` - URL value to install.
        fn set_mag_valkey_url(&self, value: &str) {
            // SAFETY: `ValkeyEnvScope` holds the process-wide env mutex for its lifetime.
            unsafe {
                std::env::set_var("MAG_VALKEY_URL", value);
            }
        }

        /// Remove `MAG_VALKEY_URL` for the current test scope.
        fn remove_mag_valkey_url(&self) {
            // SAFETY: `ValkeyEnvScope` holds the process-wide env mutex for its lifetime.
            unsafe {
                std::env::remove_var("MAG_VALKEY_URL");
            }
        }

        /// Set `VALKEY_PASSWORD` for the current test scope.
        ///
        /// # Arguments
        ///
        /// * `value` - Password value to install.
        fn set_valkey_password(&self, value: &str) {
            // SAFETY: `ValkeyEnvScope` holds the process-wide env mutex for its lifetime.
            unsafe {
                std::env::set_var("VALKEY_PASSWORD", value);
            }
        }

        /// Remove `VALKEY_PASSWORD` for the current test scope.
        fn remove_valkey_password(&self) {
            // SAFETY: `ValkeyEnvScope` holds the process-wide env mutex for its lifetime.
            unsafe {
                std::env::remove_var("VALKEY_PASSWORD");
            }
        }
    }

    impl Drop for ValkeyEnvScope {
        fn drop(&mut self) {
            // SAFETY: `ValkeyEnvScope` still holds the process-wide env mutex during drop.
            unsafe {
                match &self.mag_valkey_url {
                    Some(value) => std::env::set_var("MAG_VALKEY_URL", value),
                    None => std::env::remove_var("MAG_VALKEY_URL"),
                }
                match &self.valkey_password {
                    Some(value) => std::env::set_var("VALKEY_PASSWORD", value),
                    None => std::env::remove_var("VALKEY_PASSWORD"),
                }
            }
        }
    }

    /// `MAG_VALKEY_URL` takes precedence over everything else.
    #[test]
    fn mag_valkey_url_takes_precedence() {
        let env_scope = ValkeyEnvScope::capture();
        env_scope.set_mag_valkey_url("redis://custom-host:1234/");
        env_scope.set_valkey_password("should-be-ignored");
        let url = valkey_url();
        assert_eq!(url, "redis://custom-host:1234/");
    }

    /// When only `VALKEY_PASSWORD` is set the URL is constructed with auth
    /// against the default local address.
    #[test]
    fn valkey_password_constructs_authenticated_url() {
        let env_scope = ValkeyEnvScope::capture();
        env_scope.remove_mag_valkey_url();
        env_scope.set_valkey_password("s3cr3t");
        let url = valkey_url();
        assert_eq!(url, "redis://:s3cr3t@127.0.0.1:5556/");
    }

    /// Special and non-ASCII UTF-8 bytes in the password are percent-encoded
    /// byte-by-byte so the URL remains valid.
    #[test]
    fn valkey_password_special_chars_are_percent_encoded() {
        let env_scope = ValkeyEnvScope::capture();
        env_scope.remove_mag_valkey_url();
        env_scope.set_valkey_password("p@ss:w/rd!");
        let url = valkey_url();
        assert_eq!(url, "redis://:p%40ss%3Aw%2Frd%21@127.0.0.1:5556/");

        env_scope.set_valkey_password("café");
        assert_eq!(valkey_url(), "redis://:caf%C3%A9@127.0.0.1:5556/");
    }

    /// When neither variable is set the unauthenticated local fallback is
    /// returned.
    #[test]
    fn unauthenticated_fallback_when_no_env_vars() {
        let env_scope = ValkeyEnvScope::capture();
        env_scope.remove_mag_valkey_url();
        env_scope.remove_valkey_password();
        let url = valkey_url();
        assert_eq!(url, "redis://127.0.0.1:5556/");
    }

    #[test]
    fn derive_character_selection_metadata_uses_live_values() {
        let character = Character {
            kindred: (traits::KIN_ARCHTEMPLAR | traits::KIN_FEMALE) as i32,
            sprite: 8144,
            points_tot: 0,
            ..Character::default()
        };

        let meta = derive_character_selection_metadata(&character).unwrap();
        assert_eq!(meta.class, Class::ArchTemplar);
        assert_eq!(meta.sex, Sex::Female);
        assert_eq!(meta.selection_sprite_id, 8144);
        assert_eq!(meta.rank_index, 0);
    }

    #[test]
    fn derive_character_selection_metadata_requires_class_and_sex_bits() {
        let character = Character {
            kindred: traits::KIN_ARCHTEMPLAR as i32,
            sprite: 8144,
            ..Character::default()
        };

        assert_eq!(derive_character_selection_metadata(&character), None);
    }

    #[test]
    fn derive_character_selection_metadata_rank_index_from_points_tot() {
        let mut character = Character {
            kindred: (traits::KIN_MERCENARY | traits::KIN_MALE) as i32,
            sprite: 0,
            ..Character::default()
        };

        // points_tot = 0 → rank 0 (Private).
        character.points_tot = 0;
        let meta = derive_character_selection_metadata(&character).unwrap();
        assert_eq!(meta.rank_index, 0);

        // points_tot = 50 → rank 1 (Private First Class) per RANK_THRESHOLDS.
        character.points_tot = 50;
        let meta = derive_character_selection_metadata(&character).unwrap();
        assert_eq!(meta.rank_index, 1);
    }
}
