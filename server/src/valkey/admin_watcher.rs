//! Unified background watcher that polls Valkey for admin-issued reloads,
//! live patches, world actions, and live ban actions.
//!
//! All admin queues are polled on a single thread over one persistent Valkey
//! connection using a single pipelined `LPOP` round-trip every
//! [`POLL_INTERVAL`]. Template and text reloads are also read directly on this
//! connection so they do not bounce through the main loop or compete with
//! player logins on the tick Valkey worker.

use core::admin_store::{
    ADMIN_RELOAD_QUEUE_KEY, ADMIN_STATUS_TTL_SECS, AdminReloadKind, AdminReloadRequest,
    STATUS_APPLIED, STATUS_FAILED, STATUS_PENDING, format_action_status_value,
};
use core::ban_action_store::{
    self, BAN_ACTION_QUEUE_KEY, BAN_ACTION_STATUS_TTL_SECS, BanActionRequest,
};
use core::character_store::{self, CHARACTER_PATCH_QUEUE_KEY, CharacterPatch};
use core::item_store::{self, ITEM_PATCH_QUEUE_KEY, ItemPatch};
use core::map_store::{self, MAP_PATCH_QUEUE_KEY, MapPatch};
use core::template_store;
use core::text_store;
use core::world_action_store::{
    self, WORLD_ACTION_QUEUE_KEY, WORLD_ACTION_STATUS_TTL_SECS, WorldActionRequest,
};
use redis::{Commands, Value};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::connection::ValkeyConn;

/// Base polling interval for admin reload, patch, and action queues.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Maximum number of queued patches drained per `LPOP` round-trip.
const PATCH_DRAIN_BATCH: usize = 1024;

