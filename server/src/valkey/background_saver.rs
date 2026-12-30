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
use std::time::Duration;

use core::character_store::CHARACTER_KEY_PREFIX;
use core::depot::DepotExtraTabs;
use core::item_store::ITEM_KEY_PREFIX;
use core::map_store::{
    MAP_CHUNK_BAND_TILES, MAP_CHUNKS_X, MAP_CHUNKS_Y, encode_map_chunk, gather_chunk, map_chunk_key,
};
use core::world_store::{DEPOT_TABS_KEY, EFFECT_KEY_PREFIX, GLOBALS_KEY};

use super::connection::ValkeyConn;
use super::store;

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
/// Each job carries tens of megabytes of cloned world data, so keeping the
/// bound small prevents large memory spikes if Valkey stalls or goes offline.
pub const QUEUE_CAPACITY: usize = 4;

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

/// Fast, deterministic 64-bit FNV-1a hash used to detect unchanged Valkey blobs.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Per-entity hash cache owned exclusively by the background saver thread.
///
/// Tracks the FNV-1a hash of the last bytes successfully written to Valkey for
/// every indexed entity slot and map chunk so unchanged slots are skipped
/// during periodic rotations, dramatically cutting Valkey writes and AOF growth.
struct DirtyHashCache {
    characters: Vec<Option<u64>>,
    items: Vec<Option<u64>>,
    effects: Vec<Option<u64>>,
    map_chunks: Vec<Option<u64>>,
    depot_tabs: Option<u64>,
    globals: Option<u64>,
}

impl DirtyHashCache {
    fn new() -> Self {
        Self {
            characters: Vec::new(),
            items: Vec::new(),
            effects: Vec::new(),
            map_chunks: vec![None; MAP_CHUNKS_X * MAP_CHUNKS_Y],
            depot_tabs: None,
            globals: None,
        }
    }

    /// Clear all cached hashes (e.g. after an out-of-band full runtime save).
    fn clear(&mut self) {
        self.characters.fill(None);
        self.items.fill(None);
        self.effects.fill(None);
        self.map_chunks.fill(None);
        self.depot_tabs = None;
        self.globals = None;
    }

    /// Collect `(key, bytes)` entries for any element in `entities` whose
    /// encoded bytes differ from the cached hash, along with `(abs_idx, hash)`
    /// updates to commit once the Valkey write succeeds.
    fn collect_dirty_indexed<T: bincode::Encode>(
        slots: &mut Vec<Option<u64>>,
        prefix: &str,
        entities: &[T],
        start_index: usize,
    ) -> Result<(Vec<(String, Vec<u8>)>, Vec<(usize, u64)>), String> {
        let needed = start_index + entities.len();
        if slots.len() < needed {
            slots.resize(needed, None);
        }
        let mut entries = Vec::new();
        let mut updates = Vec::new();
        for (offset, entity) in entities.iter().enumerate() {
            let abs = start_index + offset;
            let bytes = store::encode(entity)?;
            let hash = fnv1a_64(&bytes);
            if slots[abs] != Some(hash) {
                entries.push((format!("{prefix}{abs}"), bytes));
                updates.push((abs, hash));
            }
        }
        Ok((entries, updates))
    }

    fn commit_slots(slots: &mut [Option<u64>], updates: Vec<(usize, u64)>) {
        for (idx, hash) in updates {
            if let Some(slot) = slots.get_mut(idx) {
                *slot = Some(hash);
            }
        }
    }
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
    let mut con = ValkeyConn::new();
    let mut dirty = DirtyHashCache::new();

