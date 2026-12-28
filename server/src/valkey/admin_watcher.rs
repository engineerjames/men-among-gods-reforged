//! Unified background watcher that polls Valkey for admin-issued reloads,
//! live patches, world actions, and live ban actions.
//!
//! All enabled admin queues and request keys are polled on a single thread
//! over one persistent Valkey connection using a pipelined round-trip every
//! [`POLL_INTERVAL`]. Template and text reloads are also read directly on this
//! connection so they do not bounce through the main loop or compete with
//! player logins on the tick Valkey worker.

use core::ban_action_store::{
    self, BAN_ACTION_QUEUE_KEY, BAN_ACTION_STATUS_TTL_SECS, BanActionRequest,
};
use core::character_store::{
    self, CHARACTER_PATCH_QUEUE_KEY, CHARACTER_PATCH_REQUEST_KEY, CharacterPatch,
};
use core::item_store::{self, ITEM_PATCH_QUEUE_KEY, ITEM_PATCH_REQUEST_KEY, ItemPatch};
use core::map_store::{self, MAP_PATCH_QUEUE_KEY, MAP_PATCH_REQUEST_KEY, MapPatch};
use core::template_store::{self, RELOAD_REQUEST_KEY};
use core::text_store::{self, TEXT_RELOAD_REQUEST_KEY};
use core::world_action_store::{
    self, WORLD_ACTION_QUEUE_KEY, WORLD_ACTION_STATUS_TTL_SECS, WorldActionRequest,
};
use redis::{Commands, Value};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Environment variable that disables template and text reload polling.
pub const DISABLE_RELOAD_ENV: &str = "MAG_ADMIN_RELOAD_DISABLED";

/// Environment variable that disables map patch polling.
pub const DISABLE_MAP_PATCH_ENV: &str = "MAG_ADMIN_MAP_PATCH_DISABLED";

/// Environment variable that disables item patch polling.
pub const DISABLE_ITEM_PATCH_ENV: &str = "MAG_ADMIN_ITEM_PATCH_DISABLED";

/// Environment variable that disables character patch polling.
pub const DISABLE_CHAR_PATCH_ENV: &str = "MAG_ADMIN_CHAR_PATCH_DISABLED";

/// Environment variable that disables world action polling.
pub const DISABLE_WORLD_ACTION_ENV: &str = "MAG_ADMIN_WORLD_ACTION_DISABLED";

/// Environment variable that disables live ban action polling.
pub const DISABLE_BAN_ACTION_ENV: &str = "MAG_ADMIN_BAN_ACTION_DISABLED";

/// Base polling interval for patch and action queues.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Number of base intervals between slower reload-key polls (4 × 250ms = 1s).
const SLOW_POLL_STRIDE: u32 = 4;

/// Maximum number of queued patches drained per `LPOP` round-trip.
const PATCH_DRAIN_BATCH: usize = 1024;

/// Maximum number of queued actions drained per `LPOP` round-trip.
const ACTION_DRAIN_BATCH: usize = 64;

/// Status string written when a reload/patch request is queued but not yet applied.
pub const STATUS_PENDING: &str = "pending";

/// Status string written after the tick loop applies a reload/patch request.
pub const STATUS_APPLIED: &str = "applied";

/// Per-status TTL so stale reload/patch status keys self-prune.
const STATUS_TTL_SECS: u64 = 300;

/// Status category written after an admin reload or patch batch is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminStatusKind {
    /// Template reload status.
    Templates,
    /// Text reload status.
    Text,
    /// Map patch status.
    MapPatch,
    /// Item patch status.
    ItemPatch,
    /// Character patch status.
    CharacterPatch,
}

/// Feature toggles determining which admin queues the watcher polls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdminWatcherConfig {
    /// Poll template reload requests (`game:template:reload_request`).
    pub template_reload: bool,
    /// Poll text reload requests (`game:text:reload_request`).
    pub text_reload: bool,
    /// Poll static map patch queue and reload markers.
    pub map_patch: bool,
    /// Poll runtime item patch queue and reload markers.
    pub item_patch: bool,
    /// Poll runtime character patch queue and reload markers.
    pub character_patch: bool,
    /// Poll admin world actions.
    pub world_action: bool,
    /// Poll live ban enforcement actions.
    pub ban_action: bool,
}

