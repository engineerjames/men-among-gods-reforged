use chrono::Timelike;
use core::ban_action_store::BanActionKind;
use core::ban_store::BanTarget;
use core::constants::{CharacterFlags, MAXPLAYER, OBUFSIZE, SPR_EMPTY, TBUFSIZE, TILEX, TILEY};
use core::logout_reasons::LogoutReason;
use core::stat_buffer::StatisticsBuffer;
use core::types::{ClientPlayer, Map};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::network_io::{CloseReason, IoEvent, NetworkIoWorker, OutboundBatch};
use crate::player::map::CMap;
use crate::tls::{self, GameStream};
use crate::{driver, player, populate};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use server::valkey::admin_watcher::{AdminEvent, AdminWatcher};
use server::valkey::background_saver::{self, BackgroundSaver, SaveCompletion, SaveJob};
use server::valkey::tick_worker::{
    ActionStatusRequest, AdminStatusKind, BanWriteAction, BanWriteResult, LoginFailure,
    LoginFailureKind, LoginRequest, LoginResolution, TickValkeyEvent, TickValkeyWorker,
};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};

const GAME_SERVER_PORT: u16 = 5555;
const GAME_LISTEN_BACKLOG: i32 = 128;
const LOGIN_RESOLUTION_TIMEOUT_TICKS: u32 = (core::constants::TICKS * 5) as u32;
/// Total time a peer has to complete the TLS handshake.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Most TLS handshakes in flight at once; extra connections are dropped.
const MAX_PENDING_HANDSHAKES: usize = 64;
/// Most player slots that may be held by connections not yet in `ST_NORMAL`.
const MAX_PREAUTH_PLAYERS: usize = 64;
/// Maximum buffered inbound bytes beyond `inbuf` before an abusive client is
/// disconnected.
const MAX_INBOUND_OVERFLOW_BYTES: usize = 4096;
/// Grace window given to the I/O worker during server shutdown to flush final
/// `SV_EXIT` frames before closing sockets.
const NETWORK_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// zlib level for per-player tick payloads.
///
/// These packets are small and highly repetitive, so the extra search effort
/// of higher levels buys very little ratio while costing a measurable share of
/// the tick budget once several hundred players are online.
const TICK_COMPRESSION_LEVEL: Compression = Compression::new(1);

/// Minimum players needing zlib compression before `compress_ticks` fans out
/// onto `tick_workers`; smaller counts finish faster serially than the
/// thread-pool wake-up cost.
const COMPRESS_PARALLEL_MIN_PLAYERS: usize = 32;

// Server side player data
pub struct ServerPlayer {
    pub sock: Option<GameStream>,
    pub addr: u32,
    pub version: i32,
    pub race: i32,

    /// all incoming packets have 16 bytes max
    pub inbuf: [u8; 256],
    pub in_len: usize,
    /// Overflow queue for bursts exceeding `inbuf` between ticks (empty in the
    /// common case).
    pub in_overflow: VecDeque<u8>,

    /// tick buffer for outgoing data before compression
    pub tbuf: Vec<u8>,
    /// output buffer for compressed data
    pub obuf: Vec<u8>,

    /// write pointer into obuf
    pub iptr: usize,
    /// read pointer from obuf
    pub optr: usize,
    /// write pointer into tbuf
    pub tptr: usize,

    pub state: u32,
    pub lasttick: u32,
    pub lasttick2: u32,
    pub usnr: usize, // character number this player controls
    /// One-time API login ticket used for account-managed character login.
    pub login_ticket: u64,
    /// Session generation used to reject results from an earlier connection.
    pub login_session_generation: u64,
    /// Worker request currently resolving this player's login.
    pub login_request_id: Option<u64>,
    /// Tick at which the pending login should be rejected.
    pub login_deadline_tick: u32,
    /// Successful worker result waiting for local tick-thread application.
    pub login_resolution: Option<LoginResolution>,
    /// Failed worker result waiting for local tick-thread application.
    pub login_failure: Option<LoginFailure>,
    /// Whether the post-login metadata writes have been queued.
    pub login_persistence_queued: bool,
    /// Whether this login created a new gameplay character slot.
    pub login_needs_server_id: bool,
    /// API-side account id currently linked to this session.
    pub api_account_id: u64,
    /// API-side character id currently linked to this session.
    pub api_character_id: u64,
    pub ltick: u32,
    pub rtick: u32,

    pub prio: i32,

    pub cpl: ClientPlayer,
    pub cmap: [CMap; TILEX * TILEY],
    pub smap: [CMap; TILEX * TILEY],

    // copy of map for comparision
    pub xmap: [Map; TILEX * TILEY],

    // copy of visibility map for comparision
    pub vx: i32,
    pub vy: i32,
    pub visi: [i8; core::constants::VISI_BUFFER_LEN],

    /// Global daylight value used for the most recent visible-map build.
    ///
    /// A value of `-1` forces the first map build for a session to evaluate
    /// every visible tile.
    pub last_dlight: i32,
    /// Viewer perception (`SK_PERCEPT`) used for the most recent visible-map
    /// build (`-1` forces a full refresh on the first build).
    pub last_percept: i32,
    /// Viewer infravision flag used for the most recent visible-map build.
    pub last_infrared: bool,

    /// Light sources found in the view by the latest `plr_getmap`.
    pub light_sources: Vec<core::lighting::LightSource>,
    /// Light sources last sent to the client (`SV_SETLIGHTSOURCES`).
    pub sent_light_sources: Vec<core::lighting::LightSource>,

    pub input: [u8; 128],

    // for compression - we'll use flate2 crate
    pub zs: Option<ZlibEncoder<Vec<u8>>>,

    pub ticker_started: i32,

    /// Active weather kind sent to this player (0 = none).
    ///
    /// Numeric value matches [`core::weather::WeatherKind`]; not persisted
    /// to Valkey — transient per-session state.
    pub weather_kind: u8,
    /// Active weather intensity (0..=255) currently sent to this player.
    pub weather_intensity: u8,
    /// Tick at which the active weather expires; `0` = persistent.
    pub weather_expire_tick: u32,
    /// RGBA tint currently applied to the active weather (server-side cache).
    pub weather_tint: [u8; 4],
    /// Wire flags currently applied to the active weather, including the
    /// admin-override bit (`core::weather::WEATHER_FLAG_OVERRIDE`).
    pub weather_flags: u8,

    /// Grave auto-loot preferences most recently uploaded by the client via
    /// `CmdAutolootConfig`. Transient per-session state; the client owns the
    /// persisted copy and re-sends it after every login.
    pub autoloot: core::autoloot::AutolootConfig,
}

impl ServerPlayer {
    /// Creates a new disconnected server player slot with empty buffers and maps.
    ///
    /// # Returns
    ///
    /// * A default server player slot ready for login/session initialization.
    pub fn new() -> Self {
        let cmap_size = TILEX * TILEY;
        let mut cmap = std::array::from_fn(|_| CMap::default());
        let mut smap = std::array::from_fn(|_| CMap::default());

        // Initialize sprites to SPR_EMPTY as in original code
        for m in 0..cmap_size {
            cmap[m].ba_sprite = SPR_EMPTY as i16;
            smap[m].ba_sprite = SPR_EMPTY as i16;
        }

        Self {
            sock: None,
            addr: 0,
            version: 0,
            race: 0,
            inbuf: [0; 256],
            in_len: 0,
            in_overflow: VecDeque::new(),
            tbuf: vec![0; 16 * TBUFSIZE],
            obuf: vec![0; OBUFSIZE],
            iptr: 0,
            optr: 0,
            tptr: 0,
            state: 0,
            lasttick: 0,
            lasttick2: 0,
            usnr: 0,
            login_ticket: 0,
            login_session_generation: 0,
            login_request_id: None,
            login_deadline_tick: 0,
            login_resolution: None,
            login_failure: None,
            login_persistence_queued: true,
            login_needs_server_id: false,
            api_account_id: 0,
            api_character_id: 0,
            ltick: 0,
            rtick: 0,
            prio: 0,
            cpl: ClientPlayer::default(),
            cmap,
            smap,
            xmap: std::array::from_fn(|_| Map::default()),
            vx: 0,
            vy: 0,
            visi: [0; core::constants::VISI_BUFFER_LEN],
            last_dlight: -1,
            last_percept: -1,
            last_infrared: false,
            light_sources: Vec::new(),
            sent_light_sources: Vec::new(),
            input: [0; 128],
            zs: None,
            ticker_started: 0,
            weather_kind: 0,
            weather_intensity: 0,
            weather_expire_tick: 0,
            weather_tint: [0; 4],
            weather_flags: 0,
            autoloot: core::autoloot::AutolootConfig::default(),
        }
    }

    /// Appends inbound bytes delivered by the network I/O worker into `inbuf`,
    /// spilling any excess into `in_overflow`.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Newly received plaintext bytes.
    ///
    /// # Returns
    ///
    /// * `true` if the bytes fit within the inbound overflow cap, or `false` if
    ///   the peer exceeded `MAX_INBOUND_OVERFLOW_BYTES`.
    pub fn push_inbound_bytes(&mut self, bytes: &[u8]) -> bool {
        let mut offset = 0usize;
        if self.in_overflow.is_empty() && self.in_len < self.inbuf.len() {
            let take = (self.inbuf.len() - self.in_len).min(bytes.len());
            self.inbuf[self.in_len..self.in_len + take].copy_from_slice(&bytes[..take]);
            self.in_len += take;
            offset = take;
        }
        let rest = &bytes[offset..];
        if !rest.is_empty() {
            if self.in_overflow.len().saturating_add(rest.len()) > MAX_INBOUND_OVERFLOW_BYTES {
                return false;
            }
            self.in_overflow.extend(rest.iter().copied());
        }
        true
    }

    /// Tops up `inbuf` from `in_overflow` when overflow bytes are queued.
    #[inline]
    pub fn refill_inbuf(&mut self) {
        if self.in_overflow.is_empty() {
            return;
        }
        while self.in_len < self.inbuf.len() {
            let Some(byte) = self.in_overflow.pop_front() else {
                break;
            };
            self.inbuf[self.in_len] = byte;
            self.in_len += 1;
        }
    }

    /// Returns whether a player slot index is in range.
    ///
    /// # Arguments
    ///
    /// * `player_index` - Player slot index to validate.
    ///
    /// # Returns
    ///
    /// * `true` when `player_index` is less than `MAXPLAYER`.
    pub fn is_sane_player(player_index: usize) -> bool {
        player_index < MAXPLAYER
    }
}

/// Creates the game listener with socket options matching the legacy server.
///
/// # Arguments
///
/// * `addr` - IPv4 address and port to bind.
///
/// # Returns
///
/// * `Ok` with a non-blocking listener.
/// * `Err` with details when socket creation, binding, or listening fails.
fn bind_game_listener_at(addr: SocketAddrV4) -> Result<TcpListener, String> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))
        .map_err(|e| format!("Failed to create listener socket: {e}"))?;

    socket
        .set_reuse_address(true)
        .map_err(|e| format!("Failed to set SO_REUSEADDR: {e}"))?;
    socket
        .set_nonblocking(true)
        .map_err(|e| format!("Failed to set listener non-blocking mode: {e}"))?;

    let addr = SockAddr::from(addr);
    socket
        .bind(&addr)
        .map_err(|e| format!("Failed to bind socket: {e}"))?;
    socket
        .listen(GAME_LISTEN_BACKLOG)
        .map_err(|e| format!("Failed to listen on socket: {e}"))?;

    Ok(socket.into())
}

fn kick_matching_ban_target(gs: &mut GameState, target: &BanTarget) -> usize {
    let mut players_to_kick = Vec::new();
    for player_id in 1..core::constants::MAXPLAYER {
        if gs.players[player_id].sock.is_none() {
            continue;
        }
        let matches = match target {
            BanTarget::Account { account_id } => {
                gs.players[player_id].api_account_id == *account_id
            }
            BanTarget::Character { character_id } => {
                gs.players[player_id].api_character_id == *character_id
            }
            BanTarget::Ipv4 { address } => gs.players[player_id].addr == *address,
        };
        if matches {
            players_to_kick.push(player_id);
        }
    }

    let kicked = players_to_kick.len();
    for player_id in players_to_kick {
        let character_id = gs.players[player_id].usnr;
        player::connection::plr_logout(gs, character_id, player_id, LogoutReason::Kicked);
    }
    kicked
}

/// The server runtime object which manages networking and tick timing.
///
/// Holds the listener socket and timing state used by the main loop. Create
/// with `Server::new()` and call `initialize()` prior to running ticks.
pub struct Server {
    last_tick_time: Option<Instant>,

    /// TLS configuration (loaded from `SERVER_TLS_CERT` / `SERVER_TLS_KEY`).
    tls_config: Option<Arc<rustls::ServerConfig>>,

    /// Background event-driven (`mio`) network/TLS I/O worker.
    network_io: Option<NetworkIoWorker>,

    /// Active offloaded `conn_id` currently bound to each player slot
    /// (`0` = no offloaded connection in that slot).
    slot_conn_ids: Vec<u64>,

    /// Reverse lookup from active offloaded `conn_id` to player slot index.
    conn_to_slot: HashMap<u64, usize>,

    /// Connections rejected during accept (e.g. `MAXPLAYER` or preauth cap)
    /// queued to be closed on the next outbound batch.
    pending_io_closes: Vec<u64>,

    /// Sequence number assigned to the next outbound I/O batch.
    next_io_batch_seq: u64,

    /// Sequence number of the batch currently being submitted by the I/O
    /// worker (pipelining depth = 1).
    in_flight_io_batch_seq: Option<u64>,

    /// Cleared `OutboundBatch` recycled from the I/O worker for reuse.
    spare_io_batch: Option<OutboundBatch>,

    /// Tick rate performance statistics buffer.
    tick_perf_stats: StatisticsBuffer<f32>,

    /// Tick-thread network I/O handoff time statistics buffer (ms).
    net_io_perf_stats: StatisticsBuffer<f32>,

    /// Background I/O worker batch submission time statistics buffer (ms).
    io_worker_perf_stats: StatisticsBuffer<f32>,

    /// Measurement interval in ticks for performance statistics.
    measurement_interval: u32,

    /// Background saver handle (only present when using Valkey backend).
    background_saver: Option<BackgroundSaver>,

    /// Dedicated background publisher for `game:live:status` snapshots.
    live_status_publisher: Option<crate::live_status::LiveStatusPublisher>,

    /// Unified background watcher that polls Valkey for admin reloads,
    /// live patches, world actions, and live ban actions.
    admin_watcher: Option<AdminWatcher>,

    /// Counter that drives the rotating save schedule (increments each tick
    /// when using Valkey backend).
    save_tick_counter: u32,

    /// Ticks since the last public live-status publish.
    live_status_tick_counter: u32,

    /// Ticks since the last capacity sample was logged.
    capacity_tick_counter: u32,

    /// Round-robin character index for the periodic wakeup sweep.
    wakeup_idx: usize,

    /// Background worker for Valkey requests initiated by the tick loop.
    tick_valkey_worker: Option<TickValkeyWorker>,

    /// Monotonically increasing identifier for tick-loop Valkey requests.
    next_valkey_request_id: u64,

    /// Completion channel for asynchronous world-action snapshots.
    world_action_save_tx: Option<Sender<SaveCompletion>>,
    world_action_save_rx: Option<Receiver<SaveCompletion>>,

    /// World actions waiting for their snapshot save to complete.
    pending_world_action_saves: HashMap<String, core::world_action_store::WorldActionRequest>,

