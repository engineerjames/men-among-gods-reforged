//! Background Valkey worker for operations initiated by the game tick loop.
//!
//! The worker owns a persistent `redis::Connection` for blocking Valkey calls
//! and returns owned results through an in-process channel. The game loop
//! remains the sole owner of `GameState`.

pub use super::admin_watcher::AdminStatusKind;
use super::connection::{CharacterSelectionMetadata, ValkeyConn};
use super::{admin_watcher, ban, connection};
use core::account_store::api_character_key;
use core::ban_action_store::{
    STATUS_APPLIED as BAN_STATUS_APPLIED, STATUS_RUNNING as BAN_STATUS_RUNNING,
};
use core::ban_store::{BanRecord, BanTarget};
use core::types::{CharacterSummary, api::GameLoginTicketMetadata};
use core::world_action_store::{
    STATUS_APPLIED as WORLD_STATUS_APPLIED, STATUS_FAILED as WORLD_STATUS_FAILED,
    STATUS_RUNNING as WORLD_STATUS_RUNNING,
};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};

/// Maximum queued Valkey requests buffered ahead of the tick worker.
///
/// Bounding the channel prevents unbounded memory growth and runaway shutdown
/// drain times during a Valkey outage.
const QUEUE_CAPACITY: usize = 1024;

/// Owned data needed to resolve one API login attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginRequest {
    /// Monotonically increasing request identifier assigned by the server.
    pub request_id: u64,
    /// Player slot that initiated the request.
    pub player_id: usize,
    /// Generation of the player slot when the request was submitted.
    pub session_generation: u64,
    /// One-time API login ticket to consume.
    pub ticket: u64,
    /// IPv4 address associated with the connection.
    pub address: u32,
}

/// Data returned after Valkey successfully resolves an API login.
#[derive(Clone, Debug)]
pub struct LoginResolution {
    /// Ticket metadata issued by the API service.
    pub ticket: GameLoginTicketMetadata,
    /// API-side character record selected by the ticket.
    pub character: CharacterSummary,
    /// API character id recorded as owner of `character.server_id`, when the
    /// slot is linked and the reverse link exists (`None` for legacy records).
    pub slot_owner: Option<u64>,
}

/// Reason a login resolution failed in the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginFailureKind {
    /// The ticket was absent or expired.
    TicketMissing,
    /// The API-side character record was absent.
    CharacterMissing,
    /// A durable account, character, or IPv4 ban matched.
    Banned,
    /// Valkey access or decoding failed.
    Valkey,
}

/// Structured failure returned for one login request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginFailure {
    /// Category used by the tick thread to select the client-facing outcome.
    pub kind: LoginFailureKind,
    /// Diagnostic detail suitable for server logs.
    pub message: String,
}

/// Durable ban write submitted by the tick thread.
#[derive(Clone, Debug)]
pub struct BanWriteRequest {
    /// Character slot that issued the command, used for the completion message.
    pub issuer_character: usize,
    /// Durable operation to perform.
    pub action: BanWriteAction,
}

/// Durable ban operation handled by the Valkey worker.
#[derive(Clone, Debug)]
pub enum BanWriteAction {
    /// Store or replace a durable ban record.
    Upsert(BanRecord),
    /// Remove a durable ban record.
    Remove(BanTarget),
}

/// Error returned when the Valkey worker is no longer accepting requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickValkeySendError;

impl fmt::Display for TickValkeySendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Valkey tick worker is unavailable")
    }
}

impl std::error::Error for TickValkeySendError {}

/// Status update for an admin action whose mutation is owned by the tick thread.
pub enum ActionStatusRequest {
    /// Mark a world action as running.
    WorldRunning(core::world_action_store::WorldActionRequest),
    /// Mark a world action as applied.
    WorldApplied {
        /// Original world action request.
        request: core::world_action_store::WorldActionRequest,
        /// Human-readable outcome.
        message: String,
    },
    /// Mark a world action as failed.
    WorldFailed {
        /// Original world action request.
        request: core::world_action_store::WorldActionRequest,
        /// Failure detail.
        message: String,
    },
    /// Mark a live ban action as running.
    BanRunning(core::ban_action_store::BanActionRequest),
    /// Mark a live ban action as applied.
    BanApplied {
        /// Original live ban action request.
        request: core::ban_action_store::BanActionRequest,
        /// Human-readable outcome.
        message: String,
    },
}

