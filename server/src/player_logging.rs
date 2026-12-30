use std::collections::HashMap;
use std::fmt::{self, Display, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

const MAX_LOG_BYTES: u64 = 100 * 1024 * 1024;
const MAX_ROTATED_LOGS: usize = 5;
const MAX_NAME_BYTES: usize = 96;
const MAX_MESSAGE_BYTES: usize = 4096;

/// Bounded command queue capacity between gameplay callers and the writer thread.
const QUEUE_CAPACITY: usize = 8192;

/// Buffer size for each open player log `BufWriter<File>`.
const BUF_WRITER_CAPACITY: usize = 16 * 1024;

/// Maximum time buffered log lines wait before the writer thread flushes them.
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

static PLAYER_LOGGER: OnceLock<AsyncPlayerLogger> = OnceLock::new();

/// Categorizes an event written to a player audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerLogCategory {
    /// Login and authentication lifecycle event.
    Login,
    /// Logout and disconnect lifecycle event.
    Logout,
    /// Player speech or other communication event.
    Chat,
    /// Player command dispatch event.
    Command,
    /// Skill or spell event.
    Spell,
    /// Gameplay event emitted by the shared gameplay log funnel.
    Gameplay,
}

impl Display for PlayerLogCategory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Login => "LOGIN",
            Self::Logout => "LOGOUT",
            Self::Chat => "CHAT",
            Self::Command => "COMMAND",
            Self::Spell => "SPELL",
            Self::Gameplay => "GAMEPLAY",
        };
        formatter.write_str(value)
    }
}

/// Describes the result of a player audit event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerLogOutcome {
    /// The player action was received but has not completed.
    Attempt,
    /// The player action completed successfully.
    Success,
    /// The player action was refused or could not complete.
    Rejected,
}

impl Display for PlayerLogOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Attempt => "ATTEMPT",
            Self::Success => "SUCCESS",
            Self::Rejected => "REJECTED",
        };
        formatter.write_str(value)
    }
}

enum LogCommand {
    Bind {
        character_slot: usize,
        server_slot: usize,
        api_character_id: u64,
        name: String,
    },
    Unbind {
        character_slot: usize,
    },
    Event {
        timestamp: DateTime<Utc>,
        character_slot: usize,
        category: PlayerLogCategory,
        outcome: PlayerLogOutcome,
        message: String,
        location: &'static std::panic::Location<'static>,
    },
    IdentityEvent {
        timestamp: DateTime<Utc>,
        server_slot: usize,
        api_character_id: u64,
        name: String,
        category: PlayerLogCategory,
        outcome: PlayerLogOutcome,
        message: String,
        location: &'static std::panic::Location<'static>,
    },
    #[cfg(test)]
    Flush(mpsc::Sender<()>),
    Shutdown,
}

struct SenderState {
    tx: Option<SyncSender<LogCommand>>,
    handle: Option<JoinHandle<()>>,
}

struct AsyncPlayerLogger {
    state: Mutex<SenderState>,
    /// Lock-free fast filter so NPC and disconnected-slot `log_event` calls
    /// skip formatting, timestamping, and channel traffic altogether.
    bound_slots: Box<[AtomicBool]>,
    dropped_events: AtomicU64,
}

impl AsyncPlayerLogger {
    fn spawn(
        directory: PathBuf,
        queue_capacity: usize,
        max_log_bytes: u64,
        flush_interval: Duration,
    ) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<LogCommand>(queue_capacity);
        let handle = thread::Builder::new()
            .name("player-logger".into())
            .spawn(move || {
                writer_thread_main(directory, max_log_bytes, flush_interval, rx);
            })?;

        let bound_slots = (0..core::constants::MAXCHARS)
            .map(|_| AtomicBool::new(false))
            .collect::<Vec<_>>()
            .into_boxed_slice();