    /// Worker pool for the per-player view/update fan-out; `None` runs it
    /// serially on the tick thread.
    tick_workers: Option<rayon::ThreadPool>,

    /// Whether the last update pass used the pool; logged on change.
    last_fanout_parallel: Option<bool>,
}

impl Server {
    /// Construct a new `Server` instance with uninitialized socket and
    /// counters. Call `initialize()` to bind the port and set up subsystems.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new`.
    pub fn new() -> Self {
        Server {
            last_tick_time: None,
            tls_config: None,
            network_io: None,
            slot_conn_ids: vec![0; MAXPLAYER],
            conn_to_slot: HashMap::new(),
            pending_io_closes: Vec::new(),
            next_io_batch_seq: 1,
            in_flight_io_batch_seq: None,
            spare_io_batch: Some(OutboundBatch::new()),
            tick_perf_stats: StatisticsBuffer::new(100),
            net_io_perf_stats: StatisticsBuffer::new(100),
            io_worker_perf_stats: StatisticsBuffer::new(100),
            measurement_interval: 20,
            background_saver: None,
            live_status_publisher: None,
            admin_watcher: None,
            save_tick_counter: 0,
            live_status_tick_counter: 0,
            capacity_tick_counter: 0,
            wakeup_idx: 1,
            tick_valkey_worker: None,
            next_valkey_request_id: 0,
            world_action_save_tx: None,
            world_action_save_rx: None,
            pending_world_action_saves: HashMap::new(),
            tick_workers: None,
            last_fanout_parallel: None,
        }
    }

    /// Check whether an item carried by a player is a 'labyrinth' item and
    /// remove it when the player is inside designated lab coordinates.
    ///
    /// This mirrors the original `tmplabcheck` behavior and sets `used` to
    /// `USE_EMPTY` and transfers ownership back to God when appropriate.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `item_idx` - The item index to check.
    fn tmplabcheck(gs: &mut GameState, item_idx: usize) {
        let cn = gs.items[item_idx].carried as usize;
        if cn == 0 || !ServerPlayer::is_sane_player(cn) {
            return;
        }

        // player is inside a lab?
        if gs.characters[cn].temple_x != 512
            && gs.characters[cn].temple_x != 558
            && gs.characters[cn].temple_x != 813
        {
            return;
        }

        God::take_from_char(gs, item_idx, cn);
        gs.items[item_idx].used = core::constants::USE_EMPTY;

        log::warn!(
            "Removed Lab Item {} from player {}",
            gs.items[item_idx].get_name(),
            cn
        );
    }

    /// Initialize the server: bind listening socket and initialize subsystems.
    ///
    /// Actions performed:
    /// - Bind to 0.0.0.0:5555 and set the socket non-blocking
    /// - Initialize the `PLAYERS` array, `State`, `NetworkManager` and other
    ///   subsystems
    /// - Mark repository data as dirty and perform startup cleanup (force
    ///   logout of active characters from prior runs)
    ///
    /// Returns an error if socket bind or subsystem initialization fails.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success.
    /// * `Err(String)` if socket bind or subsystem initialization fails.
    pub fn initialize(&mut self, gs: &mut GameState) -> Result<(), String> {
        // Load TLS configuration (mandatory) before doing expensive startup work.
        let tls_config =
            tls::load_tls_config().map_err(|e| format!("TLS initialization failed: {e}"))?;
        self.tls_config = Some(tls_config);

        let workers = player::update::resolve_tick_worker_count();
        self.tick_workers = player::update::build_tick_worker_pool(workers);

        // Start the worker before startup logout so metadata cleanup also stays
        // off the server thread.
        log::info!("Starting tick-loop Valkey worker thread...");
        let tick_valkey_worker = TickValkeyWorker::spawn();
        gs.set_tick_valkey_client(tick_valkey_worker.client());
        self.tick_valkey_worker = Some(tick_valkey_worker);

        // Log out all active characters left over from the previous run. A clean
        // shutdown logs everyone out before its final save, so any player still
        // active here was online when the server died and gets a lag scroll.
        for i in 0..core::constants::MAXCHARS {
            let should_logout = gs.characters[i].used == core::constants::USE_ACTIVE
                && gs.characters[i].flags & CharacterFlags::Player.bits() != 0;

            if !should_logout {
                continue;
            }

            log::info!(
                "Logging out character '{}' on server startup",
                gs.characters[i].get_name(),
            );

            player::connection::plr_logout(gs, i, 0, LogoutReason::Crash);
        }

        // Initialize subsystems
        crate::lab9::lab9_initialize(gs);
        populate::reset_changed_items(gs);

        log::info!("Checking for lab items on players...");
        for n in 1..core::constants::MAXITEM {
            if gs.items[n].used == core::constants::USE_EMPTY {
                continue;
            }
            if gs.items[n].has_laby_destroy() {
                Self::tmplabcheck(gs, n);
            }
            if gs.items[n].has_soulstone() {
                let max_damage = gs.items[n].max_damage;
                if max_damage == 0 {
                    gs.items[n].max_damage = 60000;
                    let name = gs.items[n].get_name();
                    log::info!("Set {} ({}) max_damage to 60000", name, n);
                }
            }
        }

        log::info!("Validating character template positions...");
        for n in 1..core::constants::MAXTCHARS {
            if gs.character_templates[n].used == core::constants::USE_EMPTY {
                continue;
            }

            let x = gs.character_templates[n].data[29] % core::constants::SERVER_MAPX;
            let y = gs.character_templates[n].data[29] / core::constants::SERVER_MAPX;

            if x == 0 && y == 0 {
                continue;
            }

            let ch_x = i32::from(gs.character_templates[n].x);
            let ch_y = i32::from(gs.character_templates[n].y);

            if (x - ch_x).abs() + (y - ch_y).abs() > 200 {
                log::error!(
                    "RESET {} ({}): {} {} -> {} {}",
                    n,
                    gs.character_templates[n].get_name(),
                    ch_x,
                    ch_y,
                    x,
                    y
                );
                return Result::Err("Character template has invalid resting position.".to_owned());
            }
        }

        // First-boot world initialization: when seeded from a character-free
        // snapshot (or one with only pre-seeded offline bot players), rebuild
        // static lighting, synchronously spawn all respawnable NPCs, and
        // persist the populated world to Valkey before accepting any client
        // connections. Subsequent restarts see existing NPCs and skip this step.
        if !populate::has_any_non_player_characters(gs) {
            log::info!(
                "Loaded world has no NPCs; rebuilding map lighting and populating initial NPCs..."
            );
            let stats = populate::populate_initial_world(gs);
            log::info!(
                "Initial world population complete: spawned {} NPCs ({} via fuzzy placement, {} scheduled for retry, {} permanently skipped), character_cnt={}, item_cnt={}.",
                stats.spawned,
                stats.fuzzy_spawned,
                stats.scheduled_retries,
                stats.failed,
                gs.globals.character_cnt,
                gs.globals.item_cnt,
            );
            gs.globals.set_dirty(false);
            gs.save().map_err(|e| {
                format!("Failed to persist initially populated world to Valkey: {e}")
            })?;
            log::info!("Persisted initially populated world state to Valkey.");
        }

        // Mark data as dirty so a crash before clean shutdown is detectable.
        gs.globals.set_dirty(true);

        // Create and configure TCP socket after the world is initialized and
        // ready to serve clients, then hand it to the background `mio` I/O
        // worker so accept, TLS handshakes, and socket I/O stay off the tick thread.
        let listener =
            bind_game_listener_at(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, GAME_SERVER_PORT))?;
        let network_io = NetworkIoWorker::spawn(
            listener,
            self.tls_config.clone(),
            TLS_HANDSHAKE_TIMEOUT,
            MAX_PENDING_HANDSHAKES,
            OBUFSIZE,
        )?;
        self.network_io = Some(network_io);
        log::info!("Socket bound to port {}", GAME_SERVER_PORT);
        log::info!("TLS enabled — background mio network I/O worker listening on port 5555");

        // Always spawn the background Valkey saver.
        log::info!("Starting background Valkey saver thread...");
        self.background_saver = Some(background_saver::spawn());

        // Spawn the dedicated live-status publisher and publish on tick 1 so
        // `/world/time` reports LIVE immediately after startup.
        self.live_status_publisher = Some(crate::live_status::LiveStatusPublisher::spawn());
        self.live_status_tick_counter = core::live_status_store::LIVE_STATUS_INTERVAL_TICKS;

        let (world_action_save_tx, world_action_save_rx) = mpsc::channel();
        self.world_action_save_tx = Some(world_action_save_tx);
        self.world_action_save_rx = Some(world_action_save_rx);

        // Spawn the unified admin watcher.
        self.admin_watcher = AdminWatcher::spawn();

        log::info!(
            "Capacity monitor enabled (every {} s)",
            crate::capacity_monitor::CHECK_INTERVAL_TICKS / core::constants::TICKS as u32
        );
        // Sample on the first tick so startup fill levels are logged right away.
        self.capacity_tick_counter = crate::capacity_monitor::CHECK_INTERVAL_TICKS;

