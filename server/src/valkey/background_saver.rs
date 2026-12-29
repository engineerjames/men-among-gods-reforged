/// Background persistence thread for writing game data to Valkey.
///
/// The main game loop (single-threaded) periodically clones slices of
/// in-memory data and sends them to this background thread via an `mpsc`
/// channel.  The background thread owns a persistent `redis::Connection`
/// and writes the data using pipelined commands.
///
/// # Save rotation
///
/// A full rotation saves all data types over multiple intervals:
///
/// | Cycle | Data                                                      |
/// |-------|-----------------------------------------------------------|
/// | 0     | Characters (all 8,192)                                    |
/// | 1     | Items first half (0 .. MAXITEM/2)                         |
/// | 2     | Items second half (MAXITEM/2 .. MAXITEM)                  |
/// | 3     | Effects + Globals                                          |
/// | 4     | Map first half (linear 0 .. total/2)                      |
/// | 5     | Map second half (linear total/2 .. total)                 |
///
/// At default settings (`SAVE_INTERVAL_TICKS = 4_320`, 36 TPS) each cycle
/// fires every ~2 minutes, so a full rotation ≈ 12 minutes.
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use core::depot::DepotExtraTabs;

use super::{connection, store};

/// Ticks between each background save job.
///
/// At the server's target rate of 36 TPS this corresponds to
/// approximately 2 minutes between save cycles.
pub const SAVE_INTERVAL_TICKS: u32 = 4_320;

/// Number of save cycles in a full rotation.
///
/// A full rotation visits every data type once (characters, items
/// first/second half, small data, map first/second half).  At default
/// settings the full rotation takes approximately 12 minutes.
pub const SAVE_CYCLE_COUNT: u32 = 6;

/// Maximum number of queued jobs buffered ahead of the saver thread.
///
/// Bounding the channel prevents cloned world slices from growing memory
/// unboundedly if Valkey stalls or goes offline.
pub const QUEUE_CAPACITY: usize = 16;

/// A unit of work sent to the background saver thread via
/// [`BackgroundSaver::send`].
///
/// Each variant carries the cloned data needed for one write operation
/// so the game loop can hand off ownership and continue immediately.
#[allow(clippy::large_enum_variant)]
pub enum SaveJob {
    /// Persist all character slots (`game:char:*`) and extra depot tabs (`game:depot_tabs`).
    Characters {
        characters: Vec<core::types::Character>,
        depot_tabs: BTreeMap<u32, DepotExtraTabs>,
    },
    /// Persist a sub-range of item slots (`game:item:*`).
    ///
    /// The `usize` is the absolute starting index used in the key.
    Items(Vec<core::types::Item>, usize),
    /// Persist a sub-range of map tiles (`game:map:*`).
    ///
    /// The `usize` is the absolute starting linear index.
    MapTiles(Vec<core::types::Map>, usize),
    /// Persist the smaller/combined mutable data sets in one batch:
    /// effects and globals.
    SmallData {
        /// All effect slots (`game:effect:*`).
        effects: Vec<core::types::Effect>,
        /// The single global state value (`game:global`).
        globals: core::types::Global,
    },
    /// Persist a complete runtime snapshot and report completion asynchronously.
    RuntimeData {
        /// All map tiles.
        map: Vec<core::types::Map>,
        /// All runtime items.
        items: Vec<core::types::Item>,
        /// All runtime characters.
        characters: Vec<core::types::Character>,
        /// All effects.
        effects: Vec<core::types::Effect>,
        /// Global runtime state.
        globals: core::types::Global,
        /// Per-character extra depot tabs.
        depot_tabs: BTreeMap<u32, DepotExtraTabs>,
        /// Completion channel carrying the request id, message, and result.
        completion: mpsc::Sender<SaveCompletion>,
        /// Admin request identifier.
        request_id: String,
        /// Outcome message to publish after the save succeeds.
        message: String,
    },
    /// Request a synchronous flush — the saver thread will ack via the
    /// provided one-shot channel once the write completes.
    Flush(mpsc::Sender<Result<(), String>>),
    /// Shut down the background thread cleanly.
    Shutdown,
}