/// Result of a durable ban operation.
#[derive(Clone, Debug)]
pub enum BanWriteResult {
    /// Updated ban-store version returned by an upsert.
    Upserted(u64),
    /// Whether a record existed and was removed.
    Removed(bool),
}

/// Request sent to the Valkey worker.
pub enum TickValkeyRequest {
    /// Resolve an API login without touching `GameState`.
    Login(LoginRequest),
    /// Persist the internal gameplay slot for an API character.
    SetCharacterServerId {
        /// API-side character identifier.
        character_id: u64,
        /// Internal server character slot.
        server_id: u32,
    },
    /// Persist selection-screen metadata for an API character.
    SyncCharacterSelectionMetadata {
        /// API-side character identifier.
        character_id: u64,
        /// Pre-derived selection metadata (class, sex, sprite, rank).
        metadata: CharacterSelectionMetadata,
    },
    /// Delete the API character record linked to an erased gameplay slot.
    EraseCharacterSlot {
        /// Internal server character slot that was erased.
        server_id: u32,
    },
    /// Delete an API character record whose gameplay slot no longer belongs to it.
    DeleteApiCharacter {
        /// API-side character identifier.
        character_id: u64,
    },
    /// Persist or remove a durable ban record.
    BanWrite(BanWriteRequest),
    /// Write an admin request's applied status off the tick thread.
    AdminStatus {
        /// Status category.
        kind: AdminStatusKind,
        /// Opaque request identifier.
        request_id: String,
    },
    /// Write a world or live-ban action status off the tick thread.
    ActionStatus(ActionStatusRequest),
    /// Stop the worker after all earlier requests have been received.
    Shutdown,
}

/// Event returned by the Valkey worker.
pub enum TickValkeyEvent {
    /// Result of one login resolution request.
    LoginResolved {
        /// Original request identity used for stale-result checks.
        request: LoginRequest,
        /// Resolution result produced by the worker.
        result: Result<LoginResolution, LoginFailure>,
    },
    /// Completion of an asynchronous write request.
    WriteCompleted {
        /// Human-readable operation label.
        operation: &'static str,
        /// Result returned by Valkey.
        result: Result<(), String>,
    },
    /// Completion of a durable ban operation with its original context.
    BanWriteCompleted {
        /// Original request context.
        request: BanWriteRequest,
        /// Result returned by Valkey.
        result: Result<BanWriteResult, String>,
    },
    /// Completion of an admin applied-status write.
    AdminStatusCompleted {
        /// Request identifier for diagnostics.
        request_id: String,
        /// Result returned by Valkey.
        result: Result<(), String>,
    },
    /// Completion of an admin action status write.
    ActionStatusCompleted {
        /// Request identifier for diagnostics.
        request_id: String,
        /// Result returned by Valkey.
        result: Result<(), String>,
    },
}

/// Cloneable request sender for Valkey work initiated by the tick thread.
///
/// Keeping this sender in `GameState` lets gameplay code enqueue persistence
/// without taking ownership of the `Server` or waiting for Valkey.
#[derive(Clone)]
pub struct TickValkeyClient {
    tx: SyncSender<TickValkeyRequest>,
}

impl TickValkeyClient {
    /// Queue persistence of selection-screen metadata derived from `character`.
    pub fn submit_selection_metadata(
        &self,
        character_id: u64,
        character: &core::types::Character,
    ) -> Result<(), TickValkeySendError> {
        let Some(metadata) = connection::derive_character_selection_metadata(character) else {
            log::warn!(
                "Skipping selection metadata sync for API character {character_id}: unable to derive class/sex"
            );
            return Ok(());
        };
        self.tx
            .try_send(TickValkeyRequest::SyncCharacterSelectionMetadata {
                character_id,
                metadata,
            })
            .map_err(|_| TickValkeySendError)
    }