impl AdminWatcherConfig {
    /// Resolve watcher flags from process environment variables.
    ///
    /// # Returns
    ///
    /// * Configuration reflecting the `MAG_ADMIN_*_DISABLED` toggles.
    pub fn from_env() -> Self {
        let reload_disabled = env_flag_enabled(DISABLE_RELOAD_ENV);
        let map_patch_disabled = env_flag_enabled(DISABLE_MAP_PATCH_ENV);
        let item_patch_disabled = env_flag_enabled(DISABLE_ITEM_PATCH_ENV);
        let char_patch_disabled = env_flag_enabled(DISABLE_CHAR_PATCH_ENV);
        let world_action_disabled = env_flag_enabled(DISABLE_WORLD_ACTION_ENV);
        let ban_action_disabled = env_flag_enabled(DISABLE_BAN_ACTION_ENV);

        if reload_disabled {
            log::info!(
                "Template and text reload polling disabled via {} env var",
                DISABLE_RELOAD_ENV
            );
        }
        if map_patch_disabled {
            log::info!(
                "Map patch polling disabled via {} env var",
                DISABLE_MAP_PATCH_ENV
            );
        }
        if item_patch_disabled {
            log::info!(
                "Item patch polling disabled via {} env var",
                DISABLE_ITEM_PATCH_ENV
            );
        }
        if char_patch_disabled {
            log::info!(
                "Character patch polling disabled via {} env var",
                DISABLE_CHAR_PATCH_ENV
            );
        }
        if world_action_disabled {
            log::info!(
                "World action polling disabled via {} env var",
                DISABLE_WORLD_ACTION_ENV
            );
        }
        if ban_action_disabled {
            log::info!(
                "Ban action polling disabled via {} env var",
                DISABLE_BAN_ACTION_ENV
            );
        }

        Self {
            template_reload: !reload_disabled,
            text_reload: !reload_disabled,
            map_patch: !map_patch_disabled,
            item_patch: !item_patch_disabled,
            character_patch: !char_patch_disabled,
            world_action: !world_action_disabled,
            ban_action: !ban_action_disabled,
        }
    }

    /// Return whether at least one admin queue is enabled.
    pub fn any_enabled(&self) -> bool {
        self.template_reload
            || self.text_reload
            || self.map_patch
            || self.item_patch
            || self.character_patch
            || self.world_action
            || self.ban_action
    }
}

/// Event emitted by [`AdminWatcher`] to the main tick loop.
#[derive(Debug)]
pub enum AdminEvent {
    /// Reloaded template tables ready to swap into `GameState`.
    TemplatesLoaded {
        /// Identifier the API handed back to the caller.
        request_id: String,
        /// Reloaded item templates, when requested.
        items: Option<Vec<core::types::Item>>,
        /// Reloaded character templates, when requested.
        characters: Option<Vec<core::types::Character>>,
    },
    /// Reloaded bad-word list ready to swap into `GameState`.
    BadWordsLoaded {
        /// Identifier the API handed back to the caller.
        request_id: String,
        /// Reloaded bad-word entries.
        bad_words: Vec<String>,
    },
    /// Apply a single static map-tile patch to `GameState.map`.
    MapPatch(MapPatch),
    /// All map patches preceding this marker have been delivered.
    MapPatchReloadCompleted {
        /// Identifier the API handed back to the caller.
        request_id: String,
    },
    /// Apply a single item patch to `GameState.items`.
    ItemPatch(Box<ItemPatch>),
    /// All item patches preceding this marker have been delivered.
    ItemPatchReloadCompleted {
        /// Identifier the API handed back to the caller.
        request_id: String,
    },
    /// Apply a single character patch to `GameState.characters`.
    CharacterPatch(Box<CharacterPatch>),
    /// All character patches preceding this marker have been delivered.
    CharacterPatchReloadCompleted {
        /// Identifier the API handed back to the caller.
        request_id: String,
    },
    /// Execute a queued admin world action on the tick thread.
    WorldAction(WorldActionRequest),
    /// Execute a queued live ban enforcement action on the tick thread.
    BanAction(BanActionRequest),
}