/// Completion payload for an asynchronously persisted full snapshot.
pub struct SaveCompletion {
    /// Admin request identifier associated with the snapshot.
    pub request_id: String,
    /// Outcome message produced by the tick-thread mutation.
    pub message: String,
    /// Result of the Valkey write.
    pub result: Result<(), String>,
}

/// Handle for the background saver thread.
///
/// Returned by [`spawn`].  Stores the bounded `mpsc` sender and the thread join
/// handle so the owner can enqueue [`SaveJob`]s and join on shutdown.
pub struct BackgroundSaver {
    tx: Option<mpsc::SyncSender<SaveJob>>,
    handle: Option<JoinHandle<()>>,
}

impl BackgroundSaver {
    /// Enqueue a save job on the background thread without blocking.
    ///
    /// Drops the job with a warning if the bounded queue is full (for example
    /// during a Valkey outage) so the tick thread never stalls and memory stays
    /// bounded.
    ///
    /// # Arguments
    ///
    /// * `job` - The [`SaveJob`] to send.
    pub fn send(&self, job: SaveJob) {
        let Some(tx) = self.tx.as_ref() else {
            log::error!("Failed to send save job to background saver: channel closed");
            return;
        };
        match tx.try_send(job) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                log::warn!(
                    "Background saver queue is full ({QUEUE_CAPACITY} pending); dropping periodic save job"
                );
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                log::error!("Failed to send save job to background saver: channel closed");
            }
        }
    }

    /// Enqueue a save job without blocking and report whether the saver accepted it.
    pub fn send_checked(&self, job: SaveJob) -> Result<(), String> {
        let Some(tx) = self.tx.as_ref() else {
            return Err("background saver channel closed".to_owned());
        };
        tx.try_send(job).map_err(|err| match err {
            mpsc::TrySendError::Full(_) => "background saver queue full".to_owned(),
            mpsc::TrySendError::Disconnected(_) => "background saver channel closed".to_owned(),
        })
    }

    /// Request a synchronous flush: blocks the caller until the
    /// background thread has drained its entire job queue.
    ///
    /// Primarily useful in tests and clean-shutdown paths where you
    /// need to guarantee all queued writes have completed.
    ///
    /// # Returns
    ///
    /// * `Ok(())` once the flush is acknowledged.
    /// * `Err` if the background thread has already exited.
    pub fn flush(&self) -> Result<(), String> {
        let Some(tx) = self.tx.as_ref() else {
            return Err("Background saver flush: channel closed".to_owned());
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        tx.send(SaveJob::Flush(ack_tx))
            .map_err(|_| "Background saver flush: channel closed".to_owned())?;
        ack_rx
            .recv()
            .map_err(|_| "Background saver flush: channel closed".to_owned())?
    }

    /// Signal the background thread to stop and block until it exits.
    ///
    /// Drops the sender so the worker drains any already-queued jobs in FIFO
    /// order and exits without ever blocking on a full bounded channel.
    /// Safe to call multiple times — subsequent calls are no-ops after
    /// the join handle has been consumed.  Also called automatically by
    /// the [`Drop`] implementation.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(SaveJob::Shutdown);
        }
        if let Some(handle) = self.handle.take()
            && let Err(e) = handle.join()
        {
            log::error!("Background saver thread panicked: {e:?}");
        }
    }
}

impl Drop for BackgroundSaver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawn the background saver thread.
///
/// Creates a bounded `mpsc` channel and starts a dedicated thread that
/// listens for [`SaveJob`] messages.  The thread maintains its own
/// [`redis::Connection`] and reconnects automatically on failure.
///
/// # Returns
///
/// * A [`BackgroundSaver`] handle for sending jobs and shutting down.
///
/// # Panics
///
/// Panics if the OS thread cannot be spawned.
pub fn spawn() -> BackgroundSaver {
    let (tx, rx) = mpsc::sync_channel::<SaveJob>(QUEUE_CAPACITY);

    let handle = thread::Builder::new()
        .name("bg-saver".into())
        .spawn(move || {
            saver_thread_main(rx);
        })
        .expect("Failed to spawn background saver thread");

    BackgroundSaver {
        tx: Some(tx),
        handle: Some(handle),
    }
}

// ---------------------------------------------------------------------------
//  Background thread main loop
// ---------------------------------------------------------------------------