    /// Queue a durable ban operation.
    pub fn submit_ban_write(&self, request: BanWriteRequest) -> Result<(), Box<BanWriteRequest>> {
        self.tx
            .try_send(TickValkeyRequest::BanWrite(request.clone()))
            .map_err(|_| Box::new(request))
    }

    /// Queue deletion of the API character record linked to an erased slot.
    ///
    /// # Arguments
    ///
    /// * `server_id` - Internal gameplay slot that was erased.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the request was queued.
    /// * `Err(TickValkeySendError)` when the worker has already stopped or is full.
    pub fn submit_erase_character_slot(&self, server_id: u32) -> Result<(), TickValkeySendError> {
        self.tx
            .try_send(TickValkeyRequest::EraseCharacterSlot { server_id })
            .map_err(|_| TickValkeySendError)
    }

    /// Queue deletion of an API character record by id.
    ///
    /// # Arguments
    ///
    /// * `character_id` - API-side character identifier.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the request was queued.
    /// * `Err(TickValkeySendError)` when the worker has already stopped or is full.
    pub fn submit_delete_api_character(
        &self,
        character_id: u64,
    ) -> Result<(), TickValkeySendError> {
        self.tx
            .try_send(TickValkeyRequest::DeleteApiCharacter { character_id })
            .map_err(|_| TickValkeySendError)
    }

    /// Queue an admin applied-status write.
    pub fn submit_admin_status(
        &self,
        kind: AdminStatusKind,
        request_id: String,
    ) -> Result<(), TickValkeySendError> {
        self.tx
            .try_send(TickValkeyRequest::AdminStatus { kind, request_id })
            .map_err(|_| TickValkeySendError)
    }

    /// Queue an admin action status update.
    pub fn submit_action_status(
        &self,
        request: ActionStatusRequest,
    ) -> Result<(), TickValkeySendError> {
        self.tx
            .try_send(TickValkeyRequest::ActionStatus(request))
            .map_err(|_| TickValkeySendError)
    }
}

/// Handle for the Valkey worker used by the server tick loop.
pub struct TickValkeyWorker {
    tx: Option<SyncSender<TickValkeyRequest>>,
    rx: Receiver<TickValkeyEvent>,
    shutting_down: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TickValkeyWorker {
    /// Spawn a worker thread with a private bounded request channel and event channel.
    ///
    /// # Returns
    ///
    /// * A live worker handle.
    ///
    /// # Panics
    ///
    /// Panics if the operating system cannot create the worker thread.
    pub fn spawn() -> Self {
        let (request_tx, request_rx) = mpsc::sync_channel(QUEUE_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let worker_shutdown = Arc::clone(&shutting_down);
        let handle = thread::Builder::new()
            .name("valkey-tick-worker".to_owned())
            .spawn(move || worker_loop(request_rx, event_tx, worker_shutdown))
            .expect("failed to spawn Valkey tick worker");

        Self {
            tx: Some(request_tx),
            rx: event_rx,
            shutting_down,
            handle: Some(handle),
        }
    }

    /// Return a cloneable sender for non-blocking Valkey requests.
    pub fn client(&self) -> TickValkeyClient {
        TickValkeyClient {
            tx: self
                .tx
                .as_ref()
                .expect("TickValkeyWorker::client called after shutdown")
                .clone(),
        }
    }

    /// Queue a login resolution without waiting for Valkey.
    ///
    /// # Arguments
    ///
    /// * `request` - Owned login request to resolve on the worker thread.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the request was queued.
    /// * `Err(request)` when the worker has already stopped or its queue is full.
    pub fn submit_login(&self, request: LoginRequest) -> Result<(), LoginRequest> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(request);
        };
        tx.try_send(TickValkeyRequest::Login(request.clone()))
            .map_err(|_| request)
    }