/// Handle for the unified admin watcher thread.
pub struct AdminWatcher {
    rx: Receiver<AdminEvent>,
    shutdown_tx: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl AdminWatcher {
    /// Spawn the unified admin watcher thread using environment configuration.
    ///
    /// Returns `None` when every admin queue is disabled or if the OS thread
    /// cannot be spawned.
    ///
    /// # Returns
    ///
    /// * `Some(AdminWatcher)` when started.
    /// * `None` when disabled or unable to spawn.
    pub fn spawn() -> Option<Self> {
        Self::spawn_with_config(AdminWatcherConfig::from_env())
    }

    /// Spawn the unified admin watcher with an explicit configuration.
    ///
    /// # Arguments
    ///
    /// * `config` - Queue enablement flags.
    ///
    /// # Returns
    ///
    /// * `Some(AdminWatcher)` when started.
    /// * `None` when all queues are disabled or thread startup fails.
    pub fn spawn_with_config(config: AdminWatcherConfig) -> Option<Self> {
        if !config.any_enabled() {
            log::info!("Admin watcher disabled (all admin queues disabled)");
            return None;
        }

        let (event_tx, event_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let handle = thread::Builder::new()
            .name("admin-watcher".into())
            .spawn(move || watcher_loop(config, event_tx, shutdown_rx))
            .ok()?;

        log::info!("Admin watcher started");
        Some(Self {
            rx: event_rx,
            shutdown_tx: Some(shutdown_tx),
            handle: Some(handle),
        })
    }

    /// Try to receive the next pending admin event without blocking.
    ///
    /// # Returns
    ///
    /// * `Some(event)` when an event is ready.
    /// * `None` when the queue is empty or the watcher has stopped.
    pub fn try_recv(&self) -> Option<AdminEvent> {
        match self.rx.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Wake the watcher immediately and join its thread.
    ///
    /// Shutdown is idempotent.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.handle.take()
            && let Err(error) = handle.join()
        {
            log::error!("Admin watcher thread panicked: {error:?}");
        }
    }
}

impl Drop for AdminWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedTemplateReload {
    request_id: String,
    reload_items: bool,
    reload_characters: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedTextReload {
    request_id: String,
    reload_badwords: bool,
}

#[derive(Clone, Copy, Debug)]
enum PollSlot {
    TemplateReloadRequest,
    TextReloadRequest,
    MapPatchRequest,
    MapPatchQueue,
    ItemPatchRequest,
    ItemPatchQueue,
    CharacterPatchRequest,
    CharacterPatchQueue,
    WorldActionQueue,
    BanActionQueue,
}

fn watcher_loop(
    config: AdminWatcherConfig,
    tx: Sender<AdminEvent>,
    shutdown_rx: Receiver<()>,
) {
    // Connect lazily so the watcher survives a transient Valkey outage.
    let mut con: Option<redis::Connection> = None;
    let mut tick: u32 = 0;

    loop {
        match shutdown_rx.recv_timeout(POLL_INTERVAL) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        tick = tick.wrapping_add(1);
        let poll_slow = tick.is_multiple_of(SLOW_POLL_STRIDE);

        if con.is_none() {
            match super::connection::connect() {
                Ok(connection) => con = Some(connection),
                Err(error) => {
                    log::warn!("admin watcher: valkey connect failed: {error}");
                    continue;
                }
            }
        }

        let conn = con.as_mut().expect("connection just initialized");
        match poll_once(conn, config, poll_slow, &tx) {
            Ok(true) => {}
            Ok(false) => {
                log::info!("admin watcher: receiver dropped, exiting");
                return;
            }
            Err(error) => {
                log::warn!("admin watcher: poll failed: {error}");
                con = None;
            }
        }
    }
}

fn poll_once(
    conn: &mut redis::Connection,
    config: AdminWatcherConfig,
    poll_slow: bool,
    tx: &Sender<AdminEvent>,
) -> Result<bool, String> {
    let mut pipe = redis::pipe();
    let mut slots = Vec::with_capacity(10);

    if poll_slow && config.template_reload {
        pipe.cmd("GETDEL").arg(RELOAD_REQUEST_KEY);
        slots.push(PollSlot::TemplateReloadRequest);
    }
    if poll_slow && config.text_reload {
        pipe.cmd("GETDEL").arg(TEXT_RELOAD_REQUEST_KEY);
        slots.push(PollSlot::TextReloadRequest);
    }
    if config.map_patch {
        pipe.cmd("GETDEL").arg(MAP_PATCH_REQUEST_KEY);
        slots.push(PollSlot::MapPatchRequest);
        pipe.cmd("LPOP")
            .arg(MAP_PATCH_QUEUE_KEY)
            .arg(PATCH_DRAIN_BATCH);
        slots.push(PollSlot::MapPatchQueue);
    }
    if config.item_patch {
        pipe.cmd("GETDEL").arg(ITEM_PATCH_REQUEST_KEY);
        slots.push(PollSlot::ItemPatchRequest);
        pipe.cmd("LPOP")
            .arg(ITEM_PATCH_QUEUE_KEY)
            .arg(PATCH_DRAIN_BATCH);
        slots.push(PollSlot::ItemPatchQueue);
    }
    if config.character_patch {
        pipe.cmd("GETDEL").arg(CHARACTER_PATCH_REQUEST_KEY);
        slots.push(PollSlot::CharacterPatchRequest);
        pipe.cmd("LPOP")
            .arg(CHARACTER_PATCH_QUEUE_KEY)
            .arg(PATCH_DRAIN_BATCH);
        slots.push(PollSlot::CharacterPatchQueue);
    }
    if config.world_action {
        pipe.cmd("LPOP")
            .arg(WORLD_ACTION_QUEUE_KEY)
            .arg(ACTION_DRAIN_BATCH);
        slots.push(PollSlot::WorldActionQueue);
    }
    if config.ban_action {
        pipe.cmd("LPOP")
            .arg(BAN_ACTION_QUEUE_KEY)
            .arg(ACTION_DRAIN_BATCH);
        slots.push(PollSlot::BanActionQueue);
    }

    if slots.is_empty() {
        return Ok(true);
    }

    let values: Vec<Value> = pipe
        .query(conn)
        .map_err(|error| format!("pipeline query failed: {error}"))?;

    let mut map_reload_request_id: Option<String> = None;
    let mut item_reload_request_id: Option<String> = None;
    let mut char_reload_request_id: Option<String> = None;

    for (slot, value) in slots.into_iter().zip(values) {
        match slot {
            PollSlot::TemplateReloadRequest => {
                let raw = decode_optional_string(value, "template reload request")?;
                if let Some(raw) = raw {
                    match parse_template_reload_payload(&raw) {
                        Some(req) => {
                            let status_key = template_store::reload_status_key(&req.request_id);
                            if let Err(error) = conn.set_ex::<_, _, ()>(
                                &status_key,
                                STATUS_PENDING,
                                STATUS_TTL_SECS,
                            ) {
                                log::warn!("admin watcher: template status SET failed: {error}");
                            }
                            let items = if req.reload_items {
                                Some(super::store::load_item_templates(conn)?)
                            } else {
                                None
                            };
                            let characters = if req.reload_characters {
                                Some(super::store::load_character_templates(conn)?)
                            } else {
                                None
                            };
                            if tx
                                .send(AdminEvent::TemplatesLoaded {
                                    request_id: req.request_id,
                                    items,
                                    characters,
                                })
                                .is_err()
                            {
                                return Ok(false);
                            }
                        }
                        None => {
                            log::warn!("admin watcher: unparseable template reload payload: {raw:?}");
                        }
                    }
                }
            }
            PollSlot::TextReloadRequest => {
                let raw = decode_optional_string(value, "text reload request")?;
                if let Some(raw) = raw {
                    match parse_text_reload_payload(&raw) {
                        Some(req) if req.reload_badwords => {
                            let status_key = text_store::text_reload_status_key(&req.request_id);
                            if let Err(error) = conn.set_ex::<_, _, ()>(
                                &status_key,
                                STATUS_PENDING,
                                STATUS_TTL_SECS,
                            ) {
                                log::warn!("admin watcher: text status SET failed: {error}");
                            }
                            let bad_words = super::store::load_bad_words(conn)?;
                            if tx
                                .send(AdminEvent::BadWordsLoaded {
                                    request_id: req.request_id,
                                    bad_words,
                                })
                                .is_err()
                            {
                                return Ok(false);
                            }
                        }
                        Some(_) => {}
                        None => {
                            log::warn!("admin watcher: unparseable text reload payload: {raw:?}");
                        }
                    }
                }
            }
            PollSlot::MapPatchRequest => {
                let raw = decode_optional_string(value, "map patch request")?;
                map_reload_request_id =
                    raw.and_then(|raw| extract_string_field(&raw, "request_id"));
                if let Some(ref request_id) = map_reload_request_id {
                    let status_key = map_store::map_patch_status_key(request_id);
                    if let Err(error) =
                        conn.set_ex::<_, _, ()>(&status_key, STATUS_PENDING, STATUS_TTL_SECS)
                    {
                        log::warn!("admin watcher: map patch status SET failed: {error}");
                    }
                }
            }
            PollSlot::MapPatchQueue => {
                let initial = decode_lpop_batch(value, MAP_PATCH_QUEUE_KEY)?;
                let keep_running = forward_patch_batches(
                    conn,
                    MAP_PATCH_QUEUE_KEY,
                    initial,
                    map_reload_request_id.is_some(),
                    |bytes| match MapPatch::from_bytes(&bytes) {
                        Ok(patch) => Some(AdminEvent::MapPatch(patch)),
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable map patch: {error}");
                            None
                        }
                    },
                    tx,
                )?;
                if !keep_running {
                    return Ok(false);
                }
                if let Some(request_id) = map_reload_request_id.take()
                    && tx
                        .send(AdminEvent::MapPatchReloadCompleted { request_id })
                        .is_err()
                {
                    return Ok(false);
                }
            }
            PollSlot::ItemPatchRequest => {
                let raw = decode_optional_string(value, "item patch request")?;
                item_reload_request_id =
                    raw.and_then(|raw| extract_string_field(&raw, "request_id"));
                if let Some(ref request_id) = item_reload_request_id {
                    let status_key = item_store::item_patch_status_key(request_id);
                    if let Err(error) =
                        conn.set_ex::<_, _, ()>(&status_key, STATUS_PENDING, STATUS_TTL_SECS)
                    {
                        log::warn!("admin watcher: item patch status SET failed: {error}");
                    }
                }
            }
            PollSlot::ItemPatchQueue => {
                let initial = decode_lpop_batch(value, ITEM_PATCH_QUEUE_KEY)?;
                let keep_running = forward_patch_batches(
                    conn,
                    ITEM_PATCH_QUEUE_KEY,
                    initial,
                    item_reload_request_id.is_some(),
                    |bytes| match ItemPatch::from_bytes(&bytes) {
                        Ok(patch) => Some(AdminEvent::ItemPatch(Box::new(patch))),
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable item patch: {error}");
                            None
                        }
                    },
                    tx,
                )?;
                if !keep_running {
                    return Ok(false);
                }
                if let Some(request_id) = item_reload_request_id.take()
                    && tx
                        .send(AdminEvent::ItemPatchReloadCompleted { request_id })
                        .is_err()
                {
                    return Ok(false);
                }
            }
            PollSlot::CharacterPatchRequest => {
                let raw = decode_optional_string(value, "character patch request")?;
                char_reload_request_id =
                    raw.and_then(|raw| extract_string_field(&raw, "request_id"));
                if let Some(ref request_id) = char_reload_request_id {
                    let status_key = character_store::character_patch_status_key(request_id);
                    if let Err(error) =
                        conn.set_ex::<_, _, ()>(&status_key, STATUS_PENDING, STATUS_TTL_SECS)
                    {
                        log::warn!("admin watcher: character patch status SET failed: {error}");
                    }
                }
            }
            PollSlot::CharacterPatchQueue => {
                let initial = decode_lpop_batch(value, CHARACTER_PATCH_QUEUE_KEY)?;
                let keep_running = forward_patch_batches(
                    conn,
                    CHARACTER_PATCH_QUEUE_KEY,
                    initial,
                    char_reload_request_id.is_some(),
                    |bytes| match CharacterPatch::from_bytes(&bytes) {
                        Ok(patch) => Some(AdminEvent::CharacterPatch(Box::new(patch))),
                        Err(error) => {
                            log::warn!(
                                "admin watcher: dropping undecodable character patch: {error}"
                            );
                            None
                        }
                    },
                    tx,
                )?;
                if !keep_running {
                    return Ok(false);
                }
                if let Some(request_id) = char_reload_request_id.take()
                    && tx
                        .send(AdminEvent::CharacterPatchReloadCompleted { request_id })
                        .is_err()
                {
                    return Ok(false);
                }
            }
            PollSlot::WorldActionQueue => {
                let raw_batch = decode_lpop_batch(value, WORLD_ACTION_QUEUE_KEY)?;
                for bytes in raw_batch {
                    match WorldActionRequest::from_bytes(&bytes) {
                        Ok(request) => {
                            if tx.send(AdminEvent::WorldAction(request)).is_err() {
                                return Ok(false);
                            }
                        }
                        Err(error) => log::warn!(
                            "admin watcher: dropping undecodable world action: {error}"
                        ),
                    }
                }
            }
            PollSlot::BanActionQueue => {
                let raw_batch = decode_lpop_batch(value, BAN_ACTION_QUEUE_KEY)?;
                for bytes in raw_batch {
                    match BanActionRequest::from_bytes(&bytes) {
                        Ok(request) => {
                            if tx.send(AdminEvent::BanAction(request)).is_err() {
                                return Ok(false);
                            }
                        }
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable ban action: {error}");
                        }
                    }
                }
            }
        }
    }