    loop {
        let job = match rx.recv() {
            Ok(job) => job,
            Err(_) => {
                log::info!("Background saver: channel closed, shutting down.");
                break;
            }
        };

        let connection = if matches!(&job, SaveJob::Flush(_) | SaveJob::Shutdown) {
            None
        } else {
            con.ensure_with_retries(3, Duration::from_millis(100), "Background saver")
        };

        match job {
            SaveJob::Characters {
                characters: data,
                depot_tabs,
            } => {
                let t = std::time::Instant::now();
                if let Some(connection) = connection {
                    let result: Result<(usize, bool), String> = (|| {
                        let (mut entries, updates) = DirtyHashCache::collect_dirty_indexed(
                            &mut dirty.characters,
                            CHARACTER_KEY_PREFIX,
                            &data,
                            0,
                        )?;
                        let depot_bytes = store::encode(&depot_tabs)?;
                        let depot_hash = fnv1a_64(&depot_bytes);
                        let depot_changed = dirty.depot_tabs != Some(depot_hash);
                        if depot_changed {
                            entries.push((DEPOT_TABS_KEY.to_owned(), depot_bytes));
                        }
                        let written = entries.len();
                        if !entries.is_empty() {
                            store::save_key_values(connection, &entries, "characters")?;
                            DirtyHashCache::commit_slots(&mut dirty.characters, updates);
                            if depot_changed {
                                dirty.depot_tabs = Some(depot_hash);
                            }
                        }
                        Ok((written, depot_changed))
                    })();
                    match result {
                        Ok((written, depot_changed)) => {
                            log::debug!(
                                "Background save: {written}/{} characters (depot_changed={depot_changed}) in {:.2?}",
                                data.len(),
                                t.elapsed()
                            );
                        }
                        Err(e) => {
                            log::error!("Background save characters failed: {e}");
                            con.invalidate();
                        }
                    }
                } else {
                    log::warn!("Background save characters skipped: Valkey unavailable");
                }
            }
            SaveJob::Items(data, start_idx) => {
                let t = std::time::Instant::now();
                if let Some(connection) = connection {
                    let result: Result<usize, String> = (|| {
                        let (entries, updates) = DirtyHashCache::collect_dirty_indexed(
                            &mut dirty.items,
                            ITEM_KEY_PREFIX,
                            &data,
                            start_idx,
                        )?;
                        let written = entries.len();
                        if !entries.is_empty() {
                            store::save_key_values(connection, &entries, "items")?;
                            DirtyHashCache::commit_slots(&mut dirty.items, updates);
                        }
                        Ok(written)
                    })();
                    match result {
                        Ok(written) => {
                            log::debug!(
                                "Background save: {written}/{} items (start {start_idx}) in {:.2?}",
                                data.len(),
                                t.elapsed()
                            );
                        }
                        Err(e) => {
                            log::error!("Background save items failed: {e}");
                            con.invalidate();
                        }
                    }
                } else {
                    log::warn!("Background save items skipped: Valkey unavailable");
                }
            }
            SaveJob::MapTiles(data, start_linear) => {
                let t = std::time::Instant::now();
                if let Some(connection) = connection {
                    let result: Result<(usize, usize), String> = (|| {
                        if !start_linear.is_multiple_of(MAP_CHUNK_BAND_TILES)
                            || !data.len().is_multiple_of(MAP_CHUNK_BAND_TILES)
                        {
                            return Err(format!(
                                "Map save range (start {start_linear}, len {}) is not aligned to {MAP_CHUNK_BAND_TILES}-tile chunk bands",
                                data.len()
                            ));
                        }
                        let first_cy = start_linear / MAP_CHUNK_BAND_TILES;
                        let mut entries = Vec::new();
                        let mut updates = Vec::new();
                        let mut total_chunks = 0usize;
                        for (offset, band) in data.chunks_exact(MAP_CHUNK_BAND_TILES).enumerate() {
                            let cy = first_cy + offset;
                            for cx in 0..MAP_CHUNKS_X {
                                total_chunks += 1;
                                let chunk_idx = cy * MAP_CHUNKS_X + cx;
                                let bytes = encode_map_chunk(&gather_chunk(band, cx))
                                    .map_err(|e| e.to_string())?;
                                let hash = fnv1a_64(&bytes);
                                if dirty.map_chunks.get(chunk_idx).copied().flatten() != Some(hash)
                                {
                                    entries.push((map_chunk_key(cx, cy), bytes));
                                    updates.push((chunk_idx, hash));
                                }
                            }
                        }
                        let written = entries.len();
                        if !entries.is_empty() {
                            store::save_key_values(connection, &entries, "map chunks")?;
                            DirtyHashCache::commit_slots(&mut dirty.map_chunks, updates);
                        }
                        Ok((written, total_chunks))
                    })();
                    match result {
                        Ok((written, total_chunks)) => {
                            log::debug!(
                                "Background save: {written}/{total_chunks} map chunks (start {start_linear}) in {:.2?}",
                                t.elapsed()
                            );
                        }
                        Err(e) => {
                            log::error!("Background save map tiles failed: {e}");
                            con.invalidate();
                        }
                    }
                } else {
                    log::warn!("Background save map tiles skipped: Valkey unavailable");
                }
            }
            SaveJob::SmallData { effects, globals } => {
                let t = std::time::Instant::now();
                if let Some(connection) = connection {
                    let result: Result<usize, String> = (|| {
                        let (mut entries, updates) = DirtyHashCache::collect_dirty_indexed(
                            &mut dirty.effects,
                            EFFECT_KEY_PREFIX,
                            &effects,
                            0,
                        )?;
                        let globals_bytes = store::encode(&globals)?;
                        let globals_hash = fnv1a_64(&globals_bytes);
                        let globals_changed = dirty.globals != Some(globals_hash);
                        if globals_changed {
                            entries.push((GLOBALS_KEY.to_owned(), globals_bytes));
                        }
                        let written = entries.len();
                        if !entries.is_empty() {
                            store::save_key_values(connection, &entries, "small data")?;
                            DirtyHashCache::commit_slots(&mut dirty.effects, updates);
                            if globals_changed {
                                dirty.globals = Some(globals_hash);
                            }
                        }
                        Ok(written)
                    })();
                    match result {
                        Ok(written) => {
                            log::debug!(
                                "Background save: {written} small-data keys in {:.2?}",
                                t.elapsed()
                            );
                        }
                        Err(error) => {
                            log::error!("Background save small data failed: {error}");
                            con.invalidate();
                        }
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
                let result = if let Some(connection) = connection {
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
                    con.invalidate();
                } else {
                    // Explicit full save bypassed the hash cache; reset so the
                    // next periodic pass stays consistent.
                    dirty.clear();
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

    #[test]
    fn dirty_hash_cache_skips_unchanged_slots_after_commit() {
        let mut cache = DirtyHashCache::new();
        let items = vec![
            core::types::Item::default(),
            core::types::Item {
                value: 42,
                ..core::types::Item::default()
            },
        ];

        let (entries, updates) =
            DirtyHashCache::collect_dirty_indexed(&mut cache.items, "game:item:", &items, 0)
                .unwrap();
        assert_eq!(entries.len(), 2);
        DirtyHashCache::commit_slots(&mut cache.items, updates);

        let (entries, _) =
            DirtyHashCache::collect_dirty_indexed(&mut cache.items, "game:item:", &items, 0)
                .unwrap();
        assert!(entries.is_empty());

        let mut modified = items;
        modified[1].value = 99;
        let (entries, updates) =
            DirtyHashCache::collect_dirty_indexed(&mut cache.items, "game:item:", &modified, 0)
                .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "game:item:1");
        DirtyHashCache::commit_slots(&mut cache.items, updates);
    }
}