    /// Queue persistence of an API character's internal server slot.
    ///
    /// # Arguments
    ///
    /// * `character_id` - API-side character identifier.
    /// * `server_id` - Internal gameplay character slot.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the request was queued.
    /// * `Err(TickValkeySendError)` when the worker has already stopped or is full.
    pub fn submit_server_id(
        &self,
        character_id: u64,
        server_id: u32,
    ) -> Result<(), TickValkeySendError> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(TickValkeySendError);
        };
        tx.try_send(TickValkeyRequest::SetCharacterServerId {
            character_id,
            server_id,
        })
        .map_err(|_| TickValkeySendError)
    }

    /// Queue persistence of selection-screen metadata.
    ///
    /// # Arguments
    ///
    /// * `character_id` - API-side character identifier.
    /// * `character` - Gameplay character containing authoritative metadata.
    ///
    /// # Returns
    ///
    /// * `Ok(())` when the request was queued.
    /// * `Err(TickValkeySendError)` when the worker has already stopped or is full.
    pub fn submit_selection_metadata(
        &self,
        character_id: u64,
        character: &core::types::Character,
    ) -> Result<(), TickValkeySendError> {
        self.client()
            .submit_selection_metadata(character_id, character)
    }

    /// Queue a durable ban operation without waiting for Valkey.
    pub fn submit_ban_write(&self, request: BanWriteRequest) -> Result<(), Box<BanWriteRequest>> {
        self.client().submit_ban_write(request)
    }

    /// Queue an admin applied-status write without waiting for Valkey.
    pub fn submit_admin_status(
        &self,
        kind: AdminStatusKind,
        request_id: String,
    ) -> Result<(), TickValkeySendError> {
        self.client().submit_admin_status(kind, request_id)
    }

    /// Queue an admin action status update without waiting for Valkey.
    pub fn submit_action_status(
        &self,
        request: ActionStatusRequest,
    ) -> Result<(), TickValkeySendError> {
        self.client().submit_action_status(request)
    }

    /// Receive one completed worker event without blocking.
    ///
    /// # Returns
    ///
    /// * `Some(event)` when a result is ready.
    /// * `None` when no result is ready or the worker has stopped.
    pub fn try_recv(&self) -> Option<TickValkeyEvent> {
        match self.rx.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Stop the worker and wait for it to finish.
    ///
    /// Shutdown is idempotent and non-blocking on a full channel: sets the
    /// shutdown flag so pending read-only login requests are skipped promptly,
    /// sends a best-effort `Shutdown` sentinel, drops the sender, and joins.
    pub fn shutdown(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(TickValkeyRequest::Shutdown);
        }
        if let Some(handle) = self.handle.take()
            && let Err(error) = handle.join()
        {
            log::error!("Valkey tick worker thread panicked: {error:?}");
        }
    }
}