        Ok(())
    }

    /// Advance the server by a single scheduling tick.
    ///
    /// When it's time, `tick` will call `game_tick()` to run world logic, then
    /// compress and send tick updates to players, perform slower network I/O
    /// periodically (every 8 ticks), and finally sleep to maintain the target
    /// tick rate.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    pub fn tick(&mut self, gs: &mut GameState) {
        // Initialize last_tick_time if not set (equivalent to: if (ltime == 0) ltime = timel())
        if self.last_tick_time.is_none() {
            self.last_tick_time = Some(Instant::now());
        }

        // Drain any inbound packets/accepts/closes already collected by the
        // background I/O worker so commands arriving during sleep are handled
        // in this tick rather than waiting an extra tick.
        self.drain_network_events(gs);

        let now = Instant::now();
        let last_time = self.last_tick_time.unwrap();

        // Check if it's time for a game tick (equivalent to: if (ttime > ltime))
        if now > last_time {
            let pre_tick_time = Instant::now();

            self.last_tick_time =
                Some(last_time + Duration::from_micros(core::constants::TICK as u64));

            // Call main game tick (equivalent to: tick() in C++)
            core::measure!(self.game_tick(gs));

            // Compress and send tick data to clients
            core::measure!(self.compress_ticks(gs));

            let new_now = Instant::now();
            let new_last = self.last_tick_time.unwrap();

            // Check if server is running too slow (serious slowness detection)
            // In the original C++ this threshold was `TICK * TICKS * 10` (10 seconds).
            if new_now > new_last + Duration::from_secs(10) {
                log::warn!("Server too slow");
                self.last_tick_time = Some(new_now);
            }

            let post_tick_time = Instant::now();

            if gs
                .globals
                .ticker
                .unsigned_abs()
                .is_multiple_of(self.measurement_interval)
            {
                let tick_duration =
                    post_tick_time.duration_since(pre_tick_time).as_secs_f32() * 1000.0;
                self.tick_perf_stats.push(tick_duration);

                const DESIRED_TICK_TIME_MS: f32 = core::constants::TICK as f32 / 1000.0; // 1000 microseconds per millisecond

                gs.globals.load = ((tick_duration / DESIRED_TICK_TIME_MS) * 100.0) as i64;

                // TODO: Update this to be a proper moving average of the load
                // gs.globals.load_avg = self.tick_perf_stats.stats().mean as i32;

                log::info!(
                    target: "perf",
                    "Tick time: {:.2} ms (max: {:.2} ms), Load: {:.2}%",
                    tick_duration,
                    self.tick_perf_stats.stats().max,
                    gs.globals.load,
                );
            }
        }

        // Hand off outbound frames to the background I/O worker (enforcing the
        // 1-tick pipeline bound) and drain any newly arrived worker events.
        let pre_io_time = Instant::now();
        core::measure!(self.handle_network_io(gs));

        if gs
            .globals
            .ticker
            .unsigned_abs()
            .is_multiple_of(self.measurement_interval)
        {
            let io_duration = Instant::now().duration_since(pre_io_time).as_secs_f32() * 1000.0;
            self.net_io_perf_stats.push(io_duration);

            log::info!(
                target: "perf",
                "Network I/O time: {:.2} ms (max: {:.2} ms)",
                io_duration,
                self.net_io_perf_stats.stats().max,
            );

            let worker_stats = self.io_worker_perf_stats.stats();
            if worker_stats.max > 0.0 {
                log::info!(
                    target: "perf",
                    "Network I/O worker batch time: {:.2} ms (max: {:.2} ms)",
                    worker_stats.mean,
                    worker_stats.max,
                );
            }
        }

        // Sleep for remaining time until next tick
        let current_time = Instant::now();
        let target_time = self.last_tick_time.unwrap();

        if current_time < target_time {
            let sleep_duration = target_time.duration_since(current_time);
            std::thread::sleep(sleep_duration);
        }
    }

    /// Execute the main game tick logic.
    ///
    /// Responsibilities include:
    /// - Updating tick-rate statistics
    /// - Incrementing global counters and uptime
    /// - Driving player ticks and processing commands
    /// - Running character and NPC actions, expiration checks, and body handling
    /// - Updating global statistics and letting subsystems tick (populate, effects,
    ///   item driver)
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn game_tick(&mut self, gs: &mut GameState) {
        // Get current hour for statistics
        let hour = chrono::Local::now().hour() as usize;

        // Increment global tick counters
        gs.globals.ticker = gs.globals.ticker.wrapping_add(1);
        gs.globals.uptime = gs.globals.uptime.wrapping_add(1);
        gs.globals.uptime_per_hour[hour] = gs.globals.uptime_per_hour[hour].wrapping_add(1);

        let ticker = gs.globals.ticker;
        core::measure!(gs.tick_element_switch_states(ticker));
        crate::dialogue::tick(gs);

        // Background save scheduling (Valkey only)
        core::measure!(self.maybe_enqueue_background_save(gs));
        self.maybe_publish_live_status(gs);
        self.maybe_sample_capacity(gs);

        core::measure!(
            "weather.area_system_tick",
            crate::state::weather::area_weather_system_tick(gs)
        );

        // Send tick to players and count online
        let online = core::measure!("player.tick_and_online_count", {
            let mut online = 0;
            for n in 1..gs.players.len() {
                if gs.players[n].sock.is_none() {
                    continue;
                }
                let state = gs.players[n].state;
                let is_normal_or_exit =
                    state == core::constants::ST_NORMAL || state == core::constants::ST_EXIT;
                let is_normal = state == core::constants::ST_NORMAL;

                if !is_normal_or_exit {
                    continue;
                }

                player::tick::plr_tick(gs, n);
                crate::state::weather::weather_tick(gs, n);

                if is_normal {
                    online += 1;
                }
            }
            online
        });

        // Update max online statistics
        if online > gs.globals.max_online {
            gs.globals.max_online = online;
        }
        if online > gs.globals.max_online_per_hour[hour] {
            gs.globals.max_online_per_hour[hour] = online;
        }

        // Check for player commands and translate to character commands
        core::measure!("player.process_commands_and_idle", {
            for n in 1..gs.players.len() {
                if gs.players[n].sock.is_none() {
                    continue;
                }

                // Process all pending commands (16 bytes each)
                loop {
                    gs.players[n].refill_inbuf();
                    if gs.players[n].in_len < 16 || gs.players[n].sock.is_none() {
                        break;
                    }

                    player::plr_cmd(gs, n);

                    gs.players[n].in_len -= 16;
                    gs.players[n].inbuf.copy_within(16..256, 0);
                }

                player::tick::plr_idle(gs, n);
            }
        });

        // Resolve worker results before advancing login state so a completed
        // login can be applied during this tick without another Valkey call.
        self.drain_tick_valkey_events(gs);

        // Do login stuff for players not in normal state
        core::measure!("player.tick_login_state", {
            for n in 1..gs.players.len() {
                if gs.players[n].sock.is_none() {
                    continue;
                }
                if gs.players[n].state == core::constants::ST_NORMAL {
                    continue;
                }

                player::tick::plr_state(gs, n);
                if gs.players[n].state == core::constants::ST_LOGIN {
                    self.process_pending_login(gs, n);
                }
            }
        });

        self.queue_login_persistence(gs);

        // Send changes to players in normal state
        core::measure!("player.send_normal_state_updates", {
            let summary = player::update::run_player_updates(gs, self.tick_workers.as_ref());

            if summary.players_updated > 0 && self.last_fanout_parallel != Some(summary.parallel) {
                log::info!(
                    "Player update fan-out now {} ({} players)",
                    if summary.parallel {
                        "parallel"
                    } else {
                        "serial"
                    },
                    summary.players_updated
                );
                self.last_fanout_parallel = Some(summary.parallel);
            }

            // Per-call `measure!` would emit one log line per player per tick
            // (tens of thousands per second at load) and dominate the very
            // profile it is meant to inform, so log the summed split once.
            // When the pool is used these are CPU totals across workers, not
            // wall time; the enclosing measure! is the wall time.
            #[cfg(feature = "measure-time")]
            if summary.players_updated > 0 {
                log::info!(
                    target: "perf",
                    "[measure-time] player.getmap took {:?}",
                    summary.timings.getmap
                );
                log::info!(
                    target: "perf",
                    "[measure-time] player.change took {:?}",
                    summary.timings.change
                );
                log::info!(
                    target: "perf",
                    "[measure-time] player.update_fanout players={} parallel={}",
                    summary.players_updated,
                    summary.parallel
                );
            }
        });

        // Let characters act
        let mut cnt = 0;
        let mut awake = 0;
        let mut body = 0;
        let mut plon = 0;

        // Wakeup mechanism (every 64 ticks)
        if (ticker & 63) == 0 {
            self.wakeup_character(gs);
        }

        core::measure!("character.main_tick", {
            for n in 1..core::constants::MAXCHARS {
                if gs.characters[n].used == core::constants::USE_EMPTY {
                    continue;
                }
                cnt += 1;

                // These checks run in sequence, as in the original server. A
                // corpse that is also flagged for update must still stop at
                // the body check: letting it reach `plr_act` gives a dead NPC
                // a driver tick, and it reserves tiles it will never enter.
                if gs.characters[n].flags & CharacterFlags::Update.bits() != 0 {
                    gs.really_update_char(n);
                    gs.characters[n].flags &= !CharacterFlags::Update.bits();
                }

                if gs.characters[n].used == core::constants::USE_NONACTIVE
                    && (n & 1023) == (ticker as usize & 1023)
                {
                    self.check_expire(gs, n);
                }

                if gs.characters[n].flags & CharacterFlags::Body.bits() != 0 {
                    if gs.characters[n].flags & CharacterFlags::Player.bits() == 0 {
                        gs.characters[n].data[98] += 1;
                        if gs.characters[n].data[98] > (core::constants::TICKS * 60 * 30) {
                            log::info!("Removing lost body for character {}", n);
                            God::destroy_items(gs, n);
                            gs.characters[n].used = core::constants::USE_EMPTY;
                            continue;
                        }
                    }
                    body += 1;
                    continue;
                }

                // Reduce single awake timer
                if gs.characters[n].data[92] > 0 {
                    gs.characters[n].data[92] -= 1;
                }

                // Check if character should be active
                if gs.characters[n].status < 8 && !self.group_active(gs, n) {
                    continue;
                }

                awake += 1;

                if gs.characters[n].used == core::constants::USE_ACTIVE {
                    // Periodic validation
                    if (n & 1023) == (ticker as usize & 1023) && !self.check_valid(gs, n) {
                        continue;
                    }

                    gs.characters[n].current_online_time += 1;
                    gs.characters[n].total_online_time += 1;

                    let is_player_or_usurp =
                        (gs.characters[n].flags & CharacterFlags::Player.bits() != 0)
                            || (gs.characters[n].flags & CharacterFlags::Usurp.bits() != 0);
                    let is_player = gs.characters[n].flags & CharacterFlags::Player.bits() != 0;
                    let is_visible = gs.characters[n].flags & CharacterFlags::Invisible.bits() == 0;

                    if is_player_or_usurp {
                        gs.globals.total_online_time += 1;
                        gs.globals.online_per_hour[hour] += 1;

                        if is_player {
                            if gs.characters[n].data[71] > 0 {
                                gs.characters[n].data[71] -= 1;
                            }
                            if gs.characters[n].data[72] > 0 {
                                gs.characters[n].data[72] -= 1;
                            }

                            if is_visible {
                                plon += 1;
                            }
                        }
                    }

                    player::tick::plr_act(gs, n);
                }

                gs.do_regenerate(n);
            }
        });

        // Update global stats
        gs.globals.character_cnt = cnt;
        gs.globals.awake = awake;
        gs.globals.body = body;
        gs.globals.players_online = plon;

        // Run subsystem ticks
        core::measure!(populate::pop_tick(gs));
        core::measure!(EffectManager::effect_tick(gs));
        core::measure!(driver::item_tick(gs));
        core::measure!(crate::aura::logic::tick_auras(gs, ticker));

        core::measure!(self.global_tick(gs));
    }

    /// Drain completed Valkey worker events without waiting for the worker.
    ///
    /// Login results are accepted only when the player slot still represents
    /// the request's session. This prevents a late result from affecting a
    /// connection that reused the same slot.
    fn drain_tick_valkey_events(&mut self, gs: &mut GameState) {
        let mut events = Vec::new();
        if let Some(worker) = self.tick_valkey_worker.as_ref() {
            while let Some(event) = worker.try_recv() {
                events.push(event);
            }
        }

        for event in events {
            match event {
                TickValkeyEvent::LoginResolved { request, result } => {
                    let Some(player) = gs.players.get_mut(request.player_id) else {
                        log::warn!(
                            "Discarding login result {} for invalid player slot {}",
                            request.request_id,
                            request.player_id
                        );
                        continue;
                    };

                    let request_matches = player.sock.is_some()
                        && player.state == core::constants::ST_LOGIN
                        && player.login_session_generation == request.session_generation
                        && player.login_request_id == Some(request.request_id);
                    if !request_matches {
                        log::warn!(
                            "Discarding stale login result {} for player {}",
                            request.request_id,
                            request.player_id
                        );
                        continue;
                    }

                    player.login_request_id = None;
                    player.login_deadline_tick = 0;
                    match result {
                        Ok(resolution) => player.login_resolution = Some(resolution),
                        Err(failure) => player.login_failure = Some(failure),
                    }
                }
                TickValkeyEvent::WriteCompleted { operation, result } => {
                    if let Err(error) = result {
                        log::warn!("Asynchronous Valkey {} failed: {}", operation, error);
                    }
                }
                TickValkeyEvent::BanWriteCompleted { request, result } => {
                    self.apply_ban_write_result(gs, request, result);
                }
                TickValkeyEvent::AdminStatusCompleted { request_id, result } => {
                    if let Err(error) = result {
                        log::warn!(
                            "Valkey admin status write for {} failed: {}",
                            request_id,
                            error
                        );
                    }
                }
                TickValkeyEvent::ActionStatusCompleted { request_id, result } => {
                    if let Err(error) = result {
                        log::warn!(
                            "Valkey admin action status write for {} failed: {}",
                            request_id,
                            error
                        );
                    }
                }
            }
        }
    }

    fn queue_admin_status(&self, kind: AdminStatusKind, request_id: String) {
        let Some(worker) = self.tick_valkey_worker.as_ref() else {
            log::warn!("Cannot queue admin status {request_id}: Valkey worker unavailable");
            return;
        };
        if worker
            .submit_admin_status(kind, request_id.clone())
            .is_err()
        {
            log::warn!("Failed to queue admin status {request_id}");
        }
    }

    fn apply_ban_write_result(
        &mut self,
        gs: &mut GameState,
        request: server::valkey::tick_worker::BanWriteRequest,
        result: Result<BanWriteResult, String>,
    ) {
        let issuer = request.issuer_character;
        let (target, message) = match (request.action, result) {
            (BanWriteAction::Upsert(record), Ok(BanWriteResult::Upserted(_))) => {
                let kicked = kick_matching_ban_target(gs, &record.target);
                let target_value = match &record.target {
                    BanTarget::Ipv4 { address } => Ipv4Addr::from(*address).to_string(),
                    _ => record.target.value(),
                };
                let message = format!(
                    "Added {} ban for {} ({} online session(s) kicked).\n",
                    record.target.scope(),
                    target_value,
                    kicked
                );
                (record.target, message)
            }
            (BanWriteAction::Remove(target), Ok(BanWriteResult::Removed(true))) => (
                target.clone(),
                format!("Removed {} ban for {}.\n", target.scope(), target.value()),
            ),
            (BanWriteAction::Remove(target), Ok(BanWriteResult::Removed(false))) => (
                target.clone(),
                format!("No active {} ban for {}.\n", target.scope(), target.value()),
            ),
            (BanWriteAction::Upsert(record), Err(error)) => {
                (record.target, format!("Failed to add ban: {}\n", error))
            }
            (BanWriteAction::Remove(target), Err(error)) => {
                (target, format!("Failed to remove ban: {}\n", error))
            }
            (_, Ok(unexpected)) => {
                log::error!("Unexpected durable ban result: {unexpected:?}");
                return;
            }
        };

        if issuer < gs.characters.len() && core::types::Character::is_sane_character(issuer) {
            let color = if message.starts_with("Failed") {
                core::types::FontColor::Red
            } else if message.starts_with("No active") {
                core::types::FontColor::Yellow
            } else {
                core::types::FontColor::Green
            };
            gs.do_character_log(issuer, color, &message);
        } else {
            log::info!(
                "Durable ban result for {}: {}",
                target.value(),
                message.trim()
            );
        }
    }

    /// Submit one pending login to the Valkey worker or expire it locally.
    fn process_pending_login(&mut self, gs: &mut GameState, player_id: usize) {
        let ticker = gs.globals.ticker as u32;
        let player = &mut gs.players[player_id];

        if player.login_request_id.is_some() {
            let deadline_reached = ticker.wrapping_sub(player.login_deadline_tick) < (u32::MAX / 2);
            if deadline_reached {
                log::warn!("Login resolution timed out for player {}", player_id);
                player.login_request_id = None;
                player.login_resolution = None;
                player.login_failure = None;
                player::connection::plr_logout(gs, 0, player_id, LogoutReason::Failure);
            }
            return;
        }

        if player.login_resolution.is_some() || player.login_failure.is_some() {
            return;
        }

        let Some(worker) = self.tick_valkey_worker.as_ref() else {
            player.login_failure = Some(LoginFailure {
                kind: LoginFailureKind::Valkey,
                message: "tick-loop Valkey worker is unavailable".to_owned(),
            });
            return;
        };

        if player.login_ticket == 0 {
            player.login_failure = Some(LoginFailure {
                kind: LoginFailureKind::TicketMissing,
                message: "login attempt did not include an API ticket".to_owned(),
            });
            return;
        }

        self.next_valkey_request_id = self.next_valkey_request_id.wrapping_add(1);
        let request = LoginRequest {
            request_id: self.next_valkey_request_id,
            player_id,
            session_generation: player.login_session_generation,
            ticket: player.login_ticket,
            address: player.addr,
        };
        player.login_request_id = Some(request.request_id);
        player.login_deadline_tick = ticker.wrapping_add(LOGIN_RESOLUTION_TIMEOUT_TICKS);

        if worker.submit_login(request.clone()).is_err() {
            player.login_request_id = None;
            player.login_deadline_tick = 0;
            player.login_failure = Some(LoginFailure {
                kind: LoginFailureKind::Valkey,
                message: format!("failed to queue login request {}", request.request_id),
            });
        }
    }

    /// Queue post-login API metadata writes without waiting for Valkey.
    fn queue_login_persistence(&self, gs: &mut GameState) {
        let Some(worker) = self.tick_valkey_worker.as_ref() else {
            return;
        };

        for player_id in 1..gs.players.len() {
            let player = &mut gs.players[player_id];
            if player.state != core::constants::ST_NORMAL
                || player.login_persistence_queued
                || player.api_character_id == 0
                || player.usnr == 0
                || player.usnr >= gs.characters.len()
            {
                continue;
            }

            let character_id = player.api_character_id;
            let server_id = player.usnr as u32;
            let server_id_queued = !player.login_needs_server_id
                || worker.submit_server_id(character_id, server_id).is_ok();
            let metadata_queued = worker
                .submit_selection_metadata(character_id, &gs.characters[player.usnr])
                .is_ok();
            if !server_id_queued || !metadata_queued {
                log::warn!(
                    "Failed to queue login persistence for API character {character_id}; will retry"
                );
            }
            player.login_persistence_queued = server_id_queued && metadata_queued;
        }
    }

    /// Wake up one character in a round-robin fashion.
    ///
    /// This sets the single-character awake timer (`data[92]`) for one template
    /// index each call, cycling through `MAXCHARS` over time.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn wakeup_character(&mut self, gs: &mut GameState) {
        // Wakeup one character per 64 ticks
        if self.wakeup_idx >= core::constants::MAXCHARS {
            self.wakeup_idx = 1;
        }

        gs.characters[self.wakeup_idx].data[92] = core::constants::TICKS * 60;
        self.wakeup_idx += 1;
    }

    /// Return true if the character `cn` should be considered active.
    ///
    /// Characters are active if they are players/usurpers, flagged with
    /// `NoSleep`, currently `USE_ACTIVE`, or have a non-zero single-awake
    /// timer (`data[92]`).
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state.
    /// * `cn` - Character index to check.
    ///
    /// # Returns
    ///
    /// * `true` if the character should be considered active.
    fn group_active(&self, gs: &GameState, cn: usize) -> bool {
        if ((gs.characters[cn].flags & CharacterFlags::Player.bits() != 0)
            || (gs.characters[cn].flags & CharacterFlags::Usurp.bits() != 0)
            || (gs.characters[cn].flags & CharacterFlags::NoSleep.bits() != 0))
            && gs.characters[cn].used == core::constants::USE_ACTIVE
        {
            return true;
        }
        if gs.characters[cn].data[92] > 0 {
            return true;
        }
        false
    }

    /// Check whether a non-active character `cn` should be expired/erased.
    ///
    /// Uses a tiered expiration policy based on total points and last login
    /// date (e.g., zero-point characters are removed after 3 days; higher
    /// ranks get longer grace periods). When expiration triggers, the
    /// character is marked `USE_EMPTY` and logged.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `cn` - Character index to check.
    fn check_expire(&self, gs: &mut GameState, cn: usize) {
        // Check character expiration similar to the original C++ logic.

        let week: i64 = 60 * 60 * 24 * 7;
        let day: i64 = 60 * 60 * 24;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        let points_tot = gs.characters[cn].points_tot;
        let login_date = gs.characters[cn].login_date;

        let mut erase = false;
        let pts = i64::from(points_tot);
        let ld = i64::from(login_date);

        if pts == 0 {
            if ld + 3 * day < now {
                erase = true;
            }
        } else if pts < 10_000 {
            if ld + week < now {
                erase = true;
            }
        } else if pts < 100_000 {
            if ld + 2 * week < now {
                erase = true;
            }
        } else if pts < 1_000_000 {
            if ld + 4 * week < now {
                erase = true;
            }
        } else {
            if ld + 6 * week < now {
                erase = true;
            }
        }

        if erase {
            let total_exp = gs.characters[cn].points_tot;
            log::info!(
                "erased player {}, {} exp",
                gs.characters[cn].get_name(),
                total_exp,
            );
            gs.erase_api_character_slot(cn);
            gs.characters[cn].used = core::constants::USE_EMPTY;
        }
    }

    /// Validate character `cn`'s internal consistency and position.
    ///
    /// Performs several checks ported from the original C++ server:
    /// - Bounds checks for `x`/`y` coordinates
    /// - Map tile ownership consistency (`map[idx].ch`)
    /// - Inventory consistency (carried, depot, worn, spell slots)
    /// - Special-case checks (building mode, stoned non-player target validity)
    ///
    /// Returns `true` if character passes validation; otherwise cleans up and
    /// returns `false`.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `cn` - Character index to validate.
    ///
    /// # Returns
    ///
    /// * `true` if the character passes validation.
    fn check_valid(&self, gs: &mut GameState, cn: usize) -> bool {
        // Full validation ported from the original C++ check_valid

        // Bounds check
        let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
        if x < 1
            || y < 1
            || x > (core::constants::SERVER_MAPX as i16 - 2)
            || y > (core::constants::SERVER_MAPY as i16 - 2)
        {
            log::warn!(
                "Killed character {} ({}) for invalid data",
                gs.characters[cn].get_name(),
                cn
            );
            // Best-effort: destroy carried items and mark as unused
            God::destroy_items(gs, cn);
            gs.erase_api_character_slot(cn);
            gs.characters[cn].used = core::constants::USE_EMPTY;
            return false;
        }

        // Map consistency check: map[n].ch should point to this character
        let map_idx = (x as usize) + (y as usize) * core::constants::SERVER_MAPX as usize;
        let map_ch = gs.map[map_idx].ch as usize;
        if map_ch != cn {
            log::warn!(
                "Not on map (map has {}), fixing char {} at {}",
                map_ch,
                cn,
                gs.characters[cn].get_name()
            );

            if map_ch != 0 {
                // Try to drop character items near their position as in original
                let (cx, cy) = (gs.characters[cn].x as usize, gs.characters[cn].y as usize);
                if !God::drop_char_fuzzy_large(gs, cn, cx, cy, cx, cy) {
                    // couldn't drop items; leave as-is (original tried a few options)
                }
            } else {
                // claim the map tile for this character
                gs.map[map_idx].ch = cn as u32;
            }
        }

        // Validate carried items (inventory)
        for slot in 0..40 {
            let in_id = gs.characters[cn].item[slot] as usize;
            if in_id != 0 {
                let bad = gs.items[in_id].carried as usize != cn
                    || gs.items[in_id].used != core::constants::USE_ACTIVE;
                if bad {
                    log::warn!(
                        "Reset item {} ({},{}) from char {} ({})",
                        in_id,
                        gs.items[in_id].get_name(),
                        gs.items[in_id].used,
                        cn,
                        gs.characters[cn].get_name(),
                    );
                    gs.characters[cn].item[slot] = 0;
                }
            }
        }

        // Validate depot items across Tab 1 and any extra depot tabs
        for slot in 0..62 {
            let in_id = gs.characters[cn].depot[slot] as usize;
            if in_id != 0 {
                let bad = gs.items[in_id].carried as usize != cn
                    || gs.items[in_id].used != core::constants::USE_ACTIVE;
                if bad {
                    log::warn!(
                        "Reset depot item {} ({},{}) from char {} ({})",
                        in_id,
                        gs.items[in_id].get_name(),
                        gs.items[in_id].used,
                        cn,
                        gs.characters[cn].get_name()
                    );
                    gs.characters[cn].depot[slot] = 0;
                }
            }
        }
        if let Some(extra) = gs.depot_tabs.get_mut(&(cn as u32)) {
            for (tab_idx, tab) in extra.tabs.iter_mut().enumerate() {
                for slot in 0..62 {
                    let in_id = tab[slot] as usize;
                    if in_id != 0 {
                        let bad = gs.items[in_id].carried as usize != cn
                            || gs.items[in_id].used != core::constants::USE_ACTIVE;
                        if bad {
                            log::warn!(
                                "Reset depot tab {} item {} ({},{}) from char {} ({})",
                                tab_idx + 2,
                                in_id,
                                gs.items[in_id].get_name(),
                                gs.items[in_id].used,
                                cn,
                                gs.characters[cn].get_name()
                            );
                            tab[slot] = 0;
                        }
                    }
                }
            }
        }

        // Validate worn and spell items
        for slot in 0..20 {
            let worn_id = gs.characters[cn].worn[slot] as usize;
            if worn_id != 0 {
                let bad = gs.items[worn_id].carried as usize != cn
                    || gs.items[worn_id].used != core::constants::USE_ACTIVE;
                if bad {
                    log::warn!(
                        "Reset worn item {} ({},{}) from char {} ({})",
                        worn_id,
                        gs.items[worn_id].get_name(),
                        gs.items[worn_id].used,
                        cn,
                        gs.characters[cn].get_name()
                    );
                    gs.characters[cn].worn[slot] = 0;
                }
            }

            let spell_id = gs.characters[cn].spell[slot] as usize;
            if spell_id != 0 {
                let bad = gs.items[spell_id].carried as usize != cn
                    || gs.items[spell_id].used != core::constants::USE_ACTIVE;
                if bad {
                    log::debug!(
                        "Reset spell item {} from char {}.",
                        gs.items[spell_id].get_name(),
                        gs.characters[cn].get_name()
                    );
                    gs.characters[cn].spell[slot] = 0;
                }
            }
        }

        // If stoned and not a player, verify the stoned target is valid
        let is_stoned_nonplayer = (gs.characters[cn].flags & CharacterFlags::Stoned.bits()) != 0
            && (gs.characters[cn].flags & CharacterFlags::Player.bits()) == 0;
        if is_stoned_nonplayer {
            let co = gs.characters[cn].data[63] as usize;
            let ok = co != 0 && gs.characters[co].used == core::constants::USE_ACTIVE;
            if !ok {
                gs.characters[cn].flags &= !CharacterFlags::Stoned.bits();
                log::info!("oops, stoned removed");
            }
        }

        true
    }

    /// Handle global (world) time progression and daily events.
    ///
    /// Advances `mdtime`, rolls day/year counters, updates daylight/moon phase
    /// and, when a new day begins, performs daily maintenance such as depot
    /// payments and miscellaneous per-player adjustments.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn global_tick(&self, gs: &mut GameState) {
        // Port of svr_glob.cpp::global_tick
        const MD_HOUR: i32 = 3600;
        const MD_DAY: i32 = MD_HOUR * 24;
        const MD_YEAR: i32 = 300;

        // Increment mdtime and compute day rollover + daylight/moon state
        gs.globals.mdtime += 1;

        let mut day_rolled = false;
        if gs.globals.mdtime >= MD_DAY {
            gs.globals.mdday += 1;
            gs.globals.mdtime = 0;
            day_rolled = true;
            log::info!(
                "day {} of the year {} begins",
                gs.globals.mdday,
                gs.globals.mdyear
            );
        }

        if gs.globals.mdday >= MD_YEAR {
            gs.globals.mdyear += 1;
            gs.globals.mdday = 1;
        }

        if gs.globals.mdtime < MD_HOUR * 6 {
            gs.globals.dlight = 0;
        } else if gs.globals.mdtime < MD_HOUR * 7 {
            gs.globals.dlight = (gs.globals.mdtime - MD_HOUR * 6) * 255 / MD_HOUR;
        } else if gs.globals.mdtime < MD_HOUR * 22 {
            gs.globals.dlight = 255;
        } else if gs.globals.mdtime < MD_HOUR * 23 {
            gs.globals.dlight = (MD_HOUR * 23 - gs.globals.mdtime) * 255 / MD_HOUR;
        } else {
            gs.globals.dlight = 0;
        }

        let mut tmp = gs.globals.mdday % 28 + 1;

        gs.globals.newmoon = 0;
        gs.globals.fullmoon = 0;

        if tmp == 1 {
            gs.globals.newmoon = 1;
            return;
        }
        if tmp == 15 {
            gs.globals.fullmoon = 1;
        }

        if tmp > 14 {
            tmp = 28 - tmp;
        }
        if tmp > gs.globals.dlight {
            gs.globals.dlight = tmp;
        }

        // If a new day began, run pay_rent() and do_misc()
        if day_rolled {
            // pay_rent: call depot payment routine for each player
            for cn in 1..core::constants::MAXCHARS {
                let is_player = gs.characters[cn].used != core::constants::USE_EMPTY
                    && (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0;
                if !is_player {
                    continue;
                }
                gs.do_pay_depot(cn);
            }

            // do_misc: adjust luck and clear temporary flags for players
            for cn in 1..core::constants::MAXCHARS {
                let is_player = gs.characters[cn].used != core::constants::USE_EMPTY
                    && (gs.characters[cn].flags & CharacterFlags::Player.bits()) != 0;
                if !is_player {
                    continue;
                }

                let uniques = crate::driver::count_uniques(
                    &gs.characters[cn],
                    &gs.items,
                    gs.depot_tabs.get(&(cn as u32)),
                );

                if uniques > 1 {
                    // reduce luck for multi-unique holders if active
                    if gs.characters[cn].used == core::constants::USE_ACTIVE {
                        gs.characters[cn].luck -= 5;
                        let luck_to_log = gs.characters[cn].luck;
                        log::info!(
                            "reduced luck by 5 to {} for having more than one unique",
                            luck_to_log,
                        );
                    }
                } else {
                    // slowly recover luck towards 0
                    if gs.characters[cn].luck < 0 {
                        gs.characters[cn].luck += 1;
                    }
                    if gs.characters[cn].luck < 0 {
                        gs.characters[cn].luck += 1;
                    }
                    // clear temporary punishment flags
                    let mask = CharacterFlags::ShutUp.bits()
                        | CharacterFlags::NoDesc.bits()
                        | CharacterFlags::Kicked.bits();
                    gs.characters[cn].flags &= !mask;
                }
            }
        }
    }

    /// Periodically count in-use slots in the fixed-size tables and log the
    /// fill levels.
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state (read-only).
    fn maybe_sample_capacity(&mut self, gs: &GameState) {
        self.capacity_tick_counter += 1;
        if self.capacity_tick_counter < crate::capacity_monitor::CHECK_INTERVAL_TICKS {
            return;
        }
        self.capacity_tick_counter = 0;

        crate::capacity_monitor::CapacityReport::sample(gs).log();
    }

    // -----------------------------------------------------------------------
    //  Background saver scheduling (Valkey backend only)
    // -----------------------------------------------------------------------

    /// Check whether it is time to enqueue a background save job, and if so,
    /// clone the next slice of data and send it to the background saver thread.
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state (read-only cloning).
    fn maybe_enqueue_background_save(&mut self, gs: &GameState) {
        let saver = match &self.background_saver {
            Some(s) => s,
            None => return,
        };

        self.save_tick_counter += 1;
        if self.save_tick_counter < background_saver::SAVE_INTERVAL_TICKS {
            return;
        }
        self.save_tick_counter = 0;

        // Determine which cycle we're on (wraps around)
        let cycle = (gs.globals.ticker.unsigned_abs() / background_saver::SAVE_INTERVAL_TICKS)
            % background_saver::SAVE_CYCLE_COUNT;

        Self::enqueue_save_cycle(saver, cycle, gs);
    }

    /// Publish the public live-status snapshot (who list + in-game time)
    /// every [`core::live_status_store::LIVE_STATUS_INTERVAL_TICKS`] ticks.
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state (read-only).
    fn maybe_publish_live_status(&mut self, gs: &GameState) {
        let Some(publisher) = &self.live_status_publisher else {
            return;
        };
        self.live_status_tick_counter += 1;
        if self.live_status_tick_counter < core::live_status_store::LIVE_STATUS_INTERVAL_TICKS {
            return;
        }
        self.live_status_tick_counter = 0;
        publisher.publish(crate::live_status::build(gs));
    }

    /// Clone and enqueue the data for a single save-rotation cycle.
    ///
    /// # Arguments
    ///
    /// * `saver` - Handle to the background saver thread.
    /// * `cycle` - Cycle index (`0..SAVE_CYCLE_COUNT`).
    /// * `gs` - Game state to clone the relevant slice from.
    fn enqueue_save_cycle(saver: &BackgroundSaver, cycle: u32, gs: &GameState) {
        match cycle {
            0 => {
                // Characters + extra depot tabs
                let characters = gs.characters.clone();
                let depot_tabs = gs.depot_tabs.clone();
                saver.send(SaveJob::Characters {
                    characters,
                    depot_tabs,
                });
            }
            1 => {
                // Items first half
                let half = core::constants::MAXITEM / 2;
                let data = gs.items[..half].to_vec();
                saver.send(SaveJob::Items(data, 0));
            }
            2 => {
                // Items second half
                let half = core::constants::MAXITEM / 2;
                let data = gs.items[half..].to_vec();
                saver.send(SaveJob::Items(data, half));
            }
            3 => {
                // Small data: effects + globals
                let effects = gs.effects.clone();
                let globals = gs.globals.clone();
                saver.send(SaveJob::SmallData { effects, globals });
            }
            4 => {
                // Map first half
                let total = (core::constants::SERVER_MAPX as usize)
                    * (core::constants::SERVER_MAPY as usize);
                let half = total / 2;
                let data = gs.map[..half].to_vec();
                saver.send(SaveJob::MapTiles(data, 0));
            }
            5 => {
                // Map second half
                let total = (core::constants::SERVER_MAPX as usize)
                    * (core::constants::SERVER_MAPY as usize);
                let half = total / 2;
                let data = gs.map[half..].to_vec();
                saver.send(SaveJob::MapTiles(data, half));
            }
            _ => {}
        }
    }

    /// Drain pending admin events from the unified watcher and apply them on
    /// the tick thread, keeping `GameState` single-threaded.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable game state to update.
    pub fn drain_admin_events(&mut self, gs: &mut GameState) {
        self.drain_world_action_save_completions();

        let mut events = Vec::new();
        if let Some(watcher) = self.admin_watcher.as_ref() {
            while let Some(event) = watcher.try_recv() {
                events.push(event);
            }
        }

        let mut any_patch_applied = false;

        for event in events {
            match event {
                AdminEvent::TemplatesLoaded {
                    request_id,
                    items,
                    characters,
                } => {
                    if let Some(items) = items {
                        log::info!(
                            "template reload {}: swapped {} item templates",
                            request_id,
                            items.len(),
                        );
                        gs.item_templates = items;
                    }
                    if let Some(characters) = characters {
                        log::info!(
                            "template reload {}: swapped {} character templates",
                            request_id,
                            characters.len()
                        );
                        gs.character_templates = characters;
                    }
                    self.queue_admin_status(AdminStatusKind::Templates, request_id);
                }
                AdminEvent::BadWordsLoaded {
                    request_id,
                    bad_words,
                } => {
                    log::info!(
                        "text reload {}: swapped {} badwords",
                        request_id,
                        bad_words.len()
                    );
                    gs.bad_words = bad_words;
                    self.queue_admin_status(AdminStatusKind::Text, request_id);
                }
                AdminEvent::MapPatch(patch) => {
                    if Self::apply_map_patch(gs, &patch) {
                        any_patch_applied = true;
                    }
                }
                AdminEvent::MapPatchReloadCompleted { request_id } => {
                    self.queue_admin_status(AdminStatusKind::MapPatch, request_id);
                }
                AdminEvent::ItemPatch(patch) => {
                    if Self::apply_item_patch(gs, &patch) {
                        any_patch_applied = true;
                    }
                }
                AdminEvent::ItemPatchReloadCompleted { request_id } => {
                    self.queue_admin_status(AdminStatusKind::ItemPatch, request_id);
                }
                AdminEvent::CharacterPatch(patch) => {
                    if Self::apply_character_patch(gs, &patch) {
                        any_patch_applied = true;
                    }
                }
                AdminEvent::CharacterPatchReloadCompleted { request_id } => {
                    self.queue_admin_status(AdminStatusKind::CharacterPatch, request_id);
                }
                AdminEvent::WorldAction(request) => {
                    self.apply_world_action(gs, request);
                }
                AdminEvent::BanAction(request) => {
                    self.apply_ban_action(gs, request);
                }
            }
        }

        if any_patch_applied {
            gs.globals.set_dirty(true);
        }
    }

    /// Merge a single patch into `gs.map`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `gs`    - Mutable game state.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the tile was updated.
    /// * `false` when the patch targets out-of-range coordinates.
    fn apply_map_patch(gs: &mut GameState, patch: &core::map_store::MapPatch) -> bool {
        let x = patch.x as usize;
        let y = patch.y as usize;
        let map_x = core::constants::SERVER_MAPX as usize;
        let map_y = core::constants::SERVER_MAPY as usize;
        if x >= map_x || y >= map_y {
            log::warn!(
                "map patch: dropping out-of-range coords ({}, {})",
                patch.x,
                patch.y
            );
            return false;
        }
        let idx = y * map_x + x;
        let Some(tile) = gs.map.get_mut(idx) else {
            return false;
        };
        tile.sprite = patch.sprite;
        tile.fsprite = patch.fsprite;
        tile.flags = patch.flags;
        true
    }

    /// Merge a single patch into `gs.items`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `gs`    - Mutable game state.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the slot was updated.
    /// * `false` when the patch targets an out-of-range slot.
    fn apply_item_patch(gs: &mut GameState, patch: &core::item_store::ItemPatch) -> bool {
        let idx = patch.id as usize;
        let Some(slot) = gs.items.get_mut(idx) else {
            log::warn!("item patch: dropping out-of-range slot {}", patch.id);
            return false;
        };
        patch.apply_to(slot);
        true
    }

    /// Merge a single patch into `gs.characters`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `gs`    - Mutable game state.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the slot was updated.
    /// * `false` when the patch targets an out-of-range slot.
    fn apply_character_patch(
        gs: &mut GameState,
        patch: &core::character_store::CharacterPatch,
    ) -> bool {
        let idx = patch.id as usize;
        let Some(slot) = gs.characters.get_mut(idx) else {
            log::warn!("character patch: dropping out-of-range slot {}", patch.id);
            return false;
        };
        patch.apply_to(slot);
        true
    }

    fn apply_world_action(
        &mut self,
        gs: &mut GameState,
        request: core::world_action_store::WorldActionRequest,
    ) {
        let started = Instant::now();
        log::info!(
            "world action {} ({}) started",
            request.request_id,
            request.action.name()
        );
        self.queue_action_status(ActionStatusRequest::WorldRunning(request.clone()));

        // Lifecycle/announcement actions touch no persisted state, so skip the save.
        if let Some(result) = crate::shutdown::execute_world_action(gs, &request.action) {
            self.queue_action_status(match result {
                Ok(message) => ActionStatusRequest::WorldApplied { request, message },
                Err(message) => ActionStatusRequest::WorldFailed { request, message },
            });
            return;
        }

        match populate::execute_world_action(gs, &request.action) {
            Ok(outcome) => {
                gs.globals.set_dirty(true);
                let elapsed_ms = started.elapsed().as_millis();
                let message = format!("{} ({} ms)", outcome.message, elapsed_ms);
                let Some(saver) = self.background_saver.as_ref() else {
                    self.queue_action_status(ActionStatusRequest::WorldFailed {
                        request: request.clone(),
                        message: "background saver unavailable".to_owned(),
                    });
                    return;
                };
                let Some(completion) = self.world_action_save_tx.as_ref() else {
                    self.queue_action_status(ActionStatusRequest::WorldFailed {
                        request: request.clone(),
                        message: "world-action save channel unavailable".to_owned(),
                    });
                    return;
                };
                let job = SaveJob::RuntimeData {
                    map: gs.map.clone(),
                    items: gs.items.clone(),
                    characters: gs.characters.clone(),
                    effects: gs.effects.clone(),
                    globals: gs.globals.clone(),
                    depot_tabs: gs.depot_tabs.clone(),
                    completion: completion.clone(),
                    request_id: request.request_id.clone(),
                    message: message.clone(),
                };
                if let Err(error) = saver.send_checked(job) {
                    self.queue_action_status(ActionStatusRequest::WorldFailed {
                        request: request.clone(),
                        message: format!("queue save after action failed: {}", error),
                    });
                    return;
                }
                self.pending_world_action_saves
                    .insert(request.request_id.clone(), request.clone());
                log::info!(
                    "world action {} queued for persistence: {}",
                    request.request_id,
                    message
                );
            }
            Err(error) => {
                self.queue_action_status(ActionStatusRequest::WorldFailed {
                    request: request.clone(),
                    message: error,
                });
            }
        }
    }

    fn drain_world_action_save_completions(&mut self) {
        let Some(receiver) = self.world_action_save_rx.as_ref() else {
            return;
        };
        let mut completions = Vec::new();
        while let Ok(completion) = receiver.try_recv() {
            completions.push(completion);
        }
        for completion in completions {
            let Some(request) = self
                .pending_world_action_saves
                .remove(&completion.request_id)
            else {
                log::warn!(
                    "Discarding world-action save completion for unknown request {}",
                    completion.request_id
                );
                continue;
            };
            match completion.result {
                Ok(()) => self.queue_action_status(ActionStatusRequest::WorldApplied {
                    request,
                    message: completion.message,
                }),
                Err(error) => self.queue_action_status(ActionStatusRequest::WorldFailed {
                    request,
                    message: format!("save after action failed: {}", error),
                }),
            }
        }
    }

    fn queue_action_status(&self, request: ActionStatusRequest) {
        let request_id = match &request {
            ActionStatusRequest::WorldRunning(request)
            | ActionStatusRequest::WorldApplied { request, .. }
            | ActionStatusRequest::WorldFailed { request, .. } => request.request_id.clone(),
            ActionStatusRequest::BanRunning(request)
            | ActionStatusRequest::BanApplied { request, .. } => request.request_id.clone(),
        };
        let Some(worker) = self.tick_valkey_worker.as_ref() else {
            log::warn!("Cannot queue admin action status {request_id}: worker unavailable");
            return;
        };
        if worker.submit_action_status(request).is_err() {
            log::warn!("Failed to queue admin action status {request_id}");
        }
    }

    fn apply_ban_action(
        &mut self,
        gs: &mut GameState,
        request: core::ban_action_store::BanActionRequest,
    ) {
        log::info!(
            "ban action {} ({}) started",
            request.request_id,
            request.action.name()
        );
        self.queue_action_status(ActionStatusRequest::BanRunning(request.clone()));

        let message = match &request.action {
            BanActionKind::ApplyBan {
                target,
                kick_online,
            } => {
                if *kick_online {
                    let kicked = kick_matching_ban_target(gs, target);
                    format!("kicked {} matching online session(s)", kicked)
                } else {
                    "ban applied without live kicks".to_owned()
                }
            }
            BanActionKind::RemoveBan { target } => {
                format!(
                    "removed live ban state for {} {}",
                    target.scope(),
                    target.value()
                )
            }
            BanActionKind::ReloadBans => "ban reload acknowledged".to_owned(),
        };

        self.queue_action_status(ActionStatusRequest::BanApplied {
            request: request.clone(),
            message: message.clone(),
        });
        log::info!("ban action {} applied: {}", request.request_id, message);
    }

    /// Flush all pending background save jobs and then shut down the saver thread.
    ///
    /// `flush()` provides an explicit, observable synchronization point: it
    /// sends a `Flush` sentinel through the FIFO channel and blocks until the
    /// background thread acknowledges it, guaranteeing every queued write that
    /// was enqueued before this call has completed.  Only then is `Shutdown`
    /// sent and the thread joined.
    ///
    /// Safe to call multiple times — if the saver has already been taken
    /// (e.g. called explicitly before `Drop`), subsequent calls are no-ops.
    ///
    /// Call this during server shutdown, after the game loop has exited.
    pub fn shutdown_background_saver(&mut self) {
        if let Some(mut publisher) = self.live_status_publisher.take() {
            log::info!("Stopping live-status publisher...");
            publisher.shutdown();
        }
        if let Some(mut worker) = self.tick_valkey_worker.take() {
            log::info!("Stopping tick-loop Valkey worker...");
            worker.shutdown();
        }
        if let Some(mut watcher) = self.admin_watcher.take() {
            log::info!("Stopping admin watcher...");
            watcher.shutdown();
        }
        if let Some(mut saver) = self.background_saver.take() {
            log::info!("Flushing pending background save jobs...");
            if let Err(e) = saver.flush() {
                log::warn!("Background saver flush failed during shutdown: {e}");
            }
            log::info!("Shutting down background saver thread...");
            saver.shutdown();
            log::info!("Background saver thread stopped.");
        }
    }

    /// Compress outgoing per-player tick buffers using zlib when beneficial.
    ///
    /// Iterates connected players and compresses their `tbuf` data into each
    /// player's `zs` encoder, then frames the result into `obuf` and resets
    /// `tptr`. When enough players require compression and a tick worker pool
    /// is available, compression runs in parallel across players.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn compress_ticks(&mut self, gs: &mut GameState) {
        if gs.players.len() <= 1 {
            return;
        }

        let ticker = gs.globals.ticker;
        let use_parallel = self.tick_workers.is_some()
            && gs.players[1..]
                .iter()
                .filter(|p| {
                    p.sock.is_some() && p.ticker_started != 0 && p.zs.is_some() && p.tptr + 2 > 16
                })
                .count()
                >= COMPRESS_PARALLEL_MIN_PLAYERS;

        if let (true, Some(pool)) = (use_parallel, self.tick_workers.as_ref()) {
            use rayon::prelude::*;

            let updates: Vec<TickVolumeUpdate> = pool.install(|| {
                gs.players[1..]
                    .par_iter_mut()
                    .enumerate()
                    .filter_map(|(idx, p)| compress_player_tick(idx + 1, ticker, p))
                    .collect()
            });

            for update in updates {
                if update.usnr < core::constants::MAXCHARS {
                    gs.characters[update.usnr].comp_volume = gs.characters[update.usnr]
                        .comp_volume
                        .wrapping_add(update.comp_bytes);
                    gs.characters[update.usnr].raw_volume = gs.characters[update.usnr]
                        .raw_volume
                        .wrapping_add(update.raw_bytes);
                }
            }
        } else {
            let GameState {
                players,
                characters,
                ..
            } = gs;
            for (idx, p) in players[1..].iter_mut().enumerate() {
                if let Some(update) = compress_player_tick(idx + 1, ticker, p)
                    && update.usnr < core::constants::MAXCHARS
                {
                    characters[update.usnr].comp_volume = characters[update.usnr]
                        .comp_volume
                        .wrapping_add(update.comp_bytes);
                    characters[update.usnr].raw_volume = characters[update.usnr]
                        .raw_volume
                        .wrapping_add(update.raw_bytes);
                }
            }
        }
    }

    /// Flushes any final outbound frames (such as `SV_EXIT` queued during
    /// shutdown logout) and stops the background network I/O thread cleanly.
    ///
    /// Safe to call multiple times or when the network worker was never started.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    pub fn shutdown_network_io(&mut self, gs: &mut GameState) {
        if self.network_io.is_none() {
            return;
        }
        self.drain_network_events(gs);
        self.wait_for_in_flight_batch(gs);
        self.submit_outbound_batch(gs);
        if let Some(mut worker) = self.network_io.take() {
            log::info!("Stopping network I/O worker...");
            worker.shutdown(NETWORK_SHUTDOWN_DRAIN_TIMEOUT);
            log::info!("Network I/O worker stopped.");
        }
        self.in_flight_io_batch_seq = None;
        self.conn_to_slot.clear();
        self.slot_conn_ids.fill(0);
        self.pending_io_closes.clear();
    }

    /// Synchronizes offloaded network I/O for this tick.
    ///
    /// 1. Drains any newly arrived events from the background I/O worker.
    /// 2. Enforces the 1-tick pipeline bound by waiting for the previous
    ///    tick's batch submission ack if it is still in flight (0 ms under
    ///    normal load because the worker finishes long before the next tick).
    /// 3. Packages all queued `obuf` bytes and tick-thread disconnects into a
    ///    single recycled [`OutboundBatch`] and hands it to the worker.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn handle_network_io(&mut self, gs: &mut GameState) {
        if self.network_io.is_none() {
            return;
        }

        self.drain_network_events(gs);
        self.wait_for_in_flight_batch(gs);
        self.submit_outbound_batch(gs);
    }

    /// Drains all currently available events from the background I/O worker
    /// without blocking.
    fn drain_network_events(&mut self, gs: &mut GameState) {
        let mut events = Vec::new();
        if let Some(worker) = self.network_io.as_ref() {
            while let Some(event) = worker.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            self.apply_io_event(gs, event);
        }
    }

    /// Waits until the previous tick's outbound batch finishes its non-blocking
    /// socket submission pass, applying any intervening events as they arrive.
    fn wait_for_in_flight_batch(&mut self, gs: &mut GameState) {
        while self.in_flight_io_batch_seq.is_some() {
            let next_event = {
                let Some(worker) = self.network_io.as_ref() else {
                    self.in_flight_io_batch_seq = None;
                    return;
                };
                worker.recv_timeout(Duration::from_secs(5))
            };
            match next_event {
                Ok(event) => self.apply_io_event(gs, event),
                Err(RecvTimeoutError::Timeout) => {
                    log::warn!(
                        "Timed out waiting for network I/O worker to finish batch {:?}",
                        self.in_flight_io_batch_seq
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    log::error!("Network I/O worker disconnected unexpectedly");
                    self.in_flight_io_batch_seq = None;
                    return;
                }
            }
        }
    }

    /// Applies one [`IoEvent`] on the tick thread, using `conn_id` to ignore
    /// stale events from already-closed or recycled slots.
    fn apply_io_event(&mut self, gs: &mut GameState, event: IoEvent) {
        match event {
            IoEvent::Accepted { conn_id, addr } => {
                self.new_player(gs, conn_id, addr.ip());
            }
            IoEvent::Data { conn_id, bytes } => {
                let Some(&slot) = self.conn_to_slot.get(&conn_id) else {
                    return;
                };
                if slot >= gs.players.len()
                    || gs.players[slot]
                        .sock
                        .as_ref()
                        .and_then(GameStream::offloaded_conn_id)
                        != Some(conn_id)
                {
                    return;
                }

                gs.globals.recv += bytes.len() as i64;
                if !gs.players[slot].push_inbound_bytes(&bytes) {
                    log::warn!(
                        "Inbound command overflow for player {} (conn {}), disconnecting",
                        slot,
                        conn_id
                    );
                    let cn = gs.players[slot].usnr;
                    gs.players[slot].sock = None;
                    gs.players[slot].ltick = 0;
                    gs.players[slot].rtick = 0;
                    gs.players[slot].zs = None;
                    player::connection::plr_logout(gs, cn, slot, LogoutReason::Unknown);
                }
            }
            IoEvent::Closed { conn_id, reason } => {
                let Some(slot) = self.conn_to_slot.remove(&conn_id) else {
                    return;
                };
                if slot < self.slot_conn_ids.len() && self.slot_conn_ids[slot] == conn_id {
                    self.slot_conn_ids[slot] = 0;
                }
                if slot < gs.players.len()
                    && gs.players[slot]
                        .sock
                        .as_ref()
                        .and_then(GameStream::offloaded_conn_id)
                        == Some(conn_id)
                {
                    // Process any complete 16-byte client commands already
                    // buffered before EOF/close (e.g. `CL_CMD_EXIT` sent right
                    // before the client shuts down its socket) so a graceful
                    // exit runs `LogoutReason::Exit` instead of falling through
                    // to `LogoutReason::Unknown` and granting a lag scroll.
                    if !matches!(reason, CloseReason::TooSlow) {
                        loop {
                            gs.players[slot].refill_inbuf();
                            if gs.players[slot].in_len < 16 || gs.players[slot].sock.is_none() {
                                break;
                            }
                            player::plr_cmd(gs, slot);
                            gs.players[slot].in_len -= 16;
                            gs.players[slot].inbuf.copy_within(16..256, 0);
                        }
                    }

                    let already_exited = gs.players[slot].state == core::constants::ST_EXIT
                        || gs.players[slot].sock.is_none();

                    let logout_reason = match &reason {
                        CloseReason::Eof => {
                            log::info!("Connection closed (recv)");
                            LogoutReason::Unknown
                        }
                        CloseReason::TooSlow => {
                            log::warn!("Connection too slow for player {}, terminating", slot);
                            LogoutReason::ClientTooSlow
                        }
                        CloseReason::Error(err) => {
                            log::error!("Connection closed ({err})");
                            LogoutReason::Unknown
                        }
                    };
                    let cn = gs.players[slot].usnr;
                    gs.players[slot].sock = None;
                    gs.players[slot].ltick = 0;
                    gs.players[slot].rtick = 0;
                    gs.players[slot].zs = None;
                    if !already_exited {
                        player::connection::plr_logout(gs, cn, slot, logout_reason);
                    }
                }
            }
            IoEvent::BatchSubmitted {
                seq,
                duration,
                bytes_sent,
                recycled,
            } => {
                gs.globals.send += bytes_sent as i64;
                self.io_worker_perf_stats
                    .push(duration.as_secs_f32() * 1000.0);
                self.spare_io_batch = Some(recycled);
                if self.in_flight_io_batch_seq == Some(seq) {
                    self.in_flight_io_batch_seq = None;
                }
            }
        }
    }

    /// Collects all pending outbound `obuf` slices and tick-thread disconnects
    /// into one [`OutboundBatch`] and hands it to the background I/O worker.
    fn submit_outbound_batch(&mut self, gs: &mut GameState) {
        if self.network_io.is_none() {
            return;
        }

        let mut batch = self
            .spare_io_batch
            .take()
            .unwrap_or_else(OutboundBatch::new);
        batch.clear();

        for conn_id in self.pending_io_closes.drain(..) {
            batch.push_close(conn_id);
        }

        let max_slot = gs.players.len().min(self.slot_conn_ids.len());
        for slot in 1..max_slot {
            let tracked_id = self.slot_conn_ids[slot];
            if tracked_id == 0 {
                continue;
            }

            let p = &mut gs.players[slot];
            let current_id = p.sock.as_ref().and_then(GameStream::offloaded_conn_id);

            if current_id != Some(tracked_id) {
                self.slot_conn_ids[slot] = 0;
                self.conn_to_slot.remove(&tracked_id);
                batch.push_close(tracked_id);
                continue;
            }

            if p.iptr != p.optr {
                let (head, tail) = if p.iptr > p.optr {
                    (&p.obuf[p.optr..p.iptr], &[][..])
                } else {
                    (&p.obuf[p.optr..], &p.obuf[..p.iptr])
                };
                batch.push_write(tracked_id, head, tail);
                p.optr = p.iptr;
            }
        }

        if batch.slices.is_empty() && batch.closes.is_empty() {
            self.spare_io_batch = Some(batch);
            return;
        }

        let seq = self.next_io_batch_seq;
        self.next_io_batch_seq = self.next_io_batch_seq.wrapping_add(1).max(1);
        batch.seq = seq;

        if let Some(worker) = self.network_io.as_ref() {
            if let Err(err) = worker.submit_batch(batch) {
                log::error!("Failed to submit outbound network batch {seq}: {err}");
            } else {
                self.in_flight_io_batch_seq = Some(seq);
            }
        }
    }

    /// Assign a newly accepted offloaded connection to a free player slot.
    ///
    /// Converts the peer address into a u32 (IPv4) and initializes a fresh
    /// `ServerPlayer` including zlib compression state. If no free slot is
    /// available, schedules `conn_id` to be closed on the I/O worker.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `conn_id` - Monotonic connection identifier owned by the I/O worker.
    /// * `addr` - The peer IP address.
    fn new_player(&mut self, gs: &mut GameState, conn_id: u64, addr: std::net::IpAddr) {
        let addr_u32: u32 = match addr {
            std::net::IpAddr::V4(a) => u32::from_be_bytes(a.octets()),
            _ => 0,
        };

        let ticker = gs.globals.ticker as u32;

        let preauth = gs
            .players
            .iter()
            .filter(|p| p.sock.is_some() && p.state != core::constants::ST_NORMAL)
            .count();
        if preauth >= MAX_PREAUTH_PLAYERS {
            log::warn!("new_player: dropping {addr}, {preauth} slots already awaiting login");
            self.pending_io_closes.push(conn_id);
            return;
        }

        let mut slot: Option<usize> = None;
        for n in 1..gs.players.len() {
            if gs.players[n].sock.is_none() {
                slot = Some(n);
                break;
            }
        }

        let Some(n) = slot else {
            log::warn!("new_player: MAXPLAYER reached");
            self.pending_io_closes.push(conn_id);
            return;
        };

        if n < self.slot_conn_ids.len() {
            let previous_id = self.slot_conn_ids[n];
            if previous_id != 0 {
                self.conn_to_slot.remove(&previous_id);
                self.pending_io_closes.push(previous_id);
            }
            self.slot_conn_ids[n] = conn_id;
        }
        self.conn_to_slot.insert(conn_id, n);

        gs.players[n] = ServerPlayer::new();
        gs.players[n].sock = Some(GameStream::Offloaded(conn_id));
        gs.players[n].addr = addr_u32;
        gs.players[n].zs = Some(ZlibEncoder::new(Vec::new(), TICK_COMPRESSION_LEVEL));
        gs.players[n].state = core::constants::ST_CONNECT;
        gs.players[n].lasttick = ticker;
        gs.players[n].lasttick2 = ticker;
        gs.players[n].prio = 0;
        gs.players[n].ticker_started = 0;
        gs.players[n].inbuf[0] = 0;
        gs.players[n].in_len = 0;
        gs.players[n].iptr = 0;
        gs.players[n].optr = 0;
        gs.players[n].tptr = 0;
        gs.players[n].usnr = 0;

        gs.players[n].cmap.fill(CMap::default());
        gs.players[n].smap.fill(CMap::default());
        gs.players[n].light_sources.clear();
        gs.players[n].sent_light_sources.clear();
        gs.players[n].xmap.fill(Map::default());

        for m in 0..(TILEX * TILEY) {
            gs.players[n].cmap[m].ba_sprite = core::constants::SPR_EMPTY as i16;
            gs.players[n].smap[m].ba_sprite = core::constants::SPR_EMPTY as i16;
        }

        log::info!("New connection assigned to slot {} (conn {})", n, conn_id);
    }
}

