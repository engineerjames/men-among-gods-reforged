//! Dedicated event-driven (`mio`) network I/O and TLS worker thread.
//!
//! Offloads TCP accept, non-blocking TLS handshakes, socket reads, TLS
//! encryption/decryption, and socket writes from the 36 TPS game tick thread.
//!
//! The tick thread communicates with this worker via:
//! - Non-blocking `IoEvent` draining (`Accepted`, `Data`, `Closed`,
//!   `BatchSubmitted`) tagged with a monotonically increasing `conn_id: u64` so
//!   stale events for recycled player slots are never misattributed.
//! - Pipelined `OutboundBatch` handoff: the tick thread submits one batch per
//!   tick and waits for the *previous* tick's `BatchSubmitted` ack before
//!   submitting the next (pipelining depth = 1). This overlaps network/TLS work
//!   with simulation while guaranteeing the tick loop can never drift more than
//!   one tick ahead of socket submission if the I/O thread ever saturates.

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mio::net::{TcpListener as MioTcpListener, TcpStream as MioTcpStream};
use mio::{Events, Interest, Poll, Token, Waker};
use rustls::ServerConnection;
use socket2::SockRef;

const LISTENER_TOKEN: Token = Token(0);
const WAKER_TOKEN: Token = Token(1);
const FIRST_DYNAMIC_TOKEN: usize = 2;

const GAME_SOCKET_BUFFER_BYTES: usize = 65_536;
/// Maximum raw bytes read from a single connection per poll turn before
/// yielding to other connections (re-queued via `ready_reads` so edge-triggered
/// readiness is never lost).
const MAX_READ_BYTES_PER_TURN: usize = 4096;
/// Maximum plaintext bytes fed into `rustls::Writer` per chunk before draining
/// ciphertext to the kernel socket, keeping rustls's internal buffer bounded.
const TLS_WRITE_CHUNK_BYTES: usize = 16 * 1024;
/// Poll timeout ceiling while handshakes are pending so expired peers are
/// reaped promptly even if no socket events fire.
const HANDSHAKE_REAP_POLL_MAX: Duration = Duration::from_millis(250);

/// One tick's worth of outbound writes and connection closes handed from the
/// tick thread to the I/O worker.
///
/// Recycled back to the tick thread in [`IoEvent::BatchSubmitted`] so steady-
/// state ticks reuse the same underlying allocations.
#[derive(Debug, Default)]
pub struct OutboundBatch {
    /// Monotonically increasing tick-batch sequence number.
    pub seq: u64,
    /// Contiguous arena holding all outbound bytes for this tick.
    pub payload: Vec<u8>,
    /// Per-connection slices `(conn_id, start, end)` into `payload`.
    pub slices: Vec<(u64, usize, usize)>,
    /// Connections closed by the tick thread that the worker should tear down.
    pub closes: Vec<u64>,
}

impl OutboundBatch {
    /// Creates an empty batch ready to collect writes and closes.
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets the batch for reuse while preserving its allocated capacity.
    pub fn clear(&mut self) {
        self.seq = 0;
        self.payload.clear();
        self.slices.clear();
        self.closes.clear();
    }

    /// Appends up to two contiguous slices (e.g. a wrapped ring buffer) for
    /// `conn_id` as a single logical write entry.
    ///
    /// # Arguments
    ///
    /// * `conn_id` - Monotonic connection identifier.
    /// * `head` - First contiguous slice of bytes.
    /// * `tail` - Optional wrapped continuation slice.
    pub fn push_write(&mut self, conn_id: u64, head: &[u8], tail: &[u8]) {
        if head.is_empty() && tail.is_empty() {
            return;
        }
        let start = self.payload.len();
        self.payload.extend_from_slice(head);
        self.payload.extend_from_slice(tail);
        let end = self.payload.len();
        self.slices.push((conn_id, start, end));
    }

    /// Schedules `conn_id` to be closed on the I/O thread.
    ///
    /// # Arguments
    ///
    /// * `conn_id` - Monotonic connection identifier to close.
    pub fn push_close(&mut self, conn_id: u64) {
        self.closes.push(conn_id);
    }
}

/// Reason a connection was closed by the I/O worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// Peer closed the stream cleanly (TCP EOF or TLS `close_notify`).
    Eof,
    /// Per-connection outbound queue exceeded the backpressure limit.
    TooSlow,
    /// Fatal socket or TLS protocol error.
    Error(String),
}