    Ok(true)
}

fn forward_patch_batches(
    conn: &mut redis::Connection,
    queue_key: &str,
    initial_batch: Vec<Vec<u8>>,
    drain_fully: bool,
    mut decode: impl FnMut(Vec<u8>) -> Option<AdminEvent>,
    tx: &Sender<AdminEvent>,
) -> Result<bool, String> {
    let mut batch = initial_batch;
    loop {
        let batch_len = batch.len();
        for bytes in batch {
            if let Some(event) = decode(bytes)
                && tx.send(event).is_err()
            {
                return Ok(false);
            }
        }

        if !drain_fully || batch_len < PATCH_DRAIN_BATCH {
            return Ok(true);
        }

        batch = redis::cmd("LPOP")
            .arg(queue_key)
            .arg(PATCH_DRAIN_BATCH)
            .query(conn)
            .map_err(|error| format!("LPOP {queue_key}: {error}"))?;
        if batch.is_empty() {
            return Ok(true);
        }
    }
}

fn decode_optional_string(value: Value, label: &str) -> Result<Option<String>, String> {
    redis::from_redis_value(value).map_err(|error| format!("decode {label}: {error}"))
}

fn decode_lpop_batch(value: Value, key: &str) -> Result<Vec<Vec<u8>>, String> {
    redis::from_redis_value(value).map_err(|error| format!("decode LPOP {key}: {error}"))
}