/// Per-player compressed/raw byte counters returned by [`compress_player_tick`]
/// so parallel workers can report stats without mutating `GameState::characters`.
#[derive(Clone, Copy)]
struct TickVolumeUpdate {
    usnr: usize,
    comp_bytes: u32,
    raw_bytes: u32,
}

/// Computes available writable space in a circular output buffer while leaving
/// one sentinel slot between `iptr` and `optr`.
#[inline]
fn ring_free_space(iptr: usize, optr: usize, cap: usize) -> usize {
    let used = if iptr >= optr {
        iptr - optr
    } else {
        cap - optr + iptr
    };
    cap.saturating_sub(used + 1)
}

/// Copies `data` into circular buffer `buf` starting at `iptr` in at most two
/// contiguous `copy_from_slice` operations and returns the updated `iptr`.
///
/// Caller must ensure `data.len() < buf.len()`.
#[inline]
fn write_ring_slice(buf: &mut [u8], iptr: usize, data: &[u8]) -> usize {
    if data.is_empty() {
        return iptr;
    }
    let cap = buf.len();
    let first = (cap - iptr).min(data.len());
    buf[iptr..iptr + first].copy_from_slice(&data[..first]);
    let remaining = data.len() - first;
    if remaining > 0 {
        buf[..remaining].copy_from_slice(&data[first..]);
        remaining
    } else if iptr + first == cap {
        0
    } else {
        iptr + first
    }
}