/// Events emitted by the background I/O worker to the tick thread.
#[derive(Debug)]
pub enum IoEvent {
    /// A new connection completed accept (and TLS handshake when enabled).
    Accepted {
        /// Monotonic connection identifier assigned by the worker.
        conn_id: u64,
        /// Remote peer address.
        addr: SocketAddr,
    },
    /// Decrypted inbound bytes received from `conn_id`.
    Data {
        /// Monotonic connection identifier.
        conn_id: u64,
        /// Received plaintext bytes.
        bytes: Vec<u8>,
    },
    /// The worker removed and closed `conn_id`.
    Closed {
        /// Monotonic connection identifier.
        conn_id: u64,
        /// Cause of disconnection.
        reason: CloseReason,
    },
    /// Acknowledgement that `OutboundBatch` `seq` finished its non-blocking
    /// submission pass to the kernel sockets.
    BatchSubmitted {
        /// Sequence number matching `OutboundBatch::seq`.
        seq: u64,
        /// Wall-clock time the worker spent submitting this batch.
        duration: Duration,
        /// Wire bytes written to OS sockets during this batch and any
        /// intervening `WRITABLE` flushes since the previous batch.
        bytes_sent: u64,
        /// Cleared batch returned to the tick thread for reuse.
        recycled: OutboundBatch,
    },
}

enum IoCommand {
    SubmitBatch(OutboundBatch),
    Shutdown { drain_timeout: Duration },
}

/// Handle owned by `Server` for communicating with the background `mio` I/O
/// thread.
pub struct NetworkIoWorker {
    cmd_tx: Option<Sender<IoCommand>>,
    event_rx: Receiver<IoEvent>,
    waker: Arc<Waker>,
    handle: Option<JoinHandle<()>>,
}

impl NetworkIoWorker {
    /// Spawns the background `mio` I/O worker thread taking ownership of
    /// `listener`.
    ///
    /// # Arguments
    ///
    /// * `listener` - Bound non-blocking TCP listener.
    /// * `tls_config` - Optional server TLS config (`Some` in production;
    ///   `None` allows plain TCP in unit tests).
    /// * `handshake_timeout` - Deadline for peers to finish the TLS handshake.
    /// * `max_pending_handshakes` - Cap on simultaneous in-flight handshakes.
    /// * `max_outbound_bytes` - Per-connection outbound queue limit before
    ///   disconnecting slow clients.
    ///
    /// # Returns
    ///
    /// * `Ok(NetworkIoWorker)` once the event loop is registered and running.
    /// * `Err(String)` if `mio::Poll` or thread creation fails.
    pub fn spawn(
        listener: std::net::TcpListener,
        tls_config: Option<Arc<rustls::ServerConfig>>,
        handshake_timeout: Duration,
        max_pending_handshakes: usize,
        max_outbound_bytes: usize,
    ) -> Result<Self, String> {
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to set listener non-blocking: {e}"))?;
        let mut mio_listener = MioTcpListener::from_std(listener);

        let poll = Poll::new().map_err(|e| format!("Failed to create mio Poll: {e}"))?;
        poll.registry()
            .register(&mut mio_listener, LISTENER_TOKEN, Interest::READABLE)
            .map_err(|e| format!("Failed to register game listener with mio: {e}"))?;

        let waker = Arc::new(
            Waker::new(poll.registry(), WAKER_TOKEN)
                .map_err(|e| format!("Failed to create mio Waker: {e}"))?,
        );

        let (cmd_tx, cmd_rx) = mpsc::channel::<IoCommand>();
        let (event_tx, event_rx) = mpsc::channel::<IoEvent>();

        let handle = thread::Builder::new()
            .name("network-io".into())
            .spawn(move || {
                let mut state = IoLoopState {
                    poll,
                    listener: mio_listener,
                    tls_config,
                    handshake_timeout,
                    max_pending_handshakes,
                    max_outbound_bytes,
                    cmd_rx,
                    event_tx,
                    pending_tls: HashMap::new(),
                    active: HashMap::new(),
                    token_to_conn: HashMap::new(),
                    ready_reads: VecDeque::new(),
                    next_token: FIRST_DYNAMIC_TOKEN,
                    next_conn_id: 1,
                    bytes_sent_since_ack: 0,
                };
                state.run();
            })
            .map_err(|e| format!("Failed to spawn network I/O thread: {e}"))?;

        Ok(Self {
            cmd_tx: Some(cmd_tx),
            event_rx,
            waker,
            handle: Some(handle),
        })
    }

    /// Submits one tick's outbound writes and closes to the worker and wakes
    /// the event loop.
    ///
    /// # Arguments
    ///
    /// * `batch` - Outbound batch to process.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success, or `Err` if the worker has stopped.
    pub fn submit_batch(&self, batch: OutboundBatch) -> Result<(), String> {
        let Some(tx) = self.cmd_tx.as_ref() else {
            return Err("network I/O worker is shut down".to_owned());
        };
        tx.send(IoCommand::SubmitBatch(batch))
            .map_err(|_| "network I/O worker channel closed".to_owned())?;
        let _ = self.waker.wake();
        Ok(())
    }

    /// Pops one available event from the worker without blocking.
    pub fn try_recv(&self) -> Option<IoEvent> {
        self.event_rx.try_recv().ok()
    }