fn env_flag_enabled(var: &str) -> bool {
    std::env::var(var)
        .map(|value| matches!(value.to_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn parse_template_reload_payload(raw: &str) -> Option<ParsedTemplateReload> {
    let request_id = extract_string_field(raw, "request_id")?;
    let reload_items = raw.contains("\"items\"");
    let reload_characters = raw.contains("\"characters\"");
    if !reload_items && !reload_characters {
        return None;
    }

    Some(ParsedTemplateReload {
        request_id,
        reload_items,
        reload_characters,
    })
}

fn parse_text_reload_payload(raw: &str) -> Option<ParsedTextReload> {
    let request_id = extract_string_field(raw, "request_id")?;
    let reload_badwords = raw.contains("\"badwords\"");
    if !reload_badwords {
        return None;
    }

    Some(ParsedTextReload {
        request_id,
        reload_badwords,
    })
}

/// Extract a non-empty JSON string field from the simple payload written by the API.
fn extract_string_field(raw: &str, field: &str) -> Option<String> {
    let needle = format!("\"{}\":\"", field);
    let start = raw.find(&needle)? + needle.len();
    let rest = &raw[start..];
    let end = rest.find('"')?;
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

/// Write the `applied` status entry for an admin reload or patch request.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `kind` - Reload or patch status namespace.
/// * `request_id` - Identifier the API handed back to the caller.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` on Valkey failure.
pub fn write_applied_status(
    con: &mut redis::Connection,
    kind: AdminStatusKind,
    request_id: &str,
) -> Result<(), String> {
    let key = match kind {
        AdminStatusKind::Templates => template_store::reload_status_key(request_id),
        AdminStatusKind::Text => text_store::text_reload_status_key(request_id),
        AdminStatusKind::MapPatch => map_store::map_patch_status_key(request_id),
        AdminStatusKind::ItemPatch => item_store::item_patch_status_key(request_id),
        AdminStatusKind::CharacterPatch => character_store::character_patch_status_key(request_id),
    };
    let value = format!("{}:{}", STATUS_APPLIED, now_secs());
    con.set_ex::<_, _, ()>(key, value, STATUS_TTL_SECS)
        .map_err(|error| format!("status SET failed: {error}"))
}

/// Write a lifecycle status entry for an admin world action.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `request` - World action request.
/// * `status` - Lifecycle status string (e.g. `running`, `applied`, `failed`).
/// * `message` - Human-readable detail.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` on Valkey failure.
pub fn write_world_action_status(
    con: &mut redis::Connection,
    request: &WorldActionRequest,
    status: &str,
    message: &str,
) -> Result<(), String> {
    let key = world_action_store::world_action_status_key(&request.request_id);
    let value = format_action_status_value(status, request.action.name(), message, now_secs());
    con.set_ex::<_, _, ()>(key, value, WORLD_ACTION_STATUS_TTL_SECS)
        .map_err(|error| format!("world action status SET failed: {error}"))
}

/// Write a lifecycle status entry for a live ban action.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `request` - Live ban action request.
/// * `status` - Lifecycle status string (e.g. `running`, `applied`, `failed`).
/// * `message` - Human-readable detail.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` on Valkey failure.
pub fn write_ban_action_status(
    con: &mut redis::Connection,
    request: &BanActionRequest,
    status: &str,
    message: &str,
) -> Result<(), String> {
    let key = ban_action_store::ban_action_status_key(&request.request_id);
    let value = format_action_status_value(status, request.action.name(), message, now_secs());
    con.set_ex::<_, _, ()>(key, value, BAN_ACTION_STATUS_TTL_SECS)
        .map_err(|error| format!("ban action status SET failed: {error}"))
}

/// Format a pipe-delimited status string stored in Valkey for admin actions.
///
/// # Arguments
///
/// * `status` - Lifecycle status.
/// * `action` - Stable action name.
/// * `message` - Human-readable detail.
/// * `updated_at` - Unix timestamp.
///
/// # Returns
///
/// * Pipe-delimited status value with delimiters sanitized out of `message`.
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn parse_template_reload_extracts_id_and_kinds() {
        let raw = r#"{"request_id":"abc","kinds":["items","characters"],"requested_at":1}"#;
        let req = parse_template_reload_payload(raw).expect("parsed");
        assert_eq!(req.request_id, "abc");
        assert!(req.reload_items);
        assert!(req.reload_characters);

        let items_only = parse_template_reload_payload(
            r#"{"request_id":"x","kinds":["items"],"requested_at":1}"#,
        )
        .expect("items only");
        assert!(items_only.reload_items);
        assert!(!items_only.reload_characters);

        let chars_only = parse_template_reload_payload(
            r#"{"request_id":"y","kinds":["characters"],"requested_at":1}"#,
        )
        .expect("chars only");
        assert!(!chars_only.reload_items);
        assert!(chars_only.reload_characters);

        assert!(
            parse_template_reload_payload(
                r#"{"request_id":"y","kinds":["maps"],"requested_at":1}"#
            )
            .is_none()
        );
        assert!(
            parse_template_reload_payload(r#"{"kinds":["items"],"requested_at":1}"#).is_none()
        );
        assert!(
            parse_template_reload_payload(
                r#"{"request_id":"","kinds":["items"],"requested_at":1}"#
            )
            .is_none()
        );
    }

    #[test]
    fn parse_text_reload_extracts_badwords_kind() {
        let raw = r#"{"request_id":"abc","kinds":["badwords"],"requested_at":1}"#;
        let req = parse_text_reload_payload(raw).expect("parsed");
        assert_eq!(req.request_id, "abc");
        assert!(req.reload_badwords);

        assert!(
            parse_text_reload_payload(r#"{"request_id":"abc","kinds":["motd"],"requested_at":1}"#)
                .is_none()
        );
        assert!(parse_text_reload_payload(r#"{"kinds":["badwords"],"requested_at":1}"#).is_none());
        assert!(
            parse_text_reload_payload(
                r#"{"request_id":"","kinds":["badwords"],"requested_at":1}"#
            )
            .is_none()
        );
    }

    #[test]
    fn extract_string_field_handles_valid_empty_missing_and_unterminated() {
        assert_eq!(
            extract_string_field(r#"{"request_id":"abc123","requested_at":42}"#, "request_id"),
            Some("abc123".into())
        );
        assert_eq!(
            extract_string_field(r#"{"request_id":"","requested_at":0}"#, "request_id"),
            None
        );
        assert_eq!(extract_string_field("{}", "request_id"), None);
        assert_eq!(
            extract_string_field(r#"{"request_id":"abc"#, "request_id"),
            None
        );
    }

    #[test]
    fn format_action_status_value_sanitizes_message() {
        assert_eq!(
            format_action_status_value("failed", "wipe_runtime", "bad|thing\nhere", 42),
            "failed|wipe_runtime|42|bad thing here"
        );
    }

    #[test]
    fn decode_lpop_batch_handles_nil_and_arrays() {
        assert_eq!(decode_lpop_batch(Value::Nil, "k").unwrap(), Vec::<Vec<u8>>::new());
        assert_eq!(
            decode_lpop_batch(
                Value::Array(vec![Value::BulkString(b"ab".to_vec())]),
                "k"
            )
            .unwrap(),
            vec![b"ab".to_vec()]
        );
    }

    #[test]
    fn disabled_config_does_not_spawn_thread() {
        let config = AdminWatcherConfig {
            template_reload: false,
            text_reload: false,
            map_patch: false,
            item_patch: false,
            character_patch: false,
            world_action: false,
            ban_action: false,
        };
        assert!(!config.any_enabled());
        assert!(AdminWatcher::spawn_with_config(config).is_none());
    }

    #[test]
    fn shutdown_wakes_watcher_promptly_and_is_idempotent() {
        let config = AdminWatcherConfig {
            template_reload: true,
            text_reload: false,
            map_patch: false,
            item_patch: false,
            character_patch: false,
            world_action: false,
            ban_action: false,
        };
        let mut watcher = AdminWatcher::spawn_with_config(config).expect("spawn watcher");
        let started = Instant::now();
        watcher.shutdown();
        watcher.shutdown();
        assert!(
            started.elapsed() < POLL_INTERVAL,
            "shutdown should wake recv_timeout immediately instead of sleeping a full poll interval"
        );
    }
}