/// Compresses and frames one player's `tbuf` into its `obuf` ring buffer.
///
/// Clears the zlib output sink after copying into `obuf` so the encoder's
/// internal `Vec<u8>` does not grow without bound across ticks while keeping
/// the stateful deflate dictionary intact.
///
/// # Arguments
///
/// * `player_nr` - Player slot index (for diagnostics).
/// * `ticker` - Current world tick (for trace diagnostics).
/// * `p` - Player slot to compress and flush.
///
/// # Returns
///
/// * Volume counters to add to the owning character when a frame was queued,
///   or `None` when the slot was skipped or overflowed.
fn compress_player_tick(
    player_nr: usize,
    ticker: i32,
    p: &mut ServerPlayer,
) -> Option<TickVolumeUpdate> {
    if p.sock.is_none() || p.ticker_started == 0 {
        return None;
    }

    if p.usnr >= core::constants::MAXCHARS {
        p.usnr = 0;
    }

    let ilen = p.tptr;
    let olen_uncompressed_i32: i32 = (ilen + 2) as i32;
    let trace_enabled = log::log_enabled!(log::Level::Trace);

    let ServerPlayer {
        tbuf,
        obuf,
        iptr,
        optr,
        tptr,
        usnr,
        zs,
        ..
    } = p;

    let raw_slice = &tbuf[..ilen];
    let mut used_zs = false;

    let olen_i32: i32 = if olen_uncompressed_i32 > 16 {
        if let Some(encoder) = zs.as_mut() {
            encoder.get_mut().clear();
            let _ = encoder.write_all(raw_slice);
            let _ = encoder.flush();

            let produced = encoder.get_ref().len();
            let csize = produced.min(core::constants::OBUFSIZE);

            if produced > csize {
                log::warn!(
                    "compress_ticks: compressed output truncated for player {} (produced {}, capped {}, ilen {}, usnr {})",
                    player_nr,
                    produced,
                    csize,
                    ilen,
                    *usnr
                );
                encoder.get_mut().truncate(csize);
            }

            if csize + 2 >= 0x8000 {
                log::error!(
                    "compress_ticks: compressed packet length too large for player {} (csize {}, len_with_header {}, ilen {}, usnr {})",
                    player_nr,
                    csize,
                    csize + 2,
                    ilen,
                    *usnr
                );
            }

            used_zs = true;
            ((csize + 2) as i32) | 0x8000
        } else {
            olen_uncompressed_i32
        }
    } else {
        olen_uncompressed_i32
    };

    let payload: &[u8] = if used_zs {
        zs.as_ref()
            .map_or(&[], |encoder| encoder.get_ref().as_slice())
    } else {
        raw_slice
    };

    let header_bytes = olen_i32.to_ne_bytes();
    let header = [header_bytes[0], header_bytes[1]];

    let needed = 2usize + payload.len();
    let free = ring_free_space(*iptr, *optr, obuf.len());
    let update = if needed > free {
        log::warn!(
            "compress_ticks: obuf overflow risk for player {} (need {}, free {}, iptr {}, optr {}, ilen {}, olen_i32 {}, usnr {})",
            player_nr,
            needed,
            free,
            *iptr,
            *optr,
            ilen,
            olen_i32,
            *usnr
        );
        None
    } else {
        if trace_enabled {
            let mut wire_frame = Vec::with_capacity(needed);
            wire_frame.extend_from_slice(&header);
            wire_frame.extend_from_slice(payload);
            log::trace!(
                "tick_compression tick={} player={} character={} raw_len={} raw_bytes={:02x?} compressed={} payload_len={} payload_bytes={:02x?} wire_len={} wire_bytes={:02x?}",
                ticker,
                player_nr,
                *usnr,
                ilen,
                raw_slice,
                olen_i32 & 0x8000 != 0,
                payload.len(),
                payload,
                wire_frame.len(),
                wire_frame,
            );
        }

        let next_iptr = write_ring_slice(obuf, *iptr, &header);
        *iptr = write_ring_slice(obuf, next_iptr, payload);

        Some(TickVolumeUpdate {
            usnr: *usnr,
            comp_bytes: olen_i32 as u32,
            raw_bytes: ilen as u32,
        })
    };

    if used_zs && let Some(encoder) = zs.as_mut() {
        let sink = encoder.get_mut();
        sink.clear();
        if sink.capacity() > core::constants::OBUFSIZE {
            sink.shrink_to(core::constants::OBUFSIZE);
        }
    }

    *tptr = 0;
    update
}