        Ok(Self {
            state: Mutex::new(SenderState {
                tx: Some(tx),
                handle: Some(handle),
            }),
            bound_slots,
            dropped_events: AtomicU64::new(0),
        })
    }

    fn is_slot_bound(&self, character_slot: usize) -> bool {
        self.bound_slots
            .get(character_slot)
            .is_none_or(|flag| flag.load(Ordering::Relaxed))
    }

    fn try_send(&self, cmd: LogCommand) -> bool {
        let Ok(state) = self.state.lock() else {
            eprintln!("Warning: player logger lock is poisoned");
            return false;
        };
        let Some(tx) = state.tx.as_ref() else {
            return false;
        };

        match tx.try_send(cmd) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                let dropped = self.dropped_events.fetch_add(1, Ordering::Relaxed) + 1;
                if dropped == 1 || dropped.is_multiple_of(1000) {
                    eprintln!(
                        "Warning: player log queue full; dropped {dropped} audit event(s) to avoid blocking the tick thread"
                    );
                }
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    fn bind_player(
        &self,
        character_slot: usize,
        server_slot: usize,
        api_character_id: u64,
        name: &str,
    ) {
        if api_character_id == 0 {
            return;
        }

        let sent = self.try_send(LogCommand::Bind {
            character_slot,
            server_slot,
            api_character_id,
            name: name.to_owned(),
        });
        if sent && let Some(flag) = self.bound_slots.get(character_slot) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn unbind_player(&self, character_slot: usize) {
        if let Some(flag) = self.bound_slots.get(character_slot) {
            flag.store(false, Ordering::Relaxed);
        }
        let _ = self.try_send(LogCommand::Unbind { character_slot });
    }

    fn log_event(
        &self,
        character_slot: usize,
        category: PlayerLogCategory,
        outcome: PlayerLogOutcome,
        message: &str,
        location: &'static std::panic::Location<'static>,
    ) {
        if !self.is_slot_bound(character_slot) {
            return;
        }

        let _ = self.try_send(LogCommand::Event {
            timestamp: Utc::now(),
            character_slot,
            category,
            outcome,
            message: message.to_owned(),
            location,
        });
    }

    fn log_identity_event(
        &self,
        server_slot: usize,
        api_character_id: u64,
        name: &str,
        category: PlayerLogCategory,
        outcome: PlayerLogOutcome,
        message: &str,
        location: &'static std::panic::Location<'static>,
    ) {
        if api_character_id == 0 {
            return;
        }

        let _ = self.try_send(LogCommand::IdentityEvent {
            timestamp: Utc::now(),
            server_slot,
            api_character_id,
            name: name.to_owned(),
            category,
            outcome,
            message: message.to_owned(),
            location,
        });
    }

    #[cfg(test)]
    fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        let sent = {
            let Ok(state) = self.state.lock() else {
                return;
            };
            let Some(tx) = state.tx.as_ref() else {
                return;
            };
            tx.send(LogCommand::Flush(ack_tx)).is_ok()
        };
        if sent {
            let _ = ack_rx.recv();
        }
    }

    fn shutdown(&self) {
        for flag in &self.bound_slots {
            flag.store(false, Ordering::Relaxed);
        }

        let handle = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if let Some(tx) = state.tx.take() {
                let _ = tx.try_send(LogCommand::Shutdown);
            }
            state.handle.take()
        };

        if let Some(handle) = handle
            && let Err(error) = handle.join()
        {
            eprintln!("Warning: player logger thread panicked: {error:?}");
        }

        let dropped = self.dropped_events.load(Ordering::Relaxed);
        if dropped > 0 {
            eprintln!("Warning: player logger dropped {dropped} total audit event(s)");
        }
    }
}

struct PlayerLogManager {
    directory: PathBuf,
    max_log_bytes: u64,
    active_logs: HashMap<usize, ActivePlayerLog>,
    line_buf: String,
    has_dirty: bool,
}

struct ActivePlayerLog {
    api_character_id: u64,
    character_slot: usize,
    name: String,
    server_slot: usize,
    path: PathBuf,
    writer: BufWriter<File>,
    bytes_written: u64,
    dirty: bool,
}

#[derive(Clone, Copy)]
struct PlayerLogEvent<'a> {
    timestamp: DateTime<Utc>,
    api_character_id: u64,
    character_slot: Option<usize>,
    name: &'a str,
    server_slot: usize,
    category: PlayerLogCategory,
    outcome: PlayerLogOutcome,
    message: &'a str,
    location: &'static std::panic::Location<'static>,
}