/// Maximum number of queued reload/action requests drained per `LPOP` round-trip.
const ACTION_DRAIN_BATCH: usize = 64;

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
    /// Spawn the unified admin watcher thread.
    ///
    /// # Returns
    ///
    /// * `Some(AdminWatcher)` when started.
    /// * `None` if the OS thread cannot be spawned.
    pub fn spawn() -> Option<Self> {
        let (event_tx, event_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let handle = thread::Builder::new()
            .name("admin-watcher".into())
            .spawn(move || watcher_loop(event_tx, shutdown_rx))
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

#[derive(Clone, Copy, Debug)]
enum PollSlot {
    ReloadQueue,
    MapPatchQueue,
    ItemPatchQueue,
    CharacterPatchQueue,
    WorldActionQueue,
    BanActionQueue,
}

fn watcher_loop(tx: Sender<AdminEvent>, shutdown_rx: Receiver<()>) {
    // Connect lazily so the watcher survives a transient Valkey outage.
    let mut con = ValkeyConn::new();

    loop {
        match shutdown_rx.recv_timeout(POLL_INTERVAL) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let conn = match con.ensure() {
            Ok(conn) => conn,
            Err(error) => {
                log::warn!("admin watcher: valkey connect failed: {error}");
                continue;
            }
        };

        match poll_once(conn, &tx) {
            Ok(true) => {}
            Ok(false) => {
                log::info!("admin watcher: receiver dropped, exiting");
                return;
            }
            Err(error) => {
                log::warn!("admin watcher: poll failed: {error}");
                con.invalidate();
            }
        }
    }
}

fn poll_once(conn: &mut redis::Connection, tx: &Sender<AdminEvent>) -> Result<bool, String> {
    let mut pipe = redis::pipe();
    let slots = [
        PollSlot::ReloadQueue,
        PollSlot::MapPatchQueue,
        PollSlot::ItemPatchQueue,
        PollSlot::CharacterPatchQueue,
        PollSlot::WorldActionQueue,
        PollSlot::BanActionQueue,
    ];

    pipe.cmd("LPOP")
        .arg(ADMIN_RELOAD_QUEUE_KEY)
        .arg(ACTION_DRAIN_BATCH);
    pipe.cmd("LPOP")
        .arg(MAP_PATCH_QUEUE_KEY)
        .arg(PATCH_DRAIN_BATCH);
    pipe.cmd("LPOP")
        .arg(ITEM_PATCH_QUEUE_KEY)
        .arg(PATCH_DRAIN_BATCH);
    pipe.cmd("LPOP")
        .arg(CHARACTER_PATCH_QUEUE_KEY)
        .arg(PATCH_DRAIN_BATCH);
    pipe.cmd("LPOP")
        .arg(WORLD_ACTION_QUEUE_KEY)
        .arg(ACTION_DRAIN_BATCH);
    pipe.cmd("LPOP")
        .arg(BAN_ACTION_QUEUE_KEY)
        .arg(ACTION_DRAIN_BATCH);

    let values: Vec<Value> = pipe
        .query(conn)
        .map_err(|error| format!("pipeline query failed: {error}"))?;

    let mut map_reload_ids: Vec<String> = Vec::new();
    let mut item_reload_ids: Vec<String> = Vec::new();
    let mut char_reload_ids: Vec<String> = Vec::new();
    let mut deferred_error: Option<String> = None;

    // Drain every already-popped slot from the pipeline even if a follow-up
    // Valkey read fails partway through, so already-popped patches, world
    // actions, and ban actions are never silently dropped.
    for (slot, value) in slots.into_iter().zip(values) {
        match slot {
            PollSlot::ReloadQueue => {
                let raw_batch = match decode_lpop_batch(value, ADMIN_RELOAD_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
                for bytes in raw_batch {
                    let req = match AdminReloadRequest::from_bytes(&bytes) {
                        Ok(req) => req,
                        Err(error) => {
                            log::warn!(
                                "admin watcher: dropping undecodable reload request: {error}"
                            );
                            continue;
                        }
                    };
                    let status_key = req.kind.status_key(&req.request_id);
                    if let Err(error) =
                        conn.set_ex::<_, _, ()>(&status_key, STATUS_PENDING, ADMIN_STATUS_TTL_SECS)
                    {
                        log::warn!("admin watcher: reload status SET {status_key} failed: {error}");
                    }
                    match req.kind {
                        AdminReloadKind::Templates {
                            reload_items,
                            reload_characters,
                        } => {
                            let loaded: Result<_, String> = (|| {
                                let items = if reload_items {
                                    Some(super::store::load_item_templates(conn)?)
                                } else {
                                    None
                                };
                                let characters = if reload_characters {
                                    Some(super::store::load_character_templates(conn)?)
                                } else {
                                    None
                                };
                                Ok((items, characters))
                            })();
                            match loaded {
                                Ok((items, characters)) => {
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
                                Err(error) => {
                                    log::warn!(
                                        "admin watcher: template reload {} failed: {error}",
                                        req.request_id
                                    );
                                    let _ = conn.set_ex::<_, _, ()>(
                                        &status_key,
                                        format!("{STATUS_FAILED}:{}", now_secs()),
                                        ADMIN_STATUS_TTL_SECS,
                                    );
                                    deferred_error.get_or_insert(error);
                                }
                            }
                        }
                        AdminReloadKind::BadWords => match super::store::load_bad_words(conn) {
                            Ok(bad_words) => {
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
                            Err(error) => {
                                log::warn!(
                                    "admin watcher: text reload {} failed: {error}",
                                    req.request_id
                                );
                                let _ = conn.set_ex::<_, _, ()>(
                                    &status_key,
                                    format!("{STATUS_FAILED}:{}", now_secs()),
                                    ADMIN_STATUS_TTL_SECS,
                                );
                                deferred_error.get_or_insert(error);
                            }
                        },
                        AdminReloadKind::MapPatches => map_reload_ids.push(req.request_id),
                        AdminReloadKind::ItemPatches => item_reload_ids.push(req.request_id),
                        AdminReloadKind::CharacterPatches => char_reload_ids.push(req.request_id),
                    }
                }
            }
            PollSlot::MapPatchQueue => {
                let initial = match decode_lpop_batch(value, MAP_PATCH_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
                match forward_patch_batches(
                    conn,
                    MAP_PATCH_QUEUE_KEY,
                    initial,
                    !map_reload_ids.is_empty(),
                    |bytes| match MapPatch::from_bytes(&bytes) {
                        Ok(patch) => Some(AdminEvent::MapPatch(patch)),
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable map patch: {error}");
                            None
                        }
                    },
                    tx,
                ) {
                    Ok(false) => return Ok(false),
                    Ok(true) => {
                        for request_id in map_reload_ids.drain(..) {
                            if tx
                                .send(AdminEvent::MapPatchReloadCompleted { request_id })
                                .is_err()
                            {
                                return Ok(false);
                            }
                        }
                    }
                    Err(error) => {
                        log::warn!("admin watcher: map patch drain failed: {error}");
                        deferred_error.get_or_insert(error);
                    }
                }
            }
            PollSlot::ItemPatchQueue => {
                let initial = match decode_lpop_batch(value, ITEM_PATCH_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
                match forward_patch_batches(
                    conn,
                    ITEM_PATCH_QUEUE_KEY,
                    initial,
                    !item_reload_ids.is_empty(),
                    |bytes| match ItemPatch::from_bytes(&bytes) {
                        Ok(patch) => Some(AdminEvent::ItemPatch(Box::new(patch))),
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable item patch: {error}");
                            None
                        }
                    },
                    tx,
                ) {
                    Ok(false) => return Ok(false),
                    Ok(true) => {
                        for request_id in item_reload_ids.drain(..) {
                            if tx
                                .send(AdminEvent::ItemPatchReloadCompleted { request_id })
                                .is_err()
                            {
                                return Ok(false);
                            }
                        }
                    }
                    Err(error) => {
                        log::warn!("admin watcher: item patch drain failed: {error}");
                        deferred_error.get_or_insert(error);
                    }
                }
            }
            PollSlot::CharacterPatchQueue => {
                let initial = match decode_lpop_batch(value, CHARACTER_PATCH_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
                match forward_patch_batches(
                    conn,
                    CHARACTER_PATCH_QUEUE_KEY,
                    initial,
                    !char_reload_ids.is_empty(),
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
                ) {
                    Ok(false) => return Ok(false),
                    Ok(true) => {
                        for request_id in char_reload_ids.drain(..) {
                            if tx
                                .send(AdminEvent::CharacterPatchReloadCompleted { request_id })
                                .is_err()
                            {
                                return Ok(false);
                            }
                        }
                    }
                    Err(error) => {
                        log::warn!("admin watcher: character patch drain failed: {error}");
                        deferred_error.get_or_insert(error);
                    }
                }
            }
            PollSlot::WorldActionQueue => {
                let raw_batch = match decode_lpop_batch(value, WORLD_ACTION_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
                for bytes in raw_batch {
                    match WorldActionRequest::from_bytes(&bytes) {
                        Ok(request) => {
                            if tx.send(AdminEvent::WorldAction(request)).is_err() {
                                return Ok(false);
                            }
                        }
                        Err(error) => {
                            log::warn!("admin watcher: dropping undecodable world action: {error}");
                        }
                    }
                }
            }
            PollSlot::BanActionQueue => {
                let raw_batch = match decode_lpop_batch(value, BAN_ACTION_QUEUE_KEY) {
                    Ok(batch) => batch,
                    Err(error) => {
                        log::warn!("admin watcher: {error}");
                        deferred_error.get_or_insert(error);
                        continue;
                    }
                };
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

    if let Some(error) = deferred_error {
        return Err(error);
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

fn decode_lpop_batch(value: Value, key: &str) -> Result<Vec<Vec<u8>>, String> {
    redis::from_redis_value(value).map_err(|error| format!("decode LPOP {key}: {error}"))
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
    con.set_ex::<_, _, ()>(key, value, ADMIN_STATUS_TTL_SECS)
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
    fn decode_lpop_batch_handles_nil_and_arrays() {
        assert_eq!(
            decode_lpop_batch(Value::Nil, "k").unwrap(),
            Vec::<Vec<u8>>::new()
        );
        assert_eq!(
            decode_lpop_batch(Value::Array(vec![Value::BulkString(b"ab".to_vec())]), "k").unwrap(),
            vec![b"ab".to_vec()]
        );
    }

    #[test]
    fn shutdown_wakes_watcher_promptly_and_is_idempotent() {
        let mut watcher = AdminWatcher::spawn().expect("spawn watcher");
        let started = Instant::now();
        watcher.shutdown();
        watcher.shutdown();
        assert!(
            started.elapsed() < POLL_INTERVAL,
            "shutdown should wake recv_timeout immediately instead of sleeping a full poll interval"
        );
    }
}