impl Drop for TickValkeyWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    rx: Receiver<TickValkeyRequest>,
    tx: Sender<TickValkeyEvent>,
    shutting_down: Arc<AtomicBool>,
) {
    let mut con = ValkeyConn::new();

    while let Ok(request) = rx.recv() {
        let is_shutting_down = shutting_down.load(Ordering::SeqCst);
        match request {
            TickValkeyRequest::Login(_) if is_shutting_down => {
                // Skip queued logins during shutdown so the worker exits before
                // Docker's stop_grace_period expires.
                continue;
            }
            TickValkeyRequest::Login(request) => {
                let result = match con.ensure() {
                    Ok(conn) => {
                        let resolved = resolve_login(conn, &request);
                        if matches!(
                            resolved,
                            Err(LoginFailure {
                                kind: LoginFailureKind::Valkey,
                                ..
                            })
                        ) {
                            con.invalidate();
                        }
                        resolved
                    }
                    Err(message) => Err(LoginFailure {
                        kind: LoginFailureKind::Valkey,
                        message,
                    }),
                };
                let event = TickValkeyEvent::LoginResolved {
                    request: request.clone(),
                    result,
                };
                if tx.send(event).is_err() {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::SetCharacterServerId {
                character_id,
                server_id,
            } => {
                let result = con.with_connection(|conn| {
                    connection::set_character_server_id_with_connection(
                        conn,
                        character_id,
                        server_id,
                    )
                });
                if tx
                    .send(TickValkeyEvent::WriteCompleted {
                        operation: "set character server id",
                        result,
                    })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::SyncCharacterSelectionMetadata {
                character_id,
                metadata,
            } => {
                let result = con.with_connection(|conn| {
                    connection::set_character_selection_metadata_with_connection(
                        conn,
                        character_id,
                        metadata,
                    )
                });
                if tx
                    .send(TickValkeyEvent::WriteCompleted {
                        operation: "sync character selection metadata",
                        result,
                    })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::EraseCharacterSlot { server_id } => {
                let result = con
                    .with_connection(|conn| {
                        connection::erase_character_slot_with_connection(conn, server_id)
                    })
                    .map(|deleted| {
                        if let Some(character_id) = deleted {
                            log::info!(
                                "Deleted API character {character_id} linked to erased slot {server_id}"
                            );
                        }
                    });
                if tx
                    .send(TickValkeyEvent::WriteCompleted {
                        operation: "erase character slot",
                        result,
                    })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::DeleteApiCharacter { character_id } => {
                let result = con.with_connection(|conn| {
                    connection::delete_api_character_with_connection(conn, character_id)
                });
                if tx
                    .send(TickValkeyEvent::WriteCompleted {
                        operation: "delete api character",
                        result,
                    })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::BanWrite(request) => {
                let result = con.with_connection(|conn| match &request.action {
                    BanWriteAction::Upsert(record) => {
                        ban::upsert_ban_record_with_connection(conn, record)
                            .map(BanWriteResult::Upserted)
                    }
                    BanWriteAction::Remove(target) => {
                        ban::remove_ban_target_with_connection(conn, target)
                            .map(BanWriteResult::Removed)
                    }
                });
                if tx
                    .send(TickValkeyEvent::BanWriteCompleted { request, result })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::AdminStatus { kind, request_id } => {
                let result = con.with_connection(|conn| {
                    admin_watcher::write_applied_status(conn, kind, &request_id)
                });
                if tx
                    .send(TickValkeyEvent::AdminStatusCompleted { request_id, result })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::ActionStatus(request) => {
                let request_id = action_status_request_id(&request).to_owned();
                let result = con.with_connection(|conn| write_action_status(conn, request));
                if tx
                    .send(TickValkeyEvent::ActionStatusCompleted { request_id, result })
                    .is_err()
                {
                    log::info!("Valkey tick worker: event receiver dropped");
                    return;
                }
            }
            TickValkeyRequest::Shutdown => return,
        }
    }
}

fn action_status_request_id(request: &ActionStatusRequest) -> &str {
    match request {
        ActionStatusRequest::WorldRunning(request)
        | ActionStatusRequest::WorldApplied { request, .. }
        | ActionStatusRequest::WorldFailed { request, .. } => &request.request_id,
        ActionStatusRequest::BanRunning(request)
        | ActionStatusRequest::BanApplied { request, .. } => &request.request_id,
    }
}

fn write_action_status(
    con: &mut redis::Connection,
    request: ActionStatusRequest,
) -> Result<(), String> {
    match request {
        ActionStatusRequest::WorldRunning(request) => {
            admin_watcher::write_world_action_status(con, &request, WORLD_STATUS_RUNNING, "running")
        }
        ActionStatusRequest::WorldApplied { request, message } => {
            admin_watcher::write_world_action_status(con, &request, WORLD_STATUS_APPLIED, &message)
        }
        ActionStatusRequest::WorldFailed { request, message } => {
            admin_watcher::write_world_action_status(con, &request, WORLD_STATUS_FAILED, &message)
        }
        ActionStatusRequest::BanRunning(request) => {
            admin_watcher::write_ban_action_status(con, &request, BAN_STATUS_RUNNING, "running")
        }
        ActionStatusRequest::BanApplied { request, message } => {
            admin_watcher::write_ban_action_status(con, &request, BAN_STATUS_APPLIED, &message)
        }
    }
}

fn resolve_login(
    con: &mut redis::Connection,
    request: &LoginRequest,
) -> Result<LoginResolution, LoginFailure> {
    let ticket = connection::consume_login_ticket_with_connection(con, request.ticket).map_err(
        |message| LoginFailure {
            kind: LoginFailureKind::Valkey,
            message,
        },
    )?;
    let ticket = ticket.ok_or_else(|| LoginFailure {
        kind: LoginFailureKind::TicketMissing,
        message: "API login ticket not found or expired".to_owned(),
    })?;

    let targets = [
        BanTarget::Account {
            account_id: ticket.account_id,
        },
        BanTarget::Character {
            character_id: ticket.character_id,
        },
        BanTarget::Ipv4 {
            address: request.address,
        },
    ];
    let ban_keys: Vec<String> = targets.iter().map(BanTarget::active_key).collect();
    let char_key = api_character_key(ticket.character_id);

    // Pipeline character hash lookup and ban checks into a single round-trip.
    let (raw_char, raw_bans): (redis::Value, Vec<Option<Vec<u8>>>) = redis::pipe()
        .cmd("HGETALL")
        .arg(&char_key)
        .cmd("MGET")
        .arg(&ban_keys)
        .query(con)
        .map_err(|err| LoginFailure {
            kind: LoginFailureKind::Valkey,
            message: format!("Failed to load character and ban records: {err}"),
        })?;

    let character_map: HashMap<String, String> =
        redis::from_redis_value(raw_char).map_err(|_| LoginFailure {
            kind: LoginFailureKind::Valkey,
            message: "Failed to parse character hash".to_owned(),
        })?;
    let character = CharacterSummary::from_hash_map(ticket.character_id, &character_map)
        .map_err(|message| LoginFailure {
            kind: LoginFailureKind::Valkey,
            message,
        })?
        .ok_or_else(|| LoginFailure {
            kind: LoginFailureKind::CharacterMissing,
            message: format!("API character {} not found", ticket.character_id),
        })?;

    let now = ban::now_secs();
    for (target, raw) in targets.iter().zip(raw_bans) {
        let Some(bytes) = raw else {
            continue;
        };
        let record = BanRecord::from_bytes(&bytes).map_err(|error| LoginFailure {
            kind: LoginFailureKind::Valkey,
            message: error.to_string(),
        })?;
        if record.is_active_at(now) {
            return Err(LoginFailure {
                kind: LoginFailureKind::Banned,
                message: format!("login denied by {} ban {}", target.scope(), target.value()),
            });
        }
    }

    let slot_owner = match character.server_id {
        Some(server_id) => connection::load_character_slot_owner_with_connection(con, server_id)
            .map_err(|message| LoginFailure {
                kind: LoginFailureKind::Valkey,
                message,
            })?,
        None => None,
    };

    Ok(LoginResolution {
        ticket,
        character,
        slot_owner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_request_preserves_stale_result_identity() {
        let request = LoginRequest {
            request_id: 7,
            player_id: 3,
            session_generation: 11,
            ticket: 99,
            address: 0x0102_0304,
        };

        let event = TickValkeyEvent::LoginResolved {
            request: request.clone(),
            result: Err(LoginFailure {
                kind: LoginFailureKind::TicketMissing,
                message: "expired".to_owned(),
            }),
        };

        match event {
            TickValkeyEvent::LoginResolved {
                request: returned,
                result: Err(failure),
            } => {
                assert_eq!(returned, request);
                assert_eq!(failure.kind, LoginFailureKind::TicketMissing);
            }
            TickValkeyEvent::LoginResolved { result: Ok(_), .. } => {
                panic!("expected a failed login result")
            }
            TickValkeyEvent::WriteCompleted { .. } => {
                panic!("expected a login result")
            }
            TickValkeyEvent::BanWriteCompleted { .. } => {
                panic!("expected a login result")
            }
            TickValkeyEvent::AdminStatusCompleted { .. } => {
                panic!("expected a login result")
            }
            TickValkeyEvent::ActionStatusCompleted { .. } => {
                panic!("expected a login result")
            }
        }
    }
}