/// Make a bounded number of Valkey connection attempts for one save job.
fn connect_for_job() -> Option<redis::Connection> {
    for attempt in 1..=3 {
        match connection::connect() {
            Ok(con) => return Some(con),
            Err(error) => {
                log::error!("Background saver: Valkey connect attempt {attempt}/3 failed: {error}");
                if attempt < 3 {
                    thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }
    None
}

/// Entry point for the background saver thread.
///
/// Blocks on the `mpsc` receiver, processing [`SaveJob`] messages in
/// FIFO order until a [`SaveJob::Shutdown`] is received or the channel
/// is closed.
///
/// # Arguments
///
/// * `rx` - The receiving end of the job channel.
fn saver_thread_main(rx: mpsc::Receiver<SaveJob>) {
    log::info!("Background saver thread started.");
    let mut con: Option<redis::Connection> = None;

    loop {
        let job = match rx.recv() {
            Ok(job) => job,
            Err(_) => {
                log::info!("Background saver: channel closed, shutting down.");
                break;
            }
        };

        if !matches!(&job, SaveJob::Flush(_) | SaveJob::Shutdown) && con.is_none() {
            con = connect_for_job();
        }

        match job {
            SaveJob::Characters {
                characters: data,
                depot_tabs,
            } => {
                let t = std::time::Instant::now();
                if let Some(connection) = con.as_mut() {
                    if let Err(e) = store::save_characters(connection, &data) {
                        log::error!("Background save characters failed: {e}");
                        con = None;
                    } else if let Err(e) = store::save_depot_tabs(connection, &depot_tabs) {
                        log::error!("Background save depot tabs failed: {e}");
                        con = None;
                    } else {
                        log::debug!(
                            "Background save: {} characters + {} depot tab sets in {:.2?}",
                            data.len(),
                            depot_tabs.len(),
                            t.elapsed()
                        );
                    }
                } else {
                    log::warn!("Background save characters skipped: Valkey unavailable");
                }
            }
            SaveJob::Items(data, start_idx) => {
                let t = std::time::Instant::now();
                if let Some(connection) = con.as_mut() {
                    if let Err(e) = store::save_indexed_entities_range(
                        connection,
                        "game:item:",
                        &data,
                        start_idx,
                    ) {
                        log::error!("Background save items failed: {e}");
                        con = None;
                    } else {
                        log::debug!(
                            "Background save: {} items (start {start_idx}) in {:.2?}",
                            data.len(),
                            t.elapsed()
                        );
                    }
                } else {
                    log::warn!("Background save items skipped: Valkey unavailable");
                }
            }
            SaveJob::MapTiles(data, start_linear) => {
                let t = std::time::Instant::now();
                if let Some(connection) = con.as_mut() {
                    if let Err(e) = store::save_map_range(connection, &data, start_linear) {
                        log::error!("Background save map tiles failed: {e}");
                        con = None;
                    } else {
                        log::debug!(
                            "Background save: {} map tiles (start {start_linear}) in {:.2?}",
                            data.len(),
                            t.elapsed()
                        );
                    }
                } else {
                    log::warn!("Background save map tiles skipped: Valkey unavailable");
                }
            }
            SaveJob::SmallData { effects, globals } => {
                let t = std::time::Instant::now();
                if let Some(connection) = con.as_mut() {
                    let effects_result = store::save_effects(connection, &effects);
                    let globals_result = store::save_globals(connection, &globals);
                    if let Err(error) = effects_result {
                        log::error!("Background save effects failed: {error}");
                        con = None;
                    } else if let Err(error) = globals_result {
                        log::error!("Background save globals failed: {error}");
                        con = None;
                    } else {
                        log::debug!("Background save: small data in {:.2?}", t.elapsed());
                    }
                } else {
                    log::warn!("Background save small data skipped: Valkey unavailable");
                }
            }
            SaveJob::RuntimeData {
                map,
                items,
                characters,
                effects,
                globals,
                depot_tabs,
                completion,
                request_id,
                message,
            } => {
                let result = if let Some(connection) = con.as_mut() {
                    store::save_runtime_data(
                        connection,
                        &map,
                        &items,
                        &characters,
                        &effects,
                        &globals,
                        &depot_tabs,
                    )
                } else {
                    Err("Valkey unavailable for full runtime save".to_owned())
                };
                if let Err(error) = &result {
                    log::error!("Background full runtime save failed: {error}");
                    con = None;
                }
                let _ = completion.send(SaveCompletion {
                    request_id,
                    message,
                    result,
                });
            }
            SaveJob::Flush(ack) => {
                // All prior jobs have already been processed (channel is FIFO).
                let _ = ack.send(Ok(()));
            }
            SaveJob::Shutdown => {
                log::info!("Background saver: shutdown requested.");
                break;
            }
        }
    }

    log::info!("Background saver thread exiting.");
}

// ---------------------------------------------------------------------------
//  Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify the save interval constant matches the 2-minute design target
    /// at 36 TPS.
    #[test]
    fn save_interval_matches_design() {
        assert_eq!(SAVE_INTERVAL_TICKS, 4_320);
    }

    /// Verify the rotation has exactly 6 cycles (characters, items×2,
    /// small data, map×2).
    #[test]
    fn save_cycle_count_is_six() {
        assert_eq!(SAVE_CYCLE_COUNT, 6);
    }

    /// `SaveJob::Characters` can be constructed with an empty vec.
    #[test]
    fn save_job_characters_empty() {
        let _job = SaveJob::Characters {
            characters: vec![],
            depot_tabs: BTreeMap::new(),
        };
    }

    /// `SaveJob::Items` carries both the data and the start index.
    #[test]
    fn save_job_items_with_offset() {
        let _job = SaveJob::Items(vec![core::types::Item::default()], 42);
    }

    /// `SaveJob::MapTiles` carries both the data and the start linear index.
    #[test]
    fn save_job_map_tiles_with_offset() {
        let _job = SaveJob::MapTiles(vec![core::types::Map::default()], 100);
    }

    /// `SaveJob::SmallData` can bundle effects and globals.
    #[test]
    fn save_job_small_data_construction() {
        let _job = SaveJob::SmallData {
            effects: vec![core::types::Effect::default()],
            globals: core::types::Global::default(),
        };
    }

    /// Dropping a `BackgroundSaver` before calling `shutdown()` should not
    /// panic — the `Drop` impl calls `shutdown()` internally.
    ///
    /// Note: this test relies on the saver thread attempting to connect to
    /// Valkey.  We bypass `spawn()` and manually wire up the channel so the
    /// thread exits immediately on `Shutdown` without needing a connection.
    #[test]
    fn drop_without_explicit_shutdown_does_not_panic() {
        let (tx, rx) = mpsc::sync_channel::<SaveJob>(QUEUE_CAPACITY);

        let handle = std::thread::Builder::new()
            .name("test-bg-saver".into())
            .spawn(move || {
                // Minimal loop: just wait for shutdown
                while let Ok(job) = rx.recv() {
                    if matches!(job, SaveJob::Shutdown) {
                        break;
                    }
                }
            })
            .unwrap();

        let saver = BackgroundSaver {
            tx: Some(tx),
            handle: Some(handle),
        };

        // Dropping without calling shutdown() — must not panic
        drop(saver);
    }

    /// Calling `shutdown()` twice should not panic.
    #[test]
    fn double_shutdown_does_not_panic() {
        let (tx, rx) = mpsc::sync_channel::<SaveJob>(QUEUE_CAPACITY);

        let handle = std::thread::Builder::new()
            .name("test-bg-saver".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    if matches!(job, SaveJob::Shutdown) {
                        break;
                    }
                }
            })
            .unwrap();

        let mut saver = BackgroundSaver {
            tx: Some(tx),
            handle: Some(handle),
        };

        saver.shutdown();
        saver.shutdown(); // second call is a no-op
    }

    /// A full bounded queue returns an error without blocking the tick thread,
    /// and dropping the saver does not block on a full queue.
    #[test]
    fn send_checked_errors_when_queue_is_full() {
        let (tx, _rx) = mpsc::sync_channel::<SaveJob>(1);
        let saver = BackgroundSaver {
            tx: Some(tx),
            handle: None,
        };

        assert!(
            saver
                .send_checked(SaveJob::Characters {
                    characters: vec![],
                    depot_tabs: BTreeMap::new(),
                })
                .is_ok()
        );
        let err = saver
            .send_checked(SaveJob::Characters {
                characters: vec![],
                depot_tabs: BTreeMap::new(),
            })
            .expect_err("second send should fail when full");
        assert!(err.contains("full"));
    }
}