impl Drop for Server {
    /// Ensure background I/O and persistence threads drain before process teardown.
    fn drop(&mut self) {
        if let Some(mut worker) = self.network_io.take() {
            worker.shutdown(NETWORK_SHUTDOWN_DRAIN_TIMEOUT);
        }
        self.shutdown_background_saver();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read};
    use std::net::TcpStream;

    /// Test the Server::new() constructor
    #[test]
    fn test_server_new() {
        let server = Server::new();

        // Verify initial state
        assert!(server.network_io.is_none());
        assert!(server.last_tick_time.is_none());
        assert_eq!(server.measurement_interval, 20);

        // Verify statistics buffers are initialized with correct capacity
        let _ = &server.tick_perf_stats;
        let _ = &server.net_io_perf_stats;
        let _ = &server.io_worker_perf_stats;
    }

    /// Test Server struct field access and initialization
    #[test]
    fn test_server_struct_initialization() {
        let server = Server::new();

        // Test that we can access all fields (compilation test)
        let _ = &server.network_io;
        let _ = &server.last_tick_time;
        let _ = &server.tick_perf_stats;
        let _ = &server.net_io_perf_stats;
        let _ = &server.measurement_interval;

        // Each server should have its own statistics buffers
        let server2 = Server::new();
        let _ = (&server.tick_perf_stats, &server2.tick_perf_stats);
    }