/// Initializes the server's asynchronous player-log writer thread.
///
/// The logger is process-global because gameplay event helpers do not all have
/// mutable access to `GameState`. Calling this more than once is harmless.
///
/// # Arguments
///
/// * `directory` - Directory containing active and rotated player logs.
///
/// # Returns
///
/// * An I/O error if the directory cannot be created or the writer thread
///   cannot be spawned.
pub fn initialize(directory: impl AsRef<Path>) -> io::Result<()> {
    let directory = directory.as_ref().to_path_buf();
    fs::create_dir_all(&directory)?;
    if PLAYER_LOGGER.get().is_some() {
        return Ok(());
    }

    let logger =
        AsyncPlayerLogger::spawn(directory, QUEUE_CAPACITY, MAX_LOG_BYTES, FLUSH_INTERVAL)?;
    if let Err(unused) = PLAYER_LOGGER.set(logger) {
        unused.shutdown();
    }
    Ok(())
}

/// Associates a runtime character with its stable API identity.
///
/// Queues opening/reconciling the log file on the background writer thread so
/// directory scans and file opens never block the game tick thread.
///
/// # Arguments
///
/// * `character_slot` - Runtime character slot used by gameplay code.
/// * `server_slot` - Runtime server connection slot included in event records.
/// * `api_character_id` - Stable API character identifier used in filenames.
/// * `name` - Current character name used in the filename and event records.
pub fn bind_player(character_slot: usize, server_slot: usize, api_character_id: u64, name: &str) {
    if let Some(logger) = PLAYER_LOGGER.get() {
        logger.bind_player(character_slot, server_slot, api_character_id, name);
    }
}

/// Removes a runtime character's active player-log binding.
///
/// # Arguments
///
/// * `character_slot` - Runtime character slot to unbind.
pub fn unbind_player(character_slot: usize) {
    if let Some(logger) = PLAYER_LOGGER.get() {
        logger.unbind_player(character_slot);
    }
}

/// Appends a categorized event to a bound player's log.
///
/// Events for NPCs, disconnected characters, or uninitialized test state are
/// intentionally ignored; those records remain available through the main log.
///
/// # Arguments
///
/// * `character_slot` - Runtime character slot associated with the event.
/// * `category` - Typed audit category such as [`PlayerLogCategory::Chat`] or
///   [`PlayerLogCategory::Spell`].
/// * `outcome` - Typed outcome such as [`PlayerLogOutcome::Attempt`],
///   [`PlayerLogOutcome::Success`], or [`PlayerLogOutcome::Rejected`].
/// * `message` - Human-readable event detail.
#[track_caller]
pub fn log_event(
    character_slot: usize,
    category: PlayerLogCategory,
    outcome: PlayerLogOutcome,
    message: &str,
) {
    let Some(logger) = PLAYER_LOGGER.get() else {
        return;
    };
    let location = std::panic::Location::caller();
    logger.log_event(character_slot, category, outcome, message, location);
}

/// Records an event when the API identity is known but no runtime character
/// slot is available, such as a rejected version or character validation.
///
/// # Arguments
///
/// * `server_slot` - Runtime server connection slot.
/// * `api_character_id` - Stable API character identifier.
/// * `name` - Character name supplied by the API.
/// * `category` - Stable audit category.
/// * `outcome` - Event outcome.
/// * `message` - Human-readable event detail.
#[track_caller]
pub fn log_identity_event(
    server_slot: usize,
    api_character_id: u64,
    name: &str,
    category: PlayerLogCategory,
    outcome: PlayerLogOutcome,
    message: &str,
) {
    let Some(logger) = PLAYER_LOGGER.get() else {
        return;
    };
    let location = std::panic::Location::caller();
    logger.log_identity_event(
        server_slot,
        api_character_id,
        name,
        category,
        outcome,
        message,
        location,
    );
}

/// Flushes and stops the background player-log writer thread.
///
/// Safe to call multiple times or when [`initialize`] was never called.
pub fn shutdown() {
    if let Some(logger) = PLAYER_LOGGER.get() {
        logger.shutdown();
    }
}

fn writer_thread_main(
    directory: PathBuf,
    max_log_bytes: u64,
    flush_interval: Duration,
    rx: Receiver<LogCommand>,
) {
    let mut manager = PlayerLogManager::new(directory, max_log_bytes);
    let mut next_flush_at: Option<Instant> = None;

    loop {
        let cmd = match next_flush_at {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    manager.flush_dirty();
                    next_flush_at = None;
                    continue;
                }
                match rx.recv_timeout(deadline.saturating_duration_since(now)) {
                    Ok(cmd) => cmd,
                    Err(RecvTimeoutError::Timeout) => {
                        manager.flush_dirty();
                        next_flush_at = None;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            },
        };

        if !manager.handle_command(cmd) {
            break;
        }

        if manager.has_dirty {
            next_flush_at.get_or_insert_with(|| Instant::now() + flush_interval);
        } else {
            next_flush_at = None;
        }
    }

    manager.flush_dirty();
}