    /// Waits up to `timeout` for the next worker event.
    ///
    /// # Arguments
    ///
    /// * `timeout` - Maximum duration to block waiting for an event.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<IoEvent, RecvTimeoutError> {
        self.event_rx.recv_timeout(timeout)
    }

    /// Requests a graceful drain (up to `drain_timeout`) and joins the worker
    /// thread. Safe to call multiple times.
    ///
    /// # Arguments
    ///
    /// * `drain_timeout` - Maximum time spent flushing pending outbound frames
    ///   (such as `SV_EXIT`) before closing sockets.
    pub fn shutdown(&mut self, drain_timeout: Duration) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(IoCommand::Shutdown { drain_timeout });
            let _ = self.waker.wake();
        }
        if let Some(handle) = self.handle.take()
            && let Err(error) = handle.join()
        {
            log::error!("Network I/O thread panicked: {error:?}");
        }
    }
}

impl Drop for NetworkIoWorker {
    fn drop(&mut self) {
        self.shutdown(Duration::from_millis(100));
    }
}

struct PendingMioTls {
    stream: MioTcpStream,
    conn: ServerConnection,
    addr: SocketAddr,
    deadline: Instant,
    registered_writable: bool,
}

struct IoConnection {
    conn_id: u64,
    token: Token,
    stream: MioTcpStream,
    tls: Option<ServerConnection>,
    outbound: Vec<u8>,
    out_pos: usize,
    registered_writable: bool,
}

enum WriteOutcome {
    Drained(u64),
    Pending(u64),
    Closed(String),
}

impl IoConnection {
    fn pending_bytes(&self) -> usize {
        self.outbound.len().saturating_sub(self.out_pos)
    }

    fn has_pending_write(&self) -> bool {
        self.pending_bytes() > 0 || self.tls.as_ref().is_some_and(|tls| tls.wants_write())
    }

    fn sync_interest(&mut self, poll: &Poll) {
        let want_write = self.has_pending_write();
        if want_write == self.registered_writable {
            return;
        }
        let interest = if want_write {
            Interest::READABLE | Interest::WRITABLE
        } else {
            Interest::READABLE
        };
        if let Err(err) = poll
            .registry()
            .reregister(&mut self.stream, self.token, interest)
        {
            log::debug!("reregister failed for conn {}: {err}", self.conn_id);
        } else {
            self.registered_writable = want_write;
        }
    }

    fn flush_writes(&mut self) -> WriteOutcome {
        let mut wire_sent = 0u64;

        if let Some(tls) = self.tls.as_mut() {
            loop {
                while tls.wants_write() {
                    match tls.write_tls(&mut self.stream) {
                        Ok(0) => {
                            return WriteOutcome::Closed("peer closed during TLS write".into());
                        }
                        Ok(n) => wire_sent += n as u64,
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                            return WriteOutcome::Pending(wire_sent);
                        }
                        Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => return WriteOutcome::Closed(format!("TLS write error: {e}")),
                    }
                }

                if self.out_pos >= self.outbound.len() {
                    self.outbound.clear();
                    self.out_pos = 0;
                    return WriteOutcome::Drained(wire_sent);
                }

                let remaining = &self.outbound[self.out_pos..];
                let chunk_len = remaining.len().min(TLS_WRITE_CHUNK_BYTES);
                match tls.writer().write(&remaining[..chunk_len]) {
                    Ok(0) => return WriteOutcome::Pending(wire_sent),
                    Ok(n) => self.out_pos += n,
                    Err(e) => return WriteOutcome::Closed(format!("TLS encrypt error: {e}")),
                }
            }
        }

        while self.out_pos < self.outbound.len() {
            match self.stream.write(&self.outbound[self.out_pos..]) {
                Ok(0) => return WriteOutcome::Closed("peer closed during write".into()),
                Ok(n) => {
                    self.out_pos += n;
                    wire_sent += n as u64;
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                    // Compact if we have already consumed at least half of the buffer.
                    if self.out_pos > 0 && self.out_pos * 2 >= self.outbound.len() {
                        self.outbound.drain(..self.out_pos);
                        self.out_pos = 0;
                    }
                    return WriteOutcome::Pending(wire_sent);
                }
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return WriteOutcome::Closed(format!("TCP write error: {e}")),
            }
        }