    /// The game listener helper should create a non-blocking listener with the
    /// same pre-bind socket setup used by the runtime path.
    #[test]
    fn bind_game_listener_at_creates_nonblocking_listener() {
        let listener = bind_game_listener_at(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .expect("bind ephemeral game listener");

        let err = listener
            .accept()
            .expect_err("empty non-blocking listener should not accept");
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
    }

    /// Accepted game sockets should disable Nagle before TLS wrapping so small
    /// tick frames are sent without kernel-side coalescing delays.
    #[test]
    fn configure_accepted_tcp_stream_sets_nodelay() {
        let listener = bind_game_listener_at(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .expect("bind ephemeral game listener");
        let addr = listener.local_addr().expect("listener address");
        let _client = TcpStream::connect(addr).expect("connect test client");

        let (server_stream, _) = loop {
            match listener.accept() {
                Ok(accepted) => break accepted,
                Err(err) if err.kind() == ErrorKind::WouldBlock => std::thread::yield_now(),
                Err(err) => panic!("accept test client: {err}"),
            }
        };

        tls::configure_accepted_tcp_stream(&server_stream);
        assert!(server_stream.nodelay().expect("read TCP_NODELAY"));
    }

    /// `apply_map_patch` overwrites only the static tile fields and leaves
    /// the dynamic fields (`ch`, `to_ch`, `it`, `light`, `dlight`)
    /// untouched, so in-flight character and item state survives an admin
    /// edit.
    #[test]
    fn apply_map_patch_preserves_dynamic_fields() {
        crate::test_helpers::with_test_gs(|gs| {
            let map_x = core::constants::SERVER_MAPX as usize;
            let x = 7usize;
            let y = 11usize;
            let idx = y * map_x + x;

            // Seed dynamic fields on the target tile.
            let tile = &mut gs.map[idx];
            tile.sprite = 1;
            tile.fsprite = 2;
            tile.flags = 0x00FF;
            tile.ch = 4242;
            tile.to_ch = 9000;
            tile.it = 333;
            tile.light = 5;
            tile.dlight = 6;

            let patch = core::map_store::MapPatch {
                x: x as u32,
                y: y as u32,
                sprite: 100,
                fsprite: 200,
                flags: 0xDEADBEEF,
            };
            assert!(Server::apply_map_patch(gs, &patch));

            let tile = gs.map[idx];
            assert_eq!(tile.sprite, 100);
            assert_eq!(tile.fsprite, 200);
            assert_eq!(tile.flags, 0xDEADBEEF);
            assert_eq!(tile.ch, 4242, "ch must be preserved");
            assert_eq!(tile.to_ch, 9000, "to_ch must be preserved");
            assert_eq!(tile.it, 333, "it must be preserved");
            assert_eq!(tile.light, 5, "light must be preserved");
            assert_eq!(tile.dlight, 6, "dlight must be preserved");
        });
    }

    /// Patches with coordinates outside the map are dropped without
    /// clobbering neighboring tiles.
    #[test]
    fn apply_map_patch_rejects_out_of_range_coords() {
        crate::test_helpers::with_test_gs(|gs| {
            let map_x = core::constants::SERVER_MAPX as usize;
            let patch = core::map_store::MapPatch {
                x: map_x as u32, // one past the last valid x
                y: 0,
                sprite: 9,
                fsprite: 9,
                flags: 9,
            };
            assert!(!Server::apply_map_patch(gs, &patch));
            assert_eq!(gs.map[0].sprite, 0);
        });
    }

    /// `apply_item_patch` overwrites the static authoring fields and leaves
    /// dynamic runtime fields (position, damage state, current age/damage,
    /// runtime sprite override) untouched.
    #[test]
    fn apply_item_patch_preserves_dynamic_fields() {
        crate::test_helpers::with_test_gs(|gs| {
            let idx = 12usize;
            let slot = &mut gs.items[idx];
            slot.x = 50;
            slot.y = 60;
            slot.carried = 7;
            slot.damage_state = 3;
            slot.current_age = [11, 22];
            slot.current_damage = 9;
            slot.sprite_override = 555;
            slot.value = 1;

            let new_item = core::types::Item {
                value: 9_999,
                flags: 0xAA,
                ..core::types::Item::default()
            };
            let patch = core::item_store::ItemPatch::from_item(idx, &new_item);
            assert!(Server::apply_item_patch(gs, &patch));

            let slot = gs.items[idx];
            assert_eq!(slot.value, 9_999);
            assert_eq!(slot.flags, 0xAA);
            assert_eq!(slot.x, 50, "x must be preserved");
            assert_eq!(slot.y, 60, "y must be preserved");
            assert_eq!(slot.carried, 7, "carried must be preserved");
            assert_eq!(slot.damage_state, 3, "damage_state must be preserved");
            assert_eq!(slot.current_age, [11, 22], "current_age must be preserved");
            assert_eq!(slot.current_damage, 9, "current_damage must be preserved");
            assert_eq!(
                slot.sprite_override, 555,
                "sprite_override must be preserved"
            );
        });
    }

    /// Patches addressing slots outside `MAXITEM` are dropped.
    #[test]
    fn apply_item_patch_rejects_out_of_range_slot() {
        crate::test_helpers::with_test_gs(|gs| {
            let new_item = core::types::Item {
                value: 1,
                ..core::types::Item::default()
            };
            let patch = core::item_store::ItemPatch::from_item(core::constants::MAXITEM, &new_item);
            assert!(!Server::apply_item_patch(gs, &patch));
        });
    }

    /// `apply_character_patch` overwrites only the static authoring fields
    /// and leaves dynamic runtime state (position, combat AI, current
    /// resources, inventory, networking) untouched.
    #[test]
    fn apply_character_patch_preserves_dynamic_fields() {
        crate::test_helpers::with_test_gs(|gs| {
            let idx = 5usize;
            let slot = &mut gs.characters[idx];
            slot.x = 100;
            slot.y = 200;
            slot.tox = 101;
            slot.toy = 201;
            slot.dir = 3;
            slot.status = 9;
            slot.a_hp = 555;
            slot.a_end = 444;
            slot.a_mana = 333;
            slot.gold = 12_345;
            slot.item[0] = 99;
            slot.worn[1] = 88;
            slot.spell[2] = 77;
            slot.citem = 66;
            slot.attack_cn = 4;
            slot.skill_nr = 5;
            slot.goto_x = 110;
            slot.goto_y = 210;
            slot.idle = 222;
            slot.addr = 0xDEADBEEF;
            slot.depot[0] = 17;
            slot.depot_cost = 4;
            slot.luck = 50;
            slot.kindred = 1;

            let new_char = core::types::Character {
                kindred: 9,
                flags: 0xBEEF,
                alignment: -7,
                ..core::types::Character::default()
            };
            let patch = core::character_store::CharacterPatch::from_character(idx, &new_char);
            assert!(Server::apply_character_patch(gs, &patch));

            let slot = gs.characters[idx];
            assert_eq!(slot.kindred, 9);
            assert_eq!(slot.flags, 0xBEEF);
            assert_eq!(slot.alignment, -7);
            assert_eq!(slot.x, 100, "x must be preserved");
            assert_eq!(slot.y, 200, "y must be preserved");
            assert_eq!(slot.tox, 101, "tox must be preserved");
            assert_eq!(slot.toy, 201, "toy must be preserved");
            assert_eq!(slot.dir, 3, "dir must be preserved");
            assert_eq!(slot.status, 9, "status must be preserved");
            assert_eq!(slot.a_hp, 555, "a_hp must be preserved");
            assert_eq!(slot.a_end, 444, "a_end must be preserved");
            assert_eq!(slot.a_mana, 333, "a_mana must be preserved");
            assert_eq!(slot.gold, 12_345, "gold must be preserved");
            assert_eq!(slot.item[0], 99, "item[0] must be preserved");
            assert_eq!(slot.worn[1], 88, "worn[1] must be preserved");
            assert_eq!(slot.spell[2], 77, "spell[2] must be preserved");
            assert_eq!(slot.citem, 66, "citem must be preserved");
            assert_eq!(slot.attack_cn, 4, "attack_cn must be preserved");
            assert_eq!(slot.skill_nr, 5, "skill_nr must be preserved");
            assert_eq!(slot.goto_x, 110, "goto_x must be preserved");
            assert_eq!(slot.goto_y, 210, "goto_y must be preserved");
            assert_eq!(slot.idle, 222, "idle must be preserved");
            assert_eq!(slot.addr, 0xDEADBEEF, "addr must be preserved");
            assert_eq!(slot.depot[0], 17, "depot[0] must be preserved");
            assert_eq!(slot.depot_cost, 4, "depot_cost must be preserved");
            assert_eq!(slot.luck, 50, "luck must be preserved");
        });
    }

    /// Patches addressing slots outside `MAXCHARS` are dropped.
    #[test]
    fn apply_character_patch_rejects_out_of_range_slot() {
        crate::test_helpers::with_test_gs(|gs| {
            let new_char = core::types::Character::default();
            let patch = core::character_store::CharacterPatch::from_character(
                core::constants::MAXCHARS,
                &new_char,
            );
            assert!(!Server::apply_character_patch(gs, &patch));
        });
    }

    /// Flat map index of tile `(x, y)`.
    fn tile(x: usize, y: usize) -> usize {
        x + y * core::constants::SERVER_MAPX as usize
    }

    /// Lists every tile around the test scene that is blocked by something a
    /// player cannot see: a move reservation not held by a living character
    /// heading there, or a `ch` entry for a corpse whose death mist is over.
    ///
    /// # Arguments
    ///
    /// * `gs` - Game state to inspect.
    ///
    /// # Returns
    ///
    /// * One description per offending tile; empty when the map is consistent.
    fn phantom_tiles(gs: &GameState) -> Vec<String> {
        let body = CharacterFlags::Body.bits();
        let mut found = Vec::new();
        for y in 2..20 {
            for x in 2..20 {
                let m = gs.map[tile(x, y)];
                let here = (x as i16, y as i16);

                let reserver = &gs.characters[m.to_ch as usize];
                if m.to_ch != 0
                    && (reserver.used != core::constants::USE_ACTIVE
                        || reserver.flags & body != 0
                        || (reserver.tox, reserver.toy) != here)
                {
                    found.push(format!("({x},{y}) reserved by {}", m.to_ch));
                }

                let occupant = &gs.characters[m.ch as usize];
                let mist_running = gs.effects.iter().any(|fx| {
                    fx.used == core::constants::USE_ACTIVE
                        && fx.effect_type == 3
                        && fx.data[2] == m.ch
                });
                if m.ch != 0
                    && (occupant.used != core::constants::USE_ACTIVE
                        || (occupant.x, occupant.y) != here
                        || (occupant.flags & body != 0 && !mist_running))
                {
                    found.push(format!("({x},{y}) occupied by {}", m.ch));
                }
            }
        }
        found
    }

    /// Regression test: a corpse with the `Update` flag set (at death, and
    /// again whenever an item is looted from its grave) used to skip the body
    /// check in `game_tick` and get a driver tick. The dead NPC then "walked"
    /// toward its last enemy, reserving a tile beside the grave that stayed
    /// unenterable until the grave expired.
    #[test]
    fn looting_a_grave_never_blocks_a_free_tile() {
        crate::test_helpers::with_test_gs(|gs| {
            let mut server = Server::new();
            gs.globals.ticker = 1000;
            gs.item_templates[170].used = core::constants::USE_ACTIVE;

            let (player, _) = crate::test_helpers::add_test_player(gs);
            gs.map[tile(10, 10)].ch = player as u32;

            let (npc, loot) = (2, 5);
            gs.items[loot].used = core::constants::USE_ACTIVE;
            let ch = &mut gs.characters[npc];
            *ch = core::types::Character::default();
            ch.used = core::constants::USE_ACTIVE;
            ch.kindred = core::traits::KIN_MONSTER as i32;
            (ch.x, ch.y, ch.tox, ch.toy) = (13, 10, 13, 10);
            ch.dir = core::constants::DX_LEFT;
            ch.item[0] = loot as u32;
            ch.data[92] = core::constants::TICKS * 600; // awake
            ch.data[76] = tile(10, 10) as i32; // last seen enemy: the player
            ch.data[77] = 1000;
            gs.map[tile(13, 10)].ch = npc as u32;

            gs.do_character_killed(npc, player, false);
            for _ in 0..80 {
                server.game_tick(gs);
                assert_eq!(phantom_tiles(gs), Vec::<String>::new());
            }
            assert_ne!(gs.map[tile(13, 10)].it, 0, "grave should be in place");

            assert!(God::drop_char(gs, player, 13, 11));
            gs.do_shop_char(player, npc, 0, 0);
            assert_eq!(gs.characters[npc].item[0], 0, "loot should be taken");

            for _ in 0..core::constants::TICKS {
                server.game_tick(gs);
                assert_eq!(phantom_tiles(gs), Vec::<String>::new());
            }
        });
    }

    /// Regression test: when two characters claimed the same tile,
    /// `check_valid` relocated the stray one via `drop_char`, whose
    /// `plr_map_remove` cleared the tile out from under its rightful owner.
    /// Another NPC could then walk onto it, and the owner got "fixed" in
    /// turn, producing an endless "Not on map" warning cycle.
    #[test]
    fn check_valid_keeps_rightful_occupant_on_map() {
        crate::test_helpers::with_test_gs(|gs| {
            let server = Server::new();
            let (owner, stray) = (2, 3);
            for cn in [owner, stray] {
                let ch = &mut gs.characters[cn];
                *ch = core::types::Character::default();
                ch.used = core::constants::USE_ACTIVE;
                (ch.x, ch.y, ch.tox, ch.toy) = (10, 10, 10, 10);
            }
            gs.map[tile(10, 10)].ch = owner as u32;

            server.check_valid(gs, stray);

            assert_eq!(gs.map[tile(10, 10)].ch, owner as u32);
            let (sx, sy) = (gs.characters[stray].x, gs.characters[stray].y);
            assert_ne!((sx, sy), (10, 10), "stray should be relocated");
            assert_eq!(gs.map[tile(sx as usize, sy as usize)].ch, stray as u32);
            assert_eq!(phantom_tiles(gs), Vec::<String>::new());
        });
    }

    #[test]
    fn maybe_publish_live_status_publishes_on_first_tick_and_then_on_interval() {
        crate::test_helpers::with_test_gs(|gs| {
            let (tx, rx) = std::sync::mpsc::channel();
            let publisher = crate::live_status::LiveStatusPublisher::spawn_with_hooks::<(), _, _>(
                move |(), status| {
                    let _ = tx.send(status.uptime_ticks);
                },
                |()| {},
            );

            let mut server = Server::new();
            server.live_status_publisher = Some(publisher);
            // Match `Server::initialize`: start at interval so tick 1 publishes immediately.
            server.live_status_tick_counter = core::live_status_store::LIVE_STATUS_INTERVAL_TICKS;

            gs.globals.uptime = 1;
            server.maybe_publish_live_status(gs);
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2))
                    .expect("tick 1 should publish live status immediately"),
                1
            );

            // Subsequent ticks before the interval elapses must not publish.
            for tick in 2..=core::live_status_store::LIVE_STATUS_INTERVAL_TICKS {
                gs.globals.uptime = i64::from(tick);
                server.maybe_publish_live_status(gs);
            }
            assert!(rx.try_recv().is_err());

            // The tick completing the interval publishes again.
            gs.globals.uptime = i64::from(core::live_status_store::LIVE_STATUS_INTERVAL_TICKS + 1);
            server.maybe_publish_live_status(gs);
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2))
                    .expect("interval tick should publish live status"),
                i64::from(core::live_status_store::LIVE_STATUS_INTERVAL_TICKS + 1)
            );

            server.shutdown_background_saver();
        });
    }

    /// Reads all queued bytes from a player's circular `obuf` and advances `optr`.
    fn drain_obuf(player: &mut ServerPlayer) -> Vec<u8> {
        let cap = player.obuf.len();
        let mut out = Vec::new();
        while player.optr != player.iptr {
            out.push(player.obuf[player.optr]);
            player.optr += 1;
            if player.optr >= cap {
                player.optr = 0;
            }
        }
        out
    }

    /// Inflates one sync-flushed zlib tick payload with a stateful decoder
    /// (matching the client's `inflate_chunk` path).
    fn inflate_tick_payload(decompressor: &mut flate2::Decompress, compressed: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut input_offset = 0usize;
        let mut scratch = [0u8; 4096];
        loop {
            let before_in = decompressor.total_in();
            let before_out = decompressor.total_out();
            let status = decompressor
                .decompress(
                    &compressed[input_offset..],
                    &mut scratch,
                    flate2::FlushDecompress::Sync,
                )
                .expect("zlib inflate should succeed");
            let consumed = (decompressor.total_in() - before_in) as usize;
            let produced = (decompressor.total_out() - before_out) as usize;
            input_offset += consumed;
            out.extend_from_slice(&scratch[..produced]);
            if (input_offset >= compressed.len() && produced == 0)
                || status == flate2::Status::StreamEnd
            {
                break;
            }
        }
        out
    }

    /// Attaches a plain loopback socket so `compress_ticks` treats the slot as connected.
    fn attach_plain_socket(player: &mut ServerPlayer) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("listener addr");
        let _client = TcpStream::connect(addr).expect("connect test client");
        let (server_stream, _) = listener.accept().expect("accept test client");
        player.sock = Some(GameStream::Plain(server_stream));
    }

    /// Regression test: clearing the encoder's output `Vec` after every tick
    /// keeps memory bounded while preserving stateful zlib dictionary continuity
    /// across hundreds of ticks.
    #[test]
    fn compress_ticks_clears_encoder_sink_and_preserves_zlib_stream() {
        crate::test_helpers::with_test_gs(|gs| {
            let mut server = Server::new();
            let nr = 1usize;
            let cn = 1usize;
            attach_plain_socket(&mut gs.players[nr]);
            gs.players[nr].usnr = cn;
            gs.players[nr].ticker_started = 1;
            gs.players[nr].zs = Some(ZlibEncoder::new(Vec::new(), TICK_COMPRESSION_LEVEL));

            let mut decoder = flate2::Decompress::new(true);

            for tick in 0..300u32 {
                let raw: Vec<u8> = (0..128)
                    .map(|i| ((tick as usize + i * 7) & 0xFF) as u8)
                    .collect();
                gs.players[nr].tbuf[..raw.len()].copy_from_slice(&raw);
                gs.players[nr].tptr = raw.len();

                server.compress_ticks(gs);

                assert_eq!(gs.players[nr].tptr, 0);
                let encoder = gs.players[nr].zs.as_ref().expect("encoder present");
                assert!(
                    encoder.get_ref().is_empty(),
                    "encoder sink must be cleared after each tick (tick {tick})"
                );
                assert!(
                    encoder.get_ref().capacity() <= core::constants::OBUFSIZE,
                    "encoder sink capacity must stay bounded"
                );

                let frame = drain_obuf(&mut gs.players[nr]);
                assert!(frame.len() >= 2);
                let len_flags = u16::from_ne_bytes([frame[0], frame[1]]);
                assert_ne!(
                    len_flags & 0x8000,
                    0,
                    "payload > 14 bytes must be compressed"
                );
                let total_len = (len_flags & 0x7FFF) as usize;
                assert_eq!(frame.len(), total_len);

                let inflated = inflate_tick_payload(&mut decoder, &frame[2..]);
                assert_eq!(inflated, raw, "decoded tick {tick} must match input");
            }
        });
    }

    #[test]
    fn compress_ticks_handles_uncompressed_and_ring_wraparound() {
        crate::test_helpers::with_test_gs(|gs| {
            let mut server = Server::new();
            let nr = 1usize;
            attach_plain_socket(&mut gs.players[nr]);
            gs.players[nr].usnr = 1;
            gs.players[nr].ticker_started = 1;
            gs.players[nr].zs = Some(ZlibEncoder::new(Vec::new(), TICK_COMPRESSION_LEVEL));

            let cap = gs.players[nr].obuf.len();

            // Place iptr/optr 1 byte before the end so the 2-byte header itself splits across wrap.
            gs.players[nr].iptr = cap - 1;
            gs.players[nr].optr = cap - 1;
            let small = [27u8, 5, 1, 2, 3, 4];
            gs.players[nr].tbuf[..small.len()].copy_from_slice(&small);
            gs.players[nr].tptr = small.len();

            server.compress_ticks(gs);

            assert_eq!(gs.players[nr].iptr, (cap - 1 + 2 + small.len()) % cap);
            let frame = drain_obuf(&mut gs.players[nr]);
            let len_flags = u16::from_ne_bytes([frame[0], frame[1]]);
            assert_eq!(len_flags & 0x8000, 0, "small payload must be uncompressed");
            assert_eq!(len_flags as usize, small.len() + 2);
            assert_eq!(&frame[2..], &small);

            // Now wrap mid-payload with a compressed frame.
            gs.players[nr].iptr = cap - 5;
            gs.players[nr].optr = cap - 5;
            let large = vec![0xABu8; 200];
            gs.players[nr].tbuf[..large.len()].copy_from_slice(&large);
            gs.players[nr].tptr = large.len();

            server.compress_ticks(gs);

            let frame = drain_obuf(&mut gs.players[nr]);
            let len_flags = u16::from_ne_bytes([frame[0], frame[1]]);
            assert_ne!(len_flags & 0x8000, 0);
            let total_len = (len_flags & 0x7FFF) as usize;
            assert_eq!(frame.len(), total_len);
            let mut decoder = flate2::Decompress::new(true);
            assert_eq!(inflate_tick_payload(&mut decoder, &frame[2..]), large);
        });
    }

    #[test]
    fn compress_ticks_parallel_matches_serial_output() {
        const PLAYERS: usize = COMPRESS_PARALLEL_MIN_PLAYERS + 8;

        fn run(parallel: bool) -> Vec<(Vec<u8>, usize, u32, u32)> {
            crate::test_helpers::with_test_gs(move |gs| {
                let mut server = Server::new();
                if parallel {
                    server.tick_workers = player::update::build_tick_worker_pool(4);
                }

                let cap = gs.players[1].obuf.len();
                for nr in 1..=PLAYERS {
                    attach_plain_socket(&mut gs.players[nr]);
                    gs.players[nr].usnr = nr;
                    gs.players[nr].ticker_started = 1;
                    gs.players[nr].zs = Some(ZlibEncoder::new(Vec::new(), TICK_COMPRESSION_LEVEL));

                    // Mix wrapped rings, uncompressed frames, compressed frames, and one overflow.
                    if nr == PLAYERS {
                        gs.players[nr].optr = 0;
                        gs.players[nr].iptr = cap - 1; // 0 free bytes -> overflow
                    } else if nr % 5 == 0 {
                        gs.players[nr].optr = cap - 3;
                        gs.players[nr].iptr = cap - 3;
                    }

                    let payload: Vec<u8> = if nr % 7 == 0 {
                        vec![nr as u8; 8] // uncompressed
                    } else {
                        (0..96).map(|i| ((nr * 13 + i * 3) & 0xFF) as u8).collect()
                    };
                    gs.players[nr].tbuf[..payload.len()].copy_from_slice(&payload);
                    gs.players[nr].tptr = payload.len();
                }

                server.compress_ticks(gs);

                (1..=PLAYERS)
                    .map(|nr| {
                        let encoder = gs.players[nr].zs.as_ref().expect("encoder");
                        assert!(encoder.get_ref().is_empty());
                        let iptr = gs.players[nr].iptr;
                        let bytes = drain_obuf(&mut gs.players[nr]);
                        let comp = gs.characters[nr].comp_volume;
                        let raw = gs.characters[nr].raw_volume;
                        (bytes, iptr, comp, raw)
                    })
                    .collect()
            })
        }

        assert_eq!(run(false), run(true));
    }

    #[test]
    fn server_offloaded_network_io_roundtrip_and_shutdown_flush() {
        crate::test_helpers::with_test_gs(|gs| {
            let listener = bind_game_listener_at(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
                .expect("bind ephemeral listener");
            let addr = listener.local_addr().expect("listener addr");

            let mut server = Server::new();
            server.network_io = Some(
                NetworkIoWorker::spawn(
                    listener,
                    None,
                    TLS_HANDSHAKE_TIMEOUT,
                    MAX_PENDING_HANDSHAKES,
                    OBUFSIZE,
                )
                .expect("spawn offloaded worker"),
            );

            let mut client = TcpStream::connect(addr).expect("connect test client");
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("set read timeout");

            // Wait for the I/O worker to accept and deliver `Accepted`.
            let deadline = Instant::now() + Duration::from_secs(2);
            while gs.players[1].sock.is_none() && Instant::now() < deadline {
                server.drain_network_events(gs);
                std::thread::sleep(Duration::from_millis(5));
            }
            let conn_id = gs.players[1]
                .sock
                .as_ref()
                .and_then(GameStream::offloaded_conn_id)
                .expect("slot 1 should hold an offloaded connection");

            // Send >256 bytes (20 x 16-byte commands) to exercise both `inbuf` and `in_overflow`.
            let mut burst = Vec::with_capacity(20 * 16);
            for idx in 0..20u8 {
                let mut cmd = [0u8; 16];
                cmd[0] = idx + 1;
                cmd[15] = 0xEE;
                burst.extend_from_slice(&cmd);
            }
            client.write_all(&burst).expect("send burst");

            let deadline = Instant::now() + Duration::from_secs(2);
            while (gs.players[1].in_len + gs.players[1].in_overflow.len()) < burst.len()
                && Instant::now() < deadline
            {
                server.drain_network_events(gs);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                gs.players[1].in_len + gs.players[1].in_overflow.len(),
                burst.len()
            );

            // Drain all 20 commands via `refill_inbuf` in exact FIFO order.
            for idx in 0..20u8 {
                gs.players[1].refill_inbuf();
                assert!(gs.players[1].in_len >= 16);
                assert_eq!(gs.players[1].inbuf[0], idx + 1);
                assert_eq!(gs.players[1].inbuf[15], 0xEE);
                gs.players[1].in_len -= 16;
                gs.players[1].inbuf.copy_within(16..256, 0);
            }
            assert_eq!(gs.players[1].in_len, 0);
            assert!(gs.players[1].in_overflow.is_empty());

            // Queue wrapped outbound data in `obuf` and hand off via `handle_network_io`.
            let cap = gs.players[1].obuf.len();
            gs.players[1].iptr = cap - 4;
            gs.players[1].optr = cap - 4;
            crate::network_manager::csend(gs, 1, b"wrapped_pkt!", 12);

            server.handle_network_io(gs);
            assert_eq!(gs.players[1].optr, gs.players[1].iptr);
            assert!(server.in_flight_io_batch_seq.is_some());

            // Second call enforces the 1-tick pipeline bound and recycles the batch.
            server.handle_network_io(gs);
            assert!(server.in_flight_io_batch_seq.is_none());
            assert!(server.spare_io_batch.is_some());

            let mut received = [0u8; 12];
            client
                .read_exact(&mut received)
                .expect("client should receive wrapped packet");
            assert_eq!(&received, b"wrapped_pkt!");

            // Queue a final exit frame and verify `shutdown_network_io` flushes it before EOF.
            crate::network_manager::csend(gs, 1, b"EXIT!", 5);
            assert_eq!(server.slot_conn_ids[1], conn_id);
            server.shutdown_network_io(gs);

            let mut tail = Vec::new();
            client
                .read_to_end(&mut tail)
                .expect("client should read final flushed bytes then EOF");
            assert_eq!(tail, b"EXIT!");
        });
    }

    /// Regression test: when a client sends `CL_CMD_EXIT` and immediately
    /// closes its socket, the background I/O worker delivers `Data` and
    /// `Closed(Eof)` in the same batch. The tick thread must drain `CL_CMD_EXIT`
    /// before handling EOF so the player receives exit punishment and no lag scroll.
    #[test]
    fn graceful_exit_followed_immediately_by_eof_punishes_without_lag_scroll() {
        crate::test_helpers::with_test_gs(|gs| {
            let mut server = Server::new();
            let (cn, nr) = crate::test_helpers::add_test_player(gs);
            let conn_id = 42u64;

            // Place character far from temple so an unexpected disconnect would
            // otherwise grant a lag scroll, and give it HP so F12 punishment is observable.
            gs.item_templates[core::constants::IT_LAGSCROLL].used = core::constants::USE_ACTIVE;
            gs.characters[cn].x = 200;
            gs.characters[cn].y = 200;
            gs.characters[cn].temple_x = 512;
            gs.characters[cn].temple_y = 512;
            gs.characters[cn].hp[5] = 100;
            gs.characters[cn].a_hp = 100_000;
            gs.map[tile(200, 200)].ch = cn as u32;

            gs.players[nr].sock = Some(GameStream::Offloaded(conn_id));
            server.slot_conn_ids[nr] = conn_id;
            server.conn_to_slot.insert(conn_id, nr);

            // Simulate the client's Shutdown path: send CmdExit + immediate EOF.
            let exit_bytes = core::client_commands::ClientCommand::new_exit()
                .to_bytes()
                .to_vec();
            server.apply_io_event(
                gs,
                IoEvent::Data {
                    conn_id,
                    bytes: exit_bytes,
                },
            );
            server.apply_io_event(
                gs,
                IoEvent::Closed {
                    conn_id,
                    reason: CloseReason::Eof,
                },
            );

            assert!(gs.players[nr].sock.is_none());
            assert_eq!(gs.characters[cn].player, 0);
            assert!(
                gs.characters[cn].a_hp < 100_000,
                "graceful exit should apply HP punishment (a_hp={})",
                gs.characters[cn].a_hp
            );
            let has_lag_scroll = gs.characters[cn].item.iter().any(|&item_id| {
                item_id != 0
                    && gs.items[item_id as usize].temp == core::constants::IT_LAGSCROLL as u16
            });
            assert!(!has_lag_scroll, "graceful exit must not grant a lag scroll");
        });
    }

    /// Companion test: an abrupt disconnect/crash with no `CL_CMD_EXIT` must
    /// still run `LogoutReason::Unknown`, granting a lag scroll without F12
    /// punishment.
    #[test]
    fn unexpected_disconnect_without_exit_grants_lag_scroll_without_punishment() {
        crate::test_helpers::with_test_gs(|gs| {
            let mut server = Server::new();
            let (cn, nr) = crate::test_helpers::add_test_player(gs);
            let conn_id = 43u64;

            gs.item_templates[core::constants::IT_LAGSCROLL].used = core::constants::USE_ACTIVE;
            gs.characters[cn].x = 200;
            gs.characters[cn].y = 200;
            gs.characters[cn].temple_x = 512;
            gs.characters[cn].temple_y = 512;
            gs.characters[cn].hp[5] = 100;
            gs.characters[cn].a_hp = 100_000;
            gs.map[tile(200, 200)].ch = cn as u32;

            gs.players[nr].sock = Some(GameStream::Offloaded(conn_id));
            server.slot_conn_ids[nr] = conn_id;
            server.conn_to_slot.insert(conn_id, nr);

            // Simulate a sudden crash/network drop: EOF without `CmdExit`.
            server.apply_io_event(
                gs,
                IoEvent::Closed {
                    conn_id,
                    reason: CloseReason::Eof,
                },
            );

            assert!(gs.players[nr].sock.is_none());
            assert_eq!(gs.characters[cn].player, 0);
            assert_eq!(
                gs.characters[cn].a_hp, 100_000,
                "unexpected disconnect must not apply F12 HP punishment"
            );
            let has_lag_scroll = gs.characters[cn].item.iter().any(|&item_id| {
                item_id != 0
                    && gs.items[item_id as usize].temp == core::constants::IT_LAGSCROLL as u16
            });
            assert!(
                has_lag_scroll,
                "unexpected disconnect should grant a lag scroll"
            );
        });
    }
}