impl PlayerLogManager {
    fn new(directory: PathBuf, max_log_bytes: u64) -> Self {
        Self {
            directory,
            max_log_bytes,
            active_logs: HashMap::new(),
            line_buf: String::with_capacity(512),
            has_dirty: false,
        }
    }

    /// Processes one command. Returns `false` when the thread should exit.
    fn handle_command(&mut self, cmd: LogCommand) -> bool {
        match cmd {
            LogCommand::Bind {
                character_slot,
                server_slot,
                api_character_id,
                name,
            } => {
                if let Err(error) =
                    self.bind_player(character_slot, server_slot, api_character_id, &name)
                {
                    eprintln!("Warning: could not bind player log: {error}");
                }
                true
            }
            LogCommand::Unbind { character_slot } => {
                if let Some(mut active_log) = self.active_logs.remove(&character_slot)
                    && let Err(error) = active_log.flush()
                {
                    eprintln!("Warning: could not flush player log on unbind: {error}");
                }
                self.recompute_dirty();
                true
            }
            LogCommand::Event {
                timestamp,
                character_slot,
                category,
                outcome,
                message,
                location,
            } => {
                if let Some(active_log) = self.active_logs.get_mut(&character_slot) {
                    let event = PlayerLogEvent {
                        timestamp,
                        api_character_id: active_log.api_character_id,
                        character_slot: Some(active_log.character_slot),
                        name: &active_log.name,
                        server_slot: active_log.server_slot,
                        category,
                        outcome,
                        message: &message,
                        location,
                    };
                    format_event_line(&mut self.line_buf, event);
                    if let Err(error) = active_log.write_line(&self.line_buf, self.max_log_bytes) {
                        eprintln!("Warning: could not write player log: {error}");
                    } else {
                        self.has_dirty = true;
                    }
                }
                true
            }
            LogCommand::IdentityEvent {
                timestamp,
                server_slot,
                api_character_id,
                name,
                category,
                outcome,
                message,
                location,
            } => {
                let event = PlayerLogEvent {
                    timestamp,
                    api_character_id,
                    character_slot: None,
                    name: &name,
                    server_slot,
                    category,
                    outcome,
                    message: &message,
                    location,
                };
                if let Err(error) = self.write_identity_event(event) {
                    eprintln!("Warning: could not write player identity log: {error}");
                }
                true
            }
            #[cfg(test)]
            LogCommand::Flush(ack) => {
                self.flush_dirty();
                let _ = ack.send(());
                true
            }
            LogCommand::Shutdown => {
                self.flush_dirty();
                false
            }
        }
    }

    fn flush_dirty(&mut self) {
        if !self.has_dirty {
            return;
        }
        for active_log in self.active_logs.values_mut() {
            if active_log.dirty
                && let Err(error) = active_log.flush()
            {
                eprintln!("Warning: could not flush player log: {error}");
            }
        }
        self.has_dirty = false;
    }

    fn recompute_dirty(&mut self) {
        self.has_dirty = self.active_logs.values().any(|log| log.dirty);
    }

    fn bind_player(
        &mut self,
        character_slot: usize,
        server_slot: usize,
        api_character_id: u64,
        name: &str,
    ) -> io::Result<()> {
        if let Some(mut previous) = self.active_logs.remove(&character_slot) {
            let _ = previous.flush();
        }

        let sanitized_name = sanitize_name(name);
        let path = self.log_path(api_character_id, &sanitized_name);
        reconcile_name_history(&self.directory, api_character_id, &path)?;
        let file = open_append(&path)?;
        let bytes_written = file.metadata()?.len();

        self.active_logs.insert(
            character_slot,
            ActivePlayerLog {
                api_character_id,
                character_slot,
                name: sanitized_name,
                server_slot,
                path,
                writer: BufWriter::with_capacity(BUF_WRITER_CAPACITY, file),
                bytes_written,
                dirty: false,
            },
        );
        self.recompute_dirty();
        Ok(())
    }