        self.outbound.clear();
        self.out_pos = 0;
        WriteOutcome::Drained(wire_sent)
    }

    fn shutdown_socket(&mut self, send_close_notify: bool) {
        if send_close_notify && let Some(tls) = self.tls.as_mut() {
            tls.send_close_notify();
            while tls.wants_write() {
                match tls.write_tls(&mut self.stream) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn configure_accepted_mio_stream(stream: &MioTcpStream) {
    if let Err(err) = stream.set_nodelay(true) {
        log::warn!("Failed to set TCP_NODELAY on game socket: {err}");
    }

    let socket = SockRef::from(stream);
    if let Err(err) = socket.set_send_buffer_size(GAME_SOCKET_BUFFER_BYTES) {
        log::warn!("Failed to set SO_SNDBUF on game socket: {err}");
    }
    if let Err(err) = socket.set_recv_buffer_size(GAME_SOCKET_BUFFER_BYTES) {
        log::warn!("Failed to set SO_RCVBUF on game socket: {err}");
    }
    if let Err(err) = socket.set_keepalive(true) {
        log::warn!("Failed to set SO_KEEPALIVE on game socket: {err}");
    }
}

struct IoLoopState {
    poll: Poll,
    listener: MioTcpListener,
    tls_config: Option<Arc<rustls::ServerConfig>>,
    handshake_timeout: Duration,
    max_pending_handshakes: usize,
    max_outbound_bytes: usize,
    cmd_rx: Receiver<IoCommand>,
    event_tx: Sender<IoEvent>,
    pending_tls: HashMap<Token, PendingMioTls>,
    active: HashMap<u64, IoConnection>,
    token_to_conn: HashMap<Token, u64>,
    ready_reads: VecDeque<u64>,
    next_token: usize,
    next_conn_id: u64,
    bytes_sent_since_ack: u64,
}

impl IoLoopState {
    fn alloc_token(&mut self) -> Token {
        loop {
            let raw = self.next_token;
            self.next_token = self.next_token.wrapping_add(1);
            if raw < FIRST_DYNAMIC_TOKEN {
                self.next_token = FIRST_DYNAMIC_TOKEN;
                continue;
            }
            let token = Token(raw);
            if !self.pending_tls.contains_key(&token) && !self.token_to_conn.contains_key(&token) {
                return token;
            }
        }
    }

    fn alloc_conn_id(&mut self) -> u64 {
        let id = self.next_conn_id;
        self.next_conn_id = self.next_conn_id.wrapping_add(1).max(1);
        id
    }

    fn poll_timeout(&self) -> Option<Duration> {
        if !self.ready_reads.is_empty() {
            return Some(Duration::ZERO);
        }
        if self.pending_tls.is_empty() {
            return None;
        }
        let now = Instant::now();
        let soonest = self
            .pending_tls
            .values()
            .map(|p| p.deadline.saturating_duration_since(now))
            .min()
            .unwrap_or(HANDSHAKE_REAP_POLL_MAX);
        Some(soonest.min(HANDSHAKE_REAP_POLL_MAX))
    }

    fn run(&mut self) {
        let mut events = Events::with_capacity(1024);

        loop {
            let timeout = self.poll_timeout();
            match self.poll.poll(&mut events, timeout) {
                Ok(()) => {}
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    log::error!("Network I/O poll failed: {e}");
                    break;
                }
            }

            let mut shutdown_timeout: Option<Duration> = None;

            for event in events.iter() {
                match event.token() {
                    LISTENER_TOKEN => {
                        self.accept_connections();
                    }
                    WAKER_TOKEN => {
                        if let Some(drain) = self.drain_commands() {
                            shutdown_timeout = Some(drain);
                        }
                    }
                    token => {
                        if self.pending_tls.contains_key(&token) {
                            self.advance_handshake(token);
                        } else if let Some(&conn_id) = self.token_to_conn.get(&token) {
                            if event.is_readable() || event.is_read_closed() {
                                self.read_connection(conn_id);
                            }
                            if (event.is_writable() || event.is_write_closed())
                                && self.active.contains_key(&conn_id)
                            {
                                self.flush_connection(conn_id);
                            }
                        }
                    }
                }
            }

            // Continue any connections that hit MAX_READ_BYTES_PER_TURN without
            // reaching WouldBlock so edge-triggered readiness is never stalled.
            let pending_continuations = self.ready_reads.len();
            for _ in 0..pending_continuations {
                if let Some(conn_id) = self.ready_reads.pop_front()
                    && self.active.contains_key(&conn_id)
                {
                    self.read_connection(conn_id);
                }
            }

            self.reap_expired_handshakes();

            // Also poll command channel in case commands arrived without a
            // separate wake (or the channel disconnected).
            if shutdown_timeout.is_none()
                && let Some(drain) = self.drain_commands()
            {
                shutdown_timeout = Some(drain);
            }

            if let Some(drain_timeout) = shutdown_timeout {
                self.graceful_shutdown(&mut events, drain_timeout);
                break;
            }
        }
    }

    fn accept_connections(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((mut stream, addr)) => {
                    configure_accepted_mio_stream(&stream);

                    if let Some(config) = self.tls_config.clone() {
                        if self.pending_tls.len() >= self.max_pending_handshakes {
                            log::warn!(
                                "Dropping connection from {addr}: too many pending TLS handshakes"
                            );
                            continue;
                        }
                        log::info!("New connection from {addr}");
                        let conn = match ServerConnection::new(config) {
                            Ok(conn) => conn,
                            Err(e) => {
                                log::warn!("TLS setup failed for {addr}: {e}");
                                continue;
                            }
                        };
                        let token = self.alloc_token();
                        if let Err(e) = self.poll.registry().register(
                            &mut stream,
                            token,
                            Interest::READABLE | Interest::WRITABLE,
                        ) {
                            log::warn!("Failed to register pending TLS socket for {addr}: {e}");
                            continue;
                        }
                        self.pending_tls.insert(
                            token,
                            PendingMioTls {
                                stream,
                                conn,
                                addr,
                                deadline: Instant::now() + self.handshake_timeout,
                                registered_writable: true,
                            },
                        );
                        self.advance_handshake(token);
                    } else {
                        let token = self.alloc_token();
                        if let Err(e) =
                            self.poll
                                .registry()
                                .register(&mut stream, token, Interest::READABLE)
                        {
                            log::warn!("Failed to register plain socket for {addr}: {e}");
                            continue;
                        }
                        let conn_id = self.alloc_conn_id();
                        self.token_to_conn.insert(token, conn_id);
                        self.active.insert(
                            conn_id,
                            IoConnection {
                                conn_id,
                                token,
                                stream,
                                tls: None,
                                outbound: Vec::new(),
                                out_pos: 0,
                                registered_writable: false,
                            },
                        );
                        let _ = self.event_tx.send(IoEvent::Accepted { conn_id, addr });
                    }
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    log::error!("Error accepting connection: {e}");
                    break;
                }
            }
        }
    }

    fn advance_handshake(&mut self, token: Token) {
        let Some(mut pending) = self.pending_tls.remove(&token) else {
            return;
        };

        let result: io::Result<bool> = (|| {
            loop {
                let mut progressed = false;

                while pending.conn.wants_read() {
                    match pending.conn.read_tls(&mut pending.stream) {
                        Ok(0) => {
                            return Err(io::Error::new(
                                ErrorKind::UnexpectedEof,
                                "peer closed during TLS handshake",
                            ));
                        }
                        Ok(_) => {
                            progressed = true;
                            pending
                                .conn
                                .process_new_packets()
                                .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
                        }
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                }

                while pending.conn.wants_write() {
                    match pending.conn.write_tls(&mut pending.stream) {
                        Ok(0) => {
                            return Err(io::Error::new(
                                ErrorKind::WriteZero,
                                "write returned 0 during TLS handshake",
                            ));
                        }
                        Ok(_) => progressed = true,
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                }

                if !pending.conn.is_handshaking() {
                    return Ok(true);
                }
                if !progressed {
                    return Ok(false);
                }
            }
        })();

        match result {
            Ok(true) => {
                log::info!("TLS handshake completed for {}", pending.addr);
                let conn_id = self.alloc_conn_id();
                let mut io_conn = IoConnection {
                    conn_id,
                    token,
                    stream: pending.stream,
                    tls: Some(pending.conn),
                    outbound: Vec::new(),
                    out_pos: 0,
                    registered_writable: pending.registered_writable,
                };
                io_conn.sync_interest(&self.poll);
                self.token_to_conn.insert(token, conn_id);
                self.active.insert(conn_id, io_conn);
                let _ = self.event_tx.send(IoEvent::Accepted {
                    conn_id,
                    addr: pending.addr,
                });
                // Any early application data already decrypted during the final
                // handshake flight is drained right after `Accepted` so ordering
                // is preserved on the tick thread.
                self.read_connection(conn_id);
            }
            Ok(false) => {
                if Instant::now() >= pending.deadline {
                    log::warn!("TLS handshake timed out for {}", pending.addr);
                    let _ = self.poll.registry().deregister(&mut pending.stream);
                    let _ = pending.stream.shutdown(Shutdown::Both);
                    return;
                }
                let want_write = pending.conn.wants_write();
                if want_write != pending.registered_writable {
                    let interest = if want_write {
                        Interest::READABLE | Interest::WRITABLE
                    } else {
                        Interest::READABLE
                    };
                    if self
                        .poll
                        .registry()
                        .reregister(&mut pending.stream, token, interest)
                        .is_ok()
                    {
                        pending.registered_writable = want_write;
                    }
                }
                self.pending_tls.insert(token, pending);
            }
            Err(e) => {
                log::warn!("TLS handshake failed for {}: {e}", pending.addr);
                let _ = self.poll.registry().deregister(&mut pending.stream);
                let _ = pending.stream.shutdown(Shutdown::Both);
            }
        }
    }

    fn reap_expired_handshakes(&mut self) {
        if self.pending_tls.is_empty() {
            return;
        }
        let now = Instant::now();
        let expired: Vec<Token> = self
            .pending_tls
            .iter()
            .filter_map(|(&token, pending)| (now >= pending.deadline).then_some(token))
            .collect();

        for token in expired {
            if let Some(mut pending) = self.pending_tls.remove(&token) {
                log::warn!("TLS handshake timed out for {}", pending.addr);
                let _ = self.poll.registry().deregister(&mut pending.stream);
                let _ = pending.stream.shutdown(Shutdown::Both);
            }
        }
    }

    fn read_connection(&mut self, conn_id: u64) {
        let Some(conn) = self.active.get_mut(&conn_id) else {
            return;
        };

        let mut plaintext = Vec::new();
        let mut scratch = [0u8; 1024];
        let mut close_reason: Option<CloseReason> = None;
        let mut needs_more_read = false;

        if let Some(tls) = conn.tls.as_mut() {
            let mut raw_read = 0usize;
            let mut peer_eof = false;
            let mut hit_would_block = false;

            while raw_read < MAX_READ_BYTES_PER_TURN {
                match tls.read_tls(&mut conn.stream) {
                    Ok(0) => {
                        peer_eof = true;
                        break;
                    }
                    Ok(n) => {
                        raw_read += n;
                        if let Err(e) = tls.process_new_packets() {
                            close_reason = Some(CloseReason::Error(format!("TLS error: {e}")));
                            break;
                        }
                    }
                    Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                        hit_would_block = true;
                        break;
                    }
                    Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => {
                        close_reason = Some(CloseReason::Error(format!("recv error: {e}")));
                        break;
                    }
                }
            }

            if close_reason.is_none() {
                loop {
                    match tls.reader().read(&mut scratch) {
                        Ok(0) => {
                            peer_eof = true;
                            break;
                        }
                        Ok(n) => plaintext.extend_from_slice(&scratch[..n]),
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => {
                            close_reason =
                                Some(CloseReason::Error(format!("TLS reader error: {e}")));
                            break;
                        }
                    }
                }
            }

            if close_reason.is_none() {
                if peer_eof {
                    close_reason = Some(CloseReason::Eof);
                } else if !hit_would_block && raw_read >= MAX_READ_BYTES_PER_TURN {
                    needs_more_read = true;
                }
            }
        } else {
            let mut total_read = 0usize;
            let mut hit_would_block = false;

            while total_read < MAX_READ_BYTES_PER_TURN {
                let want = scratch.len().min(MAX_READ_BYTES_PER_TURN - total_read);
                match conn.stream.read(&mut scratch[..want]) {
                    Ok(0) => {
                        close_reason = Some(CloseReason::Eof);
                        break;
                    }
                    Ok(n) => {
                        total_read += n;
                        plaintext.extend_from_slice(&scratch[..n]);
                    }
                    Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                        hit_would_block = true;
                        break;
                    }
                    Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => {
                        close_reason = Some(CloseReason::Error(format!("recv error: {e}")));
                        break;
                    }
                }
            }

            if close_reason.is_none() && !hit_would_block && total_read >= MAX_READ_BYTES_PER_TURN {
                needs_more_read = true;
            }
        }

        if !plaintext.is_empty() {
            let _ = self.event_tx.send(IoEvent::Data {
                conn_id,
                bytes: plaintext,
            });
        }

        if let Some(reason) = close_reason {
            let send_close_notify = matches!(reason, CloseReason::Eof);
            self.close_connection(conn_id, Some(reason), send_close_notify);
            return;
        }

        // `process_new_packets()` can generate TLS control records (e.g.
        // KeyUpdate) that need writing.
        if self
            .active
            .get(&conn_id)
            .is_some_and(IoConnection::has_pending_write)
        {
            self.flush_connection(conn_id);
        }

        if needs_more_read && self.active.contains_key(&conn_id) {
            self.ready_reads.push_back(conn_id);
        }
    }

    fn flush_connection(&mut self, conn_id: u64) {
        let Some(conn) = self.active.get_mut(&conn_id) else {
            return;
        };
        let outcome = conn.flush_writes();
        match outcome {
            WriteOutcome::Drained(sent) | WriteOutcome::Pending(sent) => {
                self.bytes_sent_since_ack = self.bytes_sent_since_ack.wrapping_add(sent);
                conn.sync_interest(&self.poll);
            }
            WriteOutcome::Closed(err) => {
                self.close_connection(conn_id, Some(CloseReason::Error(err)), false);
            }
        }
    }

    fn close_connection(
        &mut self,
        conn_id: u64,
        notify_reason: Option<CloseReason>,
        send_close_notify: bool,
    ) {
        if let Some(mut conn) = self.active.remove(&conn_id) {
            self.token_to_conn.remove(&conn.token);
            let _ = self.poll.registry().deregister(&mut conn.stream);
            conn.shutdown_socket(send_close_notify);
            if let Some(reason) = notify_reason {
                let _ = self.event_tx.send(IoEvent::Closed { conn_id, reason });
            }
        }
    }

    fn drain_commands(&mut self) -> Option<Duration> {
        loop {
            match self.cmd_rx.try_recv() {
                Ok(IoCommand::SubmitBatch(batch)) => {
                    self.process_outbound_batch(batch);
                }
                Ok(IoCommand::Shutdown { drain_timeout }) => {
                    return Some(drain_timeout);
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(Duration::ZERO),
            }
        }
    }

    fn process_outbound_batch(&mut self, mut batch: OutboundBatch) {
        let started = Instant::now();

        for conn_id in &batch.closes {
            self.close_connection(*conn_id, None, true);
        }

        for &(conn_id, start, end) in &batch.slices {
            let data = &batch.payload[start..end];
            if data.is_empty() {
                continue;
            }
            let Some(conn) = self.active.get_mut(&conn_id) else {
                // Already disconnected; ignore stale writes for this conn_id.
                continue;
            };
            if conn.pending_bytes().saturating_add(data.len()) > self.max_outbound_bytes {
                log::warn!(
                    "Connection too slow for conn {}, terminating (queued {}, adding {}, max {})",
                    conn_id,
                    conn.pending_bytes(),
                    data.len(),
                    self.max_outbound_bytes
                );
                self.close_connection(conn_id, Some(CloseReason::TooSlow), true);
                continue;
            }
            conn.outbound.extend_from_slice(data);
            self.flush_connection(conn_id);
        }

        let seq = batch.seq;
        let bytes_sent = self.bytes_sent_since_ack;
        self.bytes_sent_since_ack = 0;
        batch.clear();

        let _ = self.event_tx.send(IoEvent::BatchSubmitted {
            seq,
            duration: started.elapsed(),
            bytes_sent,
            recycled: batch,
        });
    }

    fn graceful_shutdown(&mut self, events: &mut Events, drain_timeout: Duration) {
        // First drain any remaining queued outbound batches (e.g. final SV_EXIT).
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            if let IoCommand::SubmitBatch(batch) = cmd {
                self.process_outbound_batch(batch);
            }
        }

        // Briefly flush any sockets that still have pending outbound bytes.
        let deadline = Instant::now() + drain_timeout;
        while Instant::now() < deadline && self.active.values().any(IoConnection::has_pending_write)
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self
                .poll
                .poll(events, Some(remaining.min(Duration::from_millis(25))))
            {
                Ok(()) => {
                    for event in events.iter() {
                        if let Some(&conn_id) = self.token_to_conn.get(&event.token())
                            && (event.is_writable() || event.is_write_closed())
                        {
                            self.flush_connection(conn_id);
                        }
                    }
                }
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }

        let pending_tokens: Vec<Token> = self.pending_tls.keys().copied().collect();
        for token in pending_tokens {
            if let Some(mut pending) = self.pending_tls.remove(&token) {
                let _ = self.poll.registry().deregister(&mut pending.stream);
                let _ = pending.stream.shutdown(Shutdown::Both);
            }
        }

        let conn_ids: Vec<u64> = self.active.keys().copied().collect();
        for conn_id in conn_ids {
            self.close_connection(conn_id, None, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    fn recv_until<F, T>(worker: &NetworkIoWorker, timeout: Duration, mut pred: F) -> T
    where
        F: FnMut(IoEvent) -> Option<T>,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if let Ok(event) = worker.recv_timeout(remaining.min(Duration::from_millis(50)))
                && let Some(matched) = pred(event)
            {
                return matched;
            }
        }
        panic!("timed out waiting for expected IoEvent");
    }

    #[test]
    fn offloaded_plain_roundtrip_and_batch_recycling() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("local addr");
        let mut worker = NetworkIoWorker::spawn(
            listener,
            None,
            Duration::from_secs(5),
            64,
            core::constants::OBUFSIZE,
        )
        .expect("spawn worker");

        let mut client = TcpStream::connect(addr).expect("connect client");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set read timeout");

        let conn_id = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Accepted { conn_id, .. } => Some(conn_id),
            _ => None,
        });

        // Client -> Server
        let inbound_cmd = [42u8; 16];
        client.write_all(&inbound_cmd).expect("client write");

        let received = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Data {
                conn_id: cid,
                bytes,
            } if cid == conn_id => Some(bytes),
            _ => None,
        });
        assert_eq!(received, inbound_cmd);

        // Server -> Client via OutboundBatch with wrapped head/tail slices
        let mut batch = OutboundBatch::new();
        batch.seq = 7;
        batch.push_write(conn_id, b"hello ", b"world!");
        worker.submit_batch(batch).expect("submit batch");

        let (ack_seq, bytes_sent, recycled) =
            recv_until(&worker, Duration::from_secs(2), |ev| match ev {
                IoEvent::BatchSubmitted {
                    seq,
                    bytes_sent,
                    recycled,
                    ..
                } => Some((seq, bytes_sent, recycled)),
                _ => None,
            });
        assert_eq!(ack_seq, 7);
        assert_eq!(bytes_sent, 12);
        assert!(recycled.payload.is_empty());
        assert!(recycled.slices.is_empty());

        let mut client_buf = [0u8; 12];
        client.read_exact(&mut client_buf).expect("client read");
        assert_eq!(&client_buf, b"hello world!");

        // Client closes -> worker reports CloseReason::Eof
        drop(client);
        let reason = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Closed {
                conn_id: cid,
                reason,
            } if cid == conn_id => Some(reason),
            _ => None,
        });
        assert_eq!(reason, CloseReason::Eof);

        // Stale write to closed conn_id must be ignored cleanly without error.
        let mut stale_batch = recycled;
        stale_batch.seq = 8;
        stale_batch.push_write(conn_id, b"stale", &[]);
        worker
            .submit_batch(stale_batch)
            .expect("submit stale batch");
        let ack_seq = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::BatchSubmitted { seq, .. } => Some(seq),
            _ => None,
        });
        assert_eq!(ack_seq, 8);

        worker.shutdown(Duration::from_millis(100));
    }

    #[test]
    fn slow_client_exceeding_outbound_cap_disconnects_as_too_slow() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("local addr");
        // Tiny cap (32 bytes) so a single oversized write deterministically triggers TooSlow.
        let mut worker = NetworkIoWorker::spawn(listener, None, Duration::from_secs(5), 64, 32)
            .expect("spawn worker");

        let _client = TcpStream::connect(addr).expect("connect client");
        let conn_id = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Accepted { conn_id, .. } => Some(conn_id),
            _ => None,
        });

        let mut batch = OutboundBatch::new();
        batch.seq = 1;
        batch.push_write(conn_id, &[0xAB; 64], &[]);
        worker.submit_batch(batch).expect("submit oversized batch");

        let reason = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Closed {
                conn_id: cid,
                reason,
            } if cid == conn_id => Some(reason),
            _ => None,
        });
        assert_eq!(reason, CloseReason::TooSlow);

        worker.shutdown(Duration::from_millis(100));
    }

    #[test]
    fn server_close_in_batch_tears_down_peer_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("local addr");
        let mut worker = NetworkIoWorker::spawn(
            listener,
            None,
            Duration::from_secs(5),
            64,
            core::constants::OBUFSIZE,
        )
        .expect("spawn worker");

        let mut client = TcpStream::connect(addr).expect("connect client");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set read timeout");

        let conn_id = recv_until(&worker, Duration::from_secs(2), |ev| match ev {
            IoEvent::Accepted { conn_id, .. } => Some(conn_id),
            _ => None,
        });

        let mut batch = OutboundBatch::new();
        batch.seq = 1;
        batch.push_close(conn_id);
        worker.submit_batch(batch).expect("submit close");

        let mut buf = [0u8; 8];
        let n = client.read(&mut buf).expect("peer should see EOF");
        assert_eq!(n, 0);

        worker.shutdown(Duration::from_millis(100));
    }

    #[derive(Debug)]
    struct NoCert;

    impl rustls::server::ResolvesServerCert for NoCert {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            None
        }
    }

    fn test_tls_config() -> Arc<rustls::ServerConfig> {
        Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("safe TLS versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(NoCert)),
        )
    }

    #[test]
    fn silent_peer_handshake_times_out_and_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("local addr");
        let mut worker = NetworkIoWorker::spawn(
            listener,
            Some(test_tls_config()),
            Duration::from_millis(80),
            64,
            core::constants::OBUFSIZE,
        )
        .expect("spawn TLS worker");

        let mut peer = TcpStream::connect(addr).expect("connect silent peer");
        peer.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set read timeout");

        let mut buf = [0u8; 8];
        let n = peer
            .read(&mut buf)
            .expect("silent peer should be closed after handshake timeout");
        assert_eq!(n, 0);
        assert!(worker.try_recv().is_none());

        worker.shutdown(Duration::from_millis(100));
    }

    #[test]
    fn non_tls_peer_is_rejected_and_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("local addr");
        let mut worker = NetworkIoWorker::spawn(
            listener,
            Some(test_tls_config()),
            Duration::from_secs(5),
            64,
            core::constants::OBUFSIZE,
        )
        .expect("spawn TLS worker");

        let mut peer = TcpStream::connect(addr).expect("connect non-TLS peer");
        peer.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set read timeout");
        peer.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .expect("send plaintext HTTP");

        let mut buf = [0u8; 64];
        loop {
            match peer.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        assert!(worker.try_recv().is_none());

        worker.shutdown(Duration::from_millis(100));
    }
}