    fn write_identity_event(&mut self, event: PlayerLogEvent<'_>) -> io::Result<()> {
        let sanitized_name = sanitize_name(event.name);
        let path = self.log_path(event.api_character_id, &sanitized_name);
        reconcile_name_history(&self.directory, event.api_character_id, &path)?;
        let mut file = open_append(&path)?;
        let current_len = file.metadata()?.len();

        format_event_line(
            &mut self.line_buf,
            PlayerLogEvent {
                name: &sanitized_name,
                ..event
            },
        );

        if current_len.saturating_add(self.line_buf.len() as u64) > self.max_log_bytes {
            file.flush()?;
            rotate_file(&path)?;
            file = open_append(&path)?;
        }

        file.write_all(self.line_buf.as_bytes())?;
        file.flush()
    }

    fn log_path(&self, api_character_id: u64, name: &str) -> PathBuf {
        self.directory
            .join(format!("{}_{}.log", api_character_id, name))
    }
}

impl ActivePlayerLog {
    fn write_line(&mut self, line: &str, max_log_bytes: u64) -> io::Result<()> {
        let line_len = line.len() as u64;
        if self.bytes_written.saturating_add(line_len) > max_log_bytes {
            self.writer.flush()?;
            rotate_file(&self.path)?;
            let new_file = open_append(&self.path)?;
            self.writer = BufWriter::with_capacity(BUF_WRITER_CAPACITY, new_file);
            self.bytes_written = 0;
        }

        self.writer.write_all(line.as_bytes())?;
        self.bytes_written = self.bytes_written.saturating_add(line_len);
        self.dirty = true;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()?;
        self.dirty = false;
        Ok(())
    }
}

fn format_event_line(out: &mut String, event: PlayerLogEvent<'_>) {
    out.clear();
    let _ = write!(out, "{} ", event.timestamp.format("%Y-%m-%dT%H:%M:%S%.f"));
    push_source_location(out, event.location);
    let _ = write!(out, " [{}][{}] - ", event.category, event.outcome);
    push_escaped_field(out, event.message, Some(MAX_MESSAGE_BYTES));
    let _ = write!(
        out,
        " (api_character_id={} character_slot=",
        event.api_character_id
    );
    match event.character_slot {
        Some(slot) => {
            let _ = write!(out, "{slot}");
        }
        None => out.push_str("unknown"),
    }
    let _ = write!(out, " server_slot={} name=\"", event.server_slot);
    push_escaped_field(out, event.name, None);
    out.push_str("\")\n");
}

fn push_source_location(out: &mut String, location: &'static std::panic::Location<'static>) {
    let raw = location.file();
    if !raw.contains('\\') {
        if let Some((_, suffix)) = raw.rsplit_once("/server/") {
            out.push_str("server/");
            out.push_str(suffix);
        } else {
            out.push_str(raw);
        }
    } else {
        let normalized = raw.replace('\\', "/");
        if let Some((_, suffix)) = normalized.rsplit_once("/server/") {
            out.push_str("server/");
            out.push_str(suffix);
        } else {
            out.push_str(&normalized);
        }
    }
    let _ = write!(out, ":{}", location.line());
}

fn open_append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

fn rotate_file(path: &Path) -> io::Result<()> {
    for index in (0..MAX_ROTATED_LOGS.saturating_sub(1)).rev() {
        let source = rotated_path(path, index);
        let destination = rotated_path(path, index + 1);
        if source.exists() {
            replace_file(&source, &destination)?;
        }
    }

    if path.exists() {
        replace_file(path, &rotated_path(path, 0))?;
    }
    Ok(())
}

fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    if destination.exists() {
        fs::remove_file(destination)?;
    }
    fs::rename(source, destination)
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.{}", path.display(), index))
}

fn reconcile_name_history(
    directory: &Path,
    api_character_id: u64,
    current_path: &Path,
) -> io::Result<()> {
    if current_path.exists() {
        return Ok(());
    }

    let prefix = format!("{}_", api_character_id);
    let mut candidates = fs::read_dir(directory)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".log"))
        })
        .collect::<Vec<_>>();
    candidates.sort();

    if let Some(previous_path) = candidates.into_iter().next() {
        replace_file(&previous_path, current_path)?;
        for index in 0..MAX_ROTATED_LOGS {
            let previous_archive = rotated_path(&previous_path, index);
            if previous_archive.exists() {
                replace_file(&previous_archive, &rotated_path(current_path, index))?;
            }
        }
    }
    Ok(())
}

fn sanitize_name(name: &str) -> String {
    let mut sanitized = String::new();
    for character in name.chars() {
        if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
            sanitized.push(character);
        } else {
            sanitized.push('_');
        }
    }

    let mut bytes = sanitized.len();
    while bytes > MAX_NAME_BYTES {
        sanitized.pop();
        bytes = sanitized.len();
    }

    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "unknown".to_owned()
    } else {
        sanitized
    }
}

fn push_escaped_field(out: &mut String, value: &str, max_chars: Option<usize>) {
    let iter = value.chars();
    let mut count = 0usize;
    for character in iter {
        if let Some(limit) = max_chars
            && count >= limit
        {
            break;
        }
        count += 1;
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            character if character.is_control() => out.push(' '),
            character => out.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{
        AsyncPlayerLogger, MAX_LOG_BYTES, PlayerLogCategory, PlayerLogOutcome, sanitize_name,
    };

    fn unique_test_dir(tag: &str) -> PathBuf {
        let unique_id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "mag-player-log-test-{tag}-{}-{unique_id}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).expect("test log directory should be creatable");
        directory
    }

    #[test]
    fn sanitize_name_removes_path_and_control_characters() {
        assert_eq!(sanitize_name("../mage/name\n"), ".._mage_name_");
    }

    #[test]
    fn sanitize_name_truncates_without_panicking_on_unicode() {
        let name = "é".repeat(100);
        let sanitized = sanitize_name(&name);
        assert!(sanitized.len() <= super::MAX_NAME_BYTES);
        assert!(sanitized.is_char_boundary(sanitized.len()));
    }

    #[test]
    fn sanitize_name_uses_fallback_for_empty_names() {
        assert_eq!(sanitize_name(""), "unknown");
        assert_eq!(sanitize_name(".."), "unknown");
    }

    #[test]
    fn event_preserves_distinct_identity_fields_and_enum_values() {
        let directory = unique_test_dir("fields");
        let logger = AsyncPlayerLogger::spawn(
            directory.clone(),
            64,
            MAX_LOG_BYTES,
            Duration::from_millis(50),
        )
        .expect("spawn async player logger");

        logger.bind_player(12, 1, 77, "Ashrune");
        logger.log_event(
            12,
            PlayerLogCategory::Login,
            PlayerLogOutcome::Success,
            "login completed",
            std::panic::Location::caller(),
        );
        logger.shutdown();

        let path = directory.join("77_Ashrune.log");
        let line = std::fs::read_to_string(&path).expect("test log should be readable");
        assert!(line.contains("[LOGIN][SUCCESS] - login completed"));
        assert!(
            line.contains("(api_character_id=77 character_slot=12 server_slot=1 name=\"Ashrune\")")
        );
        assert!(line.contains("server/src/player_logging.rs:"));
        assert!(line.contains("T") && !line.contains("-06:00"));

        std::fs::remove_dir_all(directory).expect("test log directory should be removable");
    }

    #[test]
    fn periodic_flush_persists_buffered_events_without_explicit_shutdown() {
        let directory = unique_test_dir("periodic");
        let logger = AsyncPlayerLogger::spawn(
            directory.clone(),
            64,
            MAX_LOG_BYTES,
            Duration::from_millis(30),
        )
        .expect("spawn async player logger");

        logger.bind_player(5, 2, 101, "Kael");
        logger.log_event(
            5,
            PlayerLogCategory::Chat,
            PlayerLogOutcome::Success,
            "hello world",
            std::panic::Location::caller(),
        );

        let path = directory.join("101_Kael.log");
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut contents = String::new();
        while std::time::Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(&path)
                && text.contains("hello world")
            {
                contents = text;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            contents.contains("[CHAT][SUCCESS] - hello world"),
            "periodic flush should have written buffered line"
        );
        logger.shutdown();
        std::fs::remove_dir_all(directory).expect("test log directory should be removable");
    }

    #[test]
    fn rotates_using_in_memory_byte_counter_without_losing_buffered_lines() {
        let directory = unique_test_dir("rotate");
        // Small threshold so the second line triggers rotation cleanly.
        let logger =
            AsyncPlayerLogger::spawn(directory.clone(), 64, 180, Duration::from_millis(500))
                .expect("spawn async player logger");

        logger.bind_player(8, 3, 202, "Lyra");
        for idx in 0..3 {
            logger.log_event(
                8,
                PlayerLogCategory::Spell,
                PlayerLogOutcome::Attempt,
                &format!("cast fireball #{idx}"),
                std::panic::Location::caller(),
            );
        }
        logger.flush();
        logger.shutdown();

        let active =
            std::fs::read_to_string(directory.join("202_Lyra.log")).expect("active log readable");
        let archive0 = std::fs::read_to_string(directory.join("202_Lyra.log.0"))
            .expect("first rotated archive readable");
        let archive1 = std::fs::read_to_string(directory.join("202_Lyra.log.1"))
            .expect("second rotated archive readable");

        assert!(archive1.contains("cast fireball #0"));
        assert!(archive0.contains("cast fireball #1"));
        assert!(active.contains("cast fireball #2"));

        std::fs::remove_dir_all(directory).expect("test log directory should be removable");
    }

    #[test]
    fn unbound_slots_are_ignored_and_rebind_reconciles_name_history() {
        let directory = unique_test_dir("reconcile");
        let old_path = directory.join("303_OldName.log");
        std::fs::write(&old_path, "prior session line\n").expect("seed prior log");

        let logger = AsyncPlayerLogger::spawn(
            directory.clone(),
            64,
            MAX_LOG_BYTES,
            Duration::from_millis(50),
        )
        .expect("spawn async player logger");

        // Unbound slot 9 is dropped immediately on the caller thread.
        logger.log_event(
            9,
            PlayerLogCategory::Gameplay,
            PlayerLogOutcome::Success,
            "should be ignored",
            std::panic::Location::caller(),
        );

        logger.bind_player(9, 4, 303, "NewName");
        logger.log_event(
            9,
            PlayerLogCategory::Login,
            PlayerLogOutcome::Success,
            "renamed login",
            std::panic::Location::caller(),
        );
        logger.unbind_player(9);
        logger.log_event(
            9,
            PlayerLogCategory::Gameplay,
            PlayerLogOutcome::Success,
            "after unbind ignored",
            std::panic::Location::caller(),
        );
        logger.shutdown();

        assert!(!old_path.exists(), "old log file should have been renamed");
        let contents =
            std::fs::read_to_string(directory.join("303_NewName.log")).expect("new log readable");
        assert!(contents.contains("prior session line"));
        assert!(contents.contains("renamed login"));
        assert!(!contents.contains("should be ignored"));
        assert!(!contents.contains("after unbind ignored"));

        std::fs::remove_dir_all(directory).expect("test log directory should be removable");
    }

    #[test]
    fn full_queue_drops_events_without_blocking_caller() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let bound_slots = (0..16)
            .map(|_| std::sync::atomic::AtomicBool::new(true))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let logger = AsyncPlayerLogger {
            state: std::sync::Mutex::new(super::SenderState {
                tx: Some(tx),
                handle: None,
            }),
            bound_slots,
            dropped_events: std::sync::atomic::AtomicU64::new(0),
        };

        // First fills the 1-slot channel; second and third must return immediately as drops.
        for i in 0..3 {
            logger.log_event(
                1,
                PlayerLogCategory::Gameplay,
                PlayerLogOutcome::Success,
                &format!("msg {i}"),
                std::panic::Location::caller(),
            );
        }

        assert_eq!(logger.dropped_events.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn identity_events_write_asynchronously_with_unknown_slot() {
        let directory = unique_test_dir("identity");
        let logger = AsyncPlayerLogger::spawn(
            directory.clone(),
            64,
            MAX_LOG_BYTES,
            Duration::from_millis(50),
        )
        .expect("spawn async player logger");

        logger.log_identity_event(
            3,
            404,
            "Stranger",
            PlayerLogCategory::Login,
            PlayerLogOutcome::Rejected,
            "version mismatch",
            std::panic::Location::caller(),
        );
        logger.shutdown();

        let contents = std::fs::read_to_string(directory.join("404_Stranger.log"))
            .expect("identity log readable");
        assert!(contents.contains("[LOGIN][REJECTED] - version mismatch"));
        assert!(contents.contains(
            "(api_character_id=404 character_slot=unknown server_slot=3 name=\"Stranger\")"
        ));

        std::fs::remove_dir_all(directory).expect("test log directory should be removable");
    }
}
