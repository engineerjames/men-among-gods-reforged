use crate::game_state::tick_element_switch_states;
use crate::state::commerce::do_pay_depot;
use crate::state::logging::do_character_log;
use chrono::Timelike;
use core::ban_action_store::BanActionKind;
use core::ban_store::BanTarget;
use core::constants::{CharacterFlags, MAXPLAYER, OBUFSIZE, SPR_EMPTY, TBUFSIZE, TILEX, TILEY};
use core::logout_reasons::LogoutReason;
use core::stat_buffer::StatisticsBuffer;
use core::types::{ClientPlayer, Map};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::player::map::CMap;
use crate::tls::{self, GameStream};
use crate::{driver, player, populate};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use server::valkey::background_saver::{self, BackgroundSaver, SaveCompletion, SaveJob};
use server::valkey::tick_worker::{
    ActionStatusRequest, AdminReloadRequest, AdminReloadResult, AdminStatusKind, BanWriteAction,
    BanWriteResult, LoginFailure, LoginFailureKind, LoginRequest, LoginResolution, TickValkeyEvent,
    TickValkeyWorker,
};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};

const GAME_SERVER_PORT: u16 = 5555;
const GAME_LISTEN_BACKLOG: i32 = 5;
const LOGIN_RESOLUTION_TIMEOUT_TICKS: u32 = (core::constants::TICKS * 5) as u32;
/// Total time a peer has to complete the TLS handshake.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Most TLS handshakes in flight at once; extra connections are dropped.
const MAX_PENDING_HANDSHAKES: usize = 64;
/// Connections accepted per tick; bounds per-tick handshake crypto cost.
const MAX_ACCEPTS_PER_TICK: usize = 4;
/// Most player slots that may be held by connections not yet in `ST_NORMAL`.
const MAX_PREAUTH_PLAYERS: usize = 64;

/// zlib level for per-player tick payloads.
///
/// These packets are small and highly repetitive, so the extra search effort
/// of higher levels buys very little ratio while costing a measurable share of
/// the tick budget once several hundred players are online.
const TICK_COMPRESSION_LEVEL: Compression = Compression::new(1);

// Server side player data
pub struct ServerPlayer {
    pub sock: Option<GameStream>,
    pub addr: u32,
    pub version: i32,
    pub race: i32,

    /// all incoming packets have 16 bytes max
    pub inbuf: [u8; 256],
    pub in_len: usize,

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
    sock: Option<TcpListener>,
    last_tick_time: Option<Instant>,

    /// TLS configuration (loaded from `SERVER_TLS_CERT` / `SERVER_TLS_KEY`).
    tls_config: Option<Arc<rustls::ServerConfig>>,

    /// Accepted connections whose TLS handshake is still in progress.
    pending_tls: Vec<tls::PendingTls>,

    /// Tick rate performance statistics buffer.
    tick_perf_stats: StatisticsBuffer<f32>,

    /// Network I/O performance statistics buffer.
    net_io_perf_stats: StatisticsBuffer<f32>,

    /// Measurement interval in ticks for performance statistics.
    measurement_interval: u32,

    /// Background saver handle (only present when using Valkey backend).
    background_saver: Option<BackgroundSaver>,

    /// Background watcher that surfaces admin-issued template reload
    /// requests to the tick loop.
    template_reload_watcher: Option<server::valkey::template_reload::TemplateReloadWatcher>,

    /// Background watcher that surfaces admin-issued text reload requests to
    /// the tick loop.
    text_reload_watcher: Option<server::valkey::text_reload::TextReloadWatcher>,

    /// Background watcher that surfaces admin-issued map-tile patches to
    /// the tick loop.
    map_patch_watcher: Option<server::valkey::map_patch::MapPatchWatcher>,

    /// Background watcher that surfaces admin-issued item patches to the
    /// tick loop.
    item_patch_watcher: Option<server::valkey::item_patch::ItemPatchWatcher>,

    /// Background watcher that surfaces admin-issued character patches to
    /// the tick loop.
    character_patch_watcher: Option<server::valkey::character_patch::CharacterPatchWatcher>,

    /// Background watcher that surfaces admin-issued world actions to the
    /// tick loop.
    world_action_watcher: Option<server::valkey::world_action::WorldActionWatcher>,

    /// Background watcher that surfaces live ban enforcement actions to the
    /// tick loop.
    ban_action_watcher: Option<server::valkey::ban_action::BanActionWatcher>,

    /// Counter that drives the rotating save schedule (increments each tick
    /// when using Valkey backend).
    save_tick_counter: u32,

    /// Ticks since the last public live-status publish.
    live_status_tick_counter: u32,

    /// Background thread that logs how full the fixed-size data tables are.
    capacity_monitor: Option<crate::capacity_monitor::CapacityMonitor>,

    /// Ticks since the last capacity sample was taken.
    capacity_tick_counter: u32,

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
            sock: None,
            last_tick_time: None,
            tls_config: None,
            pending_tls: Vec::new(),
            tick_perf_stats: StatisticsBuffer::new(100),
            net_io_perf_stats: StatisticsBuffer::new(100),
            measurement_interval: 20,
            background_saver: None,
            template_reload_watcher: None,
            text_reload_watcher: None,
            map_patch_watcher: None,
            item_patch_watcher: None,
            character_patch_watcher: None,
            world_action_watcher: None,
            ban_action_watcher: None,
            save_tick_counter: 0,
            live_status_tick_counter: 0,
            capacity_monitor: None,
            capacity_tick_counter: 0,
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
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `item_idx` - The item index to check.
    fn tmplabcheck(
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        item_idx: usize,
    ) {
        let cn = items[item_idx].carried as usize;
        if cn == 0 || !ServerPlayer::is_sane_player(cn) {
            return;
        }

        // player is inside a lab?
        if characters[cn].temple_x != 512
            && characters[cn].temple_x != 558
            && characters[cn].temple_x != 813
        {
            return;
        }

        God::take_from_char(items, characters, item_idx, cn);
        items[item_idx].used = core::constants::USE_EMPTY;

        log::warn!(
            "Removed Lab Item {} from player {}",
            items[item_idx].get_name(),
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
        // Create and configure TCP socket (matching server.cpp socket setup)
        let listener =
            bind_game_listener_at(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, GAME_SERVER_PORT))?;

        self.sock = Some(listener);
        log::info!("Socket bound to port {}", GAME_SERVER_PORT);

        // Load TLS configuration (mandatory).
        let tls_config =
            tls::load_tls_config().map_err(|e| format!("TLS initialization failed: {e}"))?;
        log::info!("TLS enabled — accepting encrypted connections on port 5555");
        self.tls_config = Some(tls_config);

        let workers = player::update::resolve_tick_worker_count();
        self.tick_workers = player::update::build_tick_worker_pool(workers);

        // Mark data as dirty so a crash before clean shutdown is detectable.
        gs.globals.set_dirty(true);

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
        populate::reset_changed_items(&mut gs.map, &mut gs.items, &gs.item_templates);

        log::info!("Checking for lab items on players...");
        for n in 1..core::constants::MAXITEM {
            if gs.items[n].used == core::constants::USE_EMPTY {
                continue;
            }
            if gs.items[n].has_laby_destroy() {
                Self::tmplabcheck(&mut gs.items, &mut gs.characters, n);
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

        // Always spawn the background Valkey saver.
        log::info!("Starting background Valkey saver thread...");
        self.background_saver = Some(background_saver::spawn());

        let (world_action_save_tx, world_action_save_rx) = mpsc::channel();
        self.world_action_save_tx = Some(world_action_save_tx);
        self.world_action_save_rx = Some(world_action_save_rx);

        // Spawn the admin template-reload watcher (no-op when disabled).
        self.template_reload_watcher =
            server::valkey::template_reload::TemplateReloadWatcher::spawn();

        // Spawn the admin text-reload watcher (no-op when disabled).
        self.text_reload_watcher = server::valkey::text_reload::TextReloadWatcher::spawn();

        // Spawn the admin map-patch watcher (no-op when disabled).
        self.map_patch_watcher = server::valkey::map_patch::MapPatchWatcher::spawn();

        // Spawn the admin item-patch watcher (no-op when disabled).
        self.item_patch_watcher = server::valkey::item_patch::ItemPatchWatcher::spawn();

        // Spawn the admin character-patch watcher (no-op when disabled).
        self.character_patch_watcher =
            server::valkey::character_patch::CharacterPatchWatcher::spawn();

        // Spawn the admin world-action watcher (no-op when disabled).
        self.world_action_watcher = server::valkey::world_action::WorldActionWatcher::spawn();

        // Spawn the live ban-action watcher (no-op when disabled).
        self.ban_action_watcher = server::valkey::ban_action::BanActionWatcher::spawn();

        self.capacity_monitor = crate::capacity_monitor::CapacityMonitor::spawn();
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

        // Handle network I/O every scheduling tick.
        // Limiting this to every Nth game tick introduces noticeable input lag
        // and delayed map/tick packet delivery.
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
        core::measure!(tick_element_switch_states(
            &mut gs.element_switch_states,
            ticker
        ));
        crate::dialogue::tick(gs);

        // Background save scheduling (Valkey only)
        core::measure!(self.maybe_enqueue_background_save(
            &gs.map,
            &gs.items,
            &gs.characters,
            &gs.effects,
            &gs.globals
        ));
        self.maybe_publish_live_status(&gs.characters, &gs.globals);
        self.maybe_sample_capacity(gs);

        core::measure!(
            "weather.area_system_tick",
            crate::state::weather::area_weather_system_tick(&gs.globals, &mut gs.area_weather)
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

                player::tick::plr_tick(&mut gs.characters, &mut gs.players, n);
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

        self.queue_login_persistence(&gs.characters, &mut gs.players);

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
            self.wakeup_character(&mut gs.characters);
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
                            God::destroy_items(&mut gs.items, &mut gs.characters, n);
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
                if gs.characters[n].status < 8 && !self.group_active(&gs.characters, n) {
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
        core::measure!(crate::aura::logic::tick_auras(
            &gs.map,
            &mut gs.items,
            &gs.item_templates,
            &mut gs.characters,
            &mut gs.aura_states,
            ticker
        ));

        core::measure!(self.global_tick(&mut gs.items, &mut gs.characters, &mut gs.globals));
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
                TickValkeyEvent::AdminCompleted {
                    operation,
                    request_id,
                    result,
                } => {
                    if operation == "admin status" {
                        if let Err(error) = result {
                            log::warn!(
                                "Valkey admin status write for {} failed: {}",
                                request_id,
                                error
                            );
                        }
                        continue;
                    }

                    match result {
                        Ok(Some(AdminReloadResult::Templates { items, characters })) => {
                            if let Some(mut items) = items {
                                let migrated =
                                    GameState::normalize_legacy_spell_template_timers(&mut items);
                                log::info!(
                                    "template reload {}: swapped {} item templates (normalized {} spell timers)",
                                    request_id,
                                    items.len(),
                                    migrated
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
                        Ok(Some(AdminReloadResult::BadWords(bad_words))) => {
                            log::info!(
                                "text reload {}: swapped {} badwords",
                                request_id,
                                bad_words.len()
                            );
                            gs.bad_words = bad_words;
                            self.queue_admin_status(AdminStatusKind::Text, request_id);
                        }
                        Ok(None) => {
                            log::warn!("{} {} returned no data", operation, request_id);
                        }
                        Err(error) => {
                            log::warn!("{} {} failed: {}", operation, request_id, error);
                        }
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
            do_character_log(&gs.characters, &mut gs.outbox, issuer, color, &message);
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
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `players` - Network player slots.
    fn queue_login_persistence(
        &self,
        characters: &[core::types::Character],
        players: &mut [crate::server::ServerPlayer],
    ) {
        let Some(worker) = self.tick_valkey_worker.as_ref() else {
            return;
        };

        for player_id in 1..players.len() {
            let player = &mut players[player_id];
            if player.state != core::constants::ST_NORMAL
                || player.login_persistence_queued
                || player.api_character_id == 0
                || player.usnr == 0
                || player.usnr >= characters.len()
            {
                continue;
            }

            let character_id = player.api_character_id;
            let server_id = player.usnr as u32;
            let character = characters[player.usnr];
            let server_id_queued = !player.login_needs_server_id
                || worker.submit_server_id(character_id, server_id).is_ok();
            let metadata_queued = worker
                .submit_selection_metadata(character_id, character)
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
    /// * `characters` - Character table.
    fn wakeup_character(&mut self, characters: &mut [core::types::Character]) {
        // Wakeup one character per 64 ticks
        static WAKEUP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

        let mut wakeup_idx = WAKEUP.load(std::sync::atomic::Ordering::Relaxed);
        if wakeup_idx >= core::constants::MAXCHARS {
            wakeup_idx = 1;
        }

        characters[wakeup_idx].data[92] = core::constants::TICKS * 60;

        WAKEUP.store(wakeup_idx + 1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Return true if the character `cn` should be considered active.
    ///
    /// Characters are active if they are players/usurpers, flagged with
    /// `NoSleep`, currently `USE_ACTIVE`, or have a non-zero single-awake
    /// timer (`data[92]`).
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `cn` - Character index to check.
    ///
    /// # Returns
    ///
    /// * `true` if the character should be considered active.
    fn group_active(&self, characters: &[core::types::Character], cn: usize) -> bool {
        if ((characters[cn].flags & CharacterFlags::Player.bits() != 0)
            || (characters[cn].flags & CharacterFlags::Usurp.bits() != 0)
            || (characters[cn].flags & CharacterFlags::NoSleep.bits() != 0))
            && characters[cn].used == core::constants::USE_ACTIVE
        {
            return true;
        }
        if characters[cn].data[92] > 0 {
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
            God::destroy_items(&mut gs.items, &mut gs.characters, cn);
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

        // Validate depot items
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
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    fn global_tick(
        &self,
        items: &mut [core::types::Item],
        characters: &mut [core::types::Character],
        globals: &mut core::types::Global,
    ) {
        // Port of svr_glob.cpp::global_tick
        const MD_HOUR: i32 = 3600;
        const MD_DAY: i32 = MD_HOUR * 24;
        const MD_YEAR: i32 = 300;

        // Increment mdtime and compute day rollover + daylight/moon state
        globals.mdtime += 1;

        let mut day_rolled = false;
        if globals.mdtime >= MD_DAY {
            globals.mdday += 1;
            globals.mdtime = 0;
            day_rolled = true;
            log::info!(
                "day {} of the year {} begins",
                globals.mdday,
                globals.mdyear
            );
        }

        if globals.mdday >= MD_YEAR {
            globals.mdyear += 1;
            globals.mdday = 1;
        }

        if globals.mdtime < MD_HOUR * 6 {
            globals.dlight = 0;
        } else if globals.mdtime < MD_HOUR * 7 {
            globals.dlight = (globals.mdtime - MD_HOUR * 6) * 255 / MD_HOUR;
        } else if globals.mdtime < MD_HOUR * 22 {
            globals.dlight = 255;
        } else if globals.mdtime < MD_HOUR * 23 {
            globals.dlight = (MD_HOUR * 23 - globals.mdtime) * 255 / MD_HOUR;
        } else {
            globals.dlight = 0;
        }

        let mut tmp = globals.mdday % 28 + 1;

        globals.newmoon = 0;
        globals.fullmoon = 0;

        if tmp == 1 {
            globals.newmoon = 1;
            return;
        }
        if tmp == 15 {
            globals.fullmoon = 1;
        }

        if tmp > 14 {
            tmp = 28 - tmp;
        }
        if tmp > globals.dlight {
            globals.dlight = tmp;
        }

        // If a new day began, run pay_rent() and do_misc()
        if day_rolled {
            // pay_rent: call depot payment routine for each player
            for cn in 1..core::constants::MAXCHARS {
                let is_player = characters[cn].used != core::constants::USE_EMPTY
                    && (characters[cn].flags & CharacterFlags::Player.bits()) != 0;
                if !is_player {
                    continue;
                }
                do_pay_depot(items, characters, cn);
            }

            // do_misc: adjust luck and clear temporary flags for players
            for cn in 1..core::constants::MAXCHARS {
                let is_player = characters[cn].used != core::constants::USE_EMPTY
                    && (characters[cn].flags & CharacterFlags::Player.bits()) != 0;
                if !is_player {
                    continue;
                }

                let uniques = crate::driver::count_uniques(&characters[cn], items);

                if uniques > 1 {
                    // reduce luck for multi-unique holders if active
                    if characters[cn].used == core::constants::USE_ACTIVE {
                        characters[cn].luck -= 5;
                        let luck_to_log = characters[cn].luck;
                        log::info!(
                            "reduced luck by 5 to {} for having more than one unique",
                            luck_to_log,
                        );
                    }
                } else {
                    // slowly recover luck towards 0
                    if characters[cn].luck < 0 {
                        characters[cn].luck += 1;
                    }
                    if characters[cn].luck < 0 {
                        characters[cn].luck += 1;
                    }
                    // clear temporary punishment flags
                    let mask = CharacterFlags::ShutUp.bits()
                        | CharacterFlags::NoDesc.bits()
                        | CharacterFlags::Kicked.bits();
                    characters[cn].flags &= !mask;
                }
            }
        }
    }

    /// Periodically count in-use slots in the fixed-size tables and hand the
    /// result to the capacity monitor thread for logging.
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state (read-only).
    fn maybe_sample_capacity(&mut self, gs: &GameState) {
        let Some(monitor) = &self.capacity_monitor else {
            return;
        };

        self.capacity_tick_counter += 1;
        if self.capacity_tick_counter < crate::capacity_monitor::CHECK_INTERVAL_TICKS {
            return;
        }
        self.capacity_tick_counter = 0;

        monitor.submit(crate::capacity_monitor::CapacityReport::sample(gs));
    }

    // -----------------------------------------------------------------------
    //  Background saver scheduling (Valkey backend only)
    // -----------------------------------------------------------------------

    /// Check whether it is time to enqueue a background save job, and if so,
    /// clone the next slice of data and send it to the background saver thread.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `effects` - Effect table.
    /// * `globals` - Global server state.
    fn maybe_enqueue_background_save(
        &mut self,
        map: &[core::types::Map],
        items: &[core::types::Item],
        characters: &[core::types::Character],
        effects: &[core::types::Effect],
        globals: &core::types::Global,
    ) {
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
        let cycle = (globals.ticker.unsigned_abs() / background_saver::SAVE_INTERVAL_TICKS)
            % background_saver::SAVE_CYCLE_COUNT;

        Self::enqueue_save_cycle(saver, cycle, map, items, characters, effects, globals);
    }

    /// Publish the public live-status snapshot (who list + in-game time)
    /// every [`core::live_status_store::LIVE_STATUS_INTERVAL_TICKS`] ticks.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    fn maybe_publish_live_status(
        &mut self,
        characters: &[core::types::Character],
        globals: &core::types::Global,
    ) {
        let Some(saver) = &self.background_saver else {
            return;
        };
        self.live_status_tick_counter += 1;
        if self.live_status_tick_counter < core::live_status_store::LIVE_STATUS_INTERVAL_TICKS {
            return;
        }
        self.live_status_tick_counter = 0;
        saver.send(SaveJob::LiveStatus(crate::live_status::build(
            characters, globals,
        )));
    }

    /// Clone and enqueue the data for a single save-rotation cycle.
    ///
    /// Centralizes the per-cycle data slicing so both the periodic
    /// rotation ([`Self::maybe_enqueue_background_save`]) and the
    /// shutdown full-save ([`Self::enqueue_full_save`]) stay in sync
    /// when cycles are added or reorganized.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `effects` - Effect table.
    /// * `globals` - Global server state.
    /// * `saver` - Handle to the background saver thread.
    /// * `cycle` - Cycle index (`0..SAVE_CYCLE_COUNT`).
    fn enqueue_save_cycle(
        saver: &BackgroundSaver,
        cycle: u32,
        map: &[core::types::Map],
        items: &[core::types::Item],
        characters: &[core::types::Character],
        effects: &[core::types::Effect],
        globals: &core::types::Global,
    ) {
        match cycle {
            0 => {
                // Characters
                let data = characters.to_vec();
                saver.send(SaveJob::Characters(data));
            }
            1 => {
                // Items first half
                let half = core::constants::MAXITEM / 2;
                let data = items[..half].to_vec();
                saver.send(SaveJob::Items(data, 0));
            }
            2 => {
                // Items second half
                let half = core::constants::MAXITEM / 2;
                let data = items[half..].to_vec();
                saver.send(SaveJob::Items(data, half));
            }
            3 => {
                // Small data: effects + globals
                let effects = effects.to_vec();
                let globals = globals.clone();
                saver.send(SaveJob::SmallData { effects, globals });
            }
            4 => {
                // Map first half
                let total = (core::constants::SERVER_MAPX as usize)
                    * (core::constants::SERVER_MAPY as usize);
                let half = total / 2;
                let data = map[..half].to_vec();
                saver.send(SaveJob::MapTiles(data, 0));
            }
            5 => {
                // Map second half
                let total = (core::constants::SERVER_MAPX as usize)
                    * (core::constants::SERVER_MAPY as usize);
                let half = total / 2;
                let data = map[half..].to_vec();
                saver.send(SaveJob::MapTiles(data, half));
            }
            _ => {}
        }
    }

    /// Enqueue every save cycle's data in one batch.
    ///
    /// Intended for clean shutdown: guarantees that all in-memory
    /// state (characters, items, effects, globals, map) reaches Valkey
    /// regardless of where the rotating periodic saver was in its cycle.
    /// Without this, data types touched late in a rotation can be lost
    /// when the process exits before the next rotation reaches them
    /// (e.g. characters are only persisted on cycle 0, once per ~12 min).
    ///
    /// Callers should invoke [`BackgroundSaver::flush`] (or
    /// [`Self::shutdown_background_saver`], which calls `flush` internally)
    /// after this returns to block until the writes complete.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `items` - Item table.
    /// * `characters` - Character table.
    /// * `effects` - Effect table.
    /// * `globals` - Global server state.
    pub fn enqueue_full_save(
        &self,
        map: &[core::types::Map],
        items: &[core::types::Item],
        characters: &[core::types::Character],
        effects: &[core::types::Effect],
        globals: &core::types::Global,
    ) {
        let saver = match &self.background_saver {
            Some(s) => s,
            None => return,
        };
        for cycle in 0..background_saver::SAVE_CYCLE_COUNT {
            Self::enqueue_save_cycle(saver, cycle, map, items, characters, effects, globals);
        }
    }

    /// Drain pending admin reload requests and apply them to `gs`.
    ///
    /// Each drained request causes the watcher's Valkey connection to be
    /// reopened here on the tick thread (the watcher only signals; the swap
    /// runs synchronously on the tick thread to keep `GameState` access
    /// single-threaded). After applying, an `applied:{ts}` status entry is
    /// written so the API can confirm completion.
    ///
    /// # Arguments
    ///
    pub fn drain_template_reloads(&mut self) {
        let Some(watcher) = self.template_reload_watcher.as_ref() else {
            return;
        };
        while let Some(req) = watcher.try_recv() {
            let Some(worker) = self.tick_valkey_worker.as_ref() else {
                log::warn!(
                    "Dropping template reload {}: Valkey worker unavailable",
                    req.request_id
                );
                continue;
            };
            if worker
                .submit_admin_reload(AdminReloadRequest::Templates(req.clone()))
                .is_err()
            {
                log::warn!("Failed to queue template reload {}", req.request_id);
            }
        }
    }

    /// Drain pending admin text reload requests and apply them to `gs`.
    ///
    /// Each drained request reloads externally managed text data from Valkey on
    /// the tick thread, preserving single-threaded access to `GameState`.
    ///
    /// # Arguments
    ///
    pub fn drain_text_reloads(&mut self) {
        let Some(watcher) = self.text_reload_watcher.as_ref() else {
            return;
        };
        while let Some(req) = watcher.try_recv() {
            let Some(worker) = self.tick_valkey_worker.as_ref() else {
                log::warn!(
                    "Dropping text reload {}: Valkey worker unavailable",
                    req.request_id
                );
                continue;
            };
            if worker
                .submit_admin_reload(AdminReloadRequest::Text(req.clone()))
                .is_err()
            {
                log::warn!("Failed to queue text reload {}", req.request_id);
            }
        }
    }

    /// Drain any pending admin map-tile patches and apply them to `gs.map`.
    ///
    /// Called once per tick from the main loop (outside `tick`) so the swap
    /// runs on the tick thread, keeping `GameState` single-threaded. Each
    /// [`server::valkey::map_patch::MapPatchEvent::Apply`] overwrites only the static
    /// fields of the target tile, preserving the dynamic fields (`ch`,
    /// `to_ch`, `it`, `light`, `dlight`). On
    /// [`server::valkey::map_patch::MapPatchEvent::ReloadCompleted`] we write the
    /// `applied` status entry so the API can confirm completion.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `globals` - Global server state.
    pub fn drain_map_patches(
        &mut self,
        map: &mut [core::types::Map],
        globals: &mut core::types::Global,
    ) {
        let Some(watcher) = self.map_patch_watcher.as_ref() else {
            return;
        };

        let mut any_applied = false;
        let mut completed_requests: Vec<String> = Vec::new();

        while let Some(event) = watcher.try_recv() {
            match event {
                server::valkey::map_patch::MapPatchEvent::Apply(patch) => {
                    if Self::apply_map_patch(map, &patch) {
                        any_applied = true;
                    }
                }
                server::valkey::map_patch::MapPatchEvent::ReloadCompleted { request_id } => {
                    completed_requests.push(request_id);
                }
            }
        }

        if any_applied {
            globals.set_dirty(true);
        }

        if completed_requests.is_empty() {
            return;
        }

        for request_id in completed_requests {
            self.queue_admin_status(AdminStatusKind::MapPatch, request_id);
        }
    }

    /// Merge a single patch into `gs.map`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `map` - World map tiles.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the tile was updated.
    /// * `false` when the patch targets out-of-range coordinates.
    fn apply_map_patch(map: &mut [core::types::Map], patch: &core::map_store::MapPatch) -> bool {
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
        let Some(tile) = map.get_mut(idx) else {
            return false;
        };
        tile.sprite = patch.sprite;
        tile.fsprite = patch.fsprite;
        tile.flags = patch.flags;
        true
    }

    /// Drain any pending admin item patches and apply them to `gs.items`.
    ///
    /// Called once per tick from the main loop. Each
    /// [`server::valkey::item_patch::ItemPatchEvent::Apply`] overwrites only the
    /// static authoring fields of the target item, preserving dynamic
    /// runtime fields (position, damage state, current age/damage,
    /// runtime sprite override). On
    /// [`server::valkey::item_patch::ItemPatchEvent::ReloadCompleted`] we write
    /// the `applied` status entry so the API can confirm completion.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `globals` - Global server state.
    pub fn drain_item_patches(
        &mut self,
        items: &mut [core::types::Item],
        globals: &mut core::types::Global,
    ) {
        let Some(watcher) = self.item_patch_watcher.as_ref() else {
            return;
        };

        let mut any_applied = false;
        let mut completed_requests: Vec<String> = Vec::new();

        while let Some(event) = watcher.try_recv() {
            match event {
                server::valkey::item_patch::ItemPatchEvent::Apply(patch) => {
                    if Self::apply_item_patch(items, &patch) {
                        any_applied = true;
                    }
                }
                server::valkey::item_patch::ItemPatchEvent::ReloadCompleted { request_id } => {
                    completed_requests.push(request_id);
                }
            }
        }

        if any_applied {
            globals.set_dirty(true);
        }

        if completed_requests.is_empty() {
            return;
        }

        for request_id in completed_requests {
            self.queue_admin_status(AdminStatusKind::ItemPatch, request_id);
        }
    }

    /// Merge a single patch into `gs.items`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `items` - Item table.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the slot was updated.
    /// * `false` when the patch targets an out-of-range slot.
    fn apply_item_patch(
        items: &mut [core::types::Item],
        patch: &core::item_store::ItemPatch,
    ) -> bool {
        let idx = patch.id as usize;
        let Some(slot) = items.get_mut(idx) else {
            log::warn!("item patch: dropping out-of-range slot {}", patch.id);
            return false;
        };
        patch.apply_to(slot);
        true
    }

    /// Drain any pending admin character patches and apply them to
    /// `gs.characters`.
    ///
    /// Called once per tick from the main loop. Each
    /// [`server::valkey::character_patch::CharacterPatchEvent::Apply`] overwrites
    /// only the static authoring fields of the target character,
    /// preserving dynamic runtime fields (position, combat AI, current
    /// resources, inventory, networking).
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `globals` - Global server state.
    pub fn drain_character_patches(
        &mut self,
        characters: &mut [core::types::Character],
        globals: &mut core::types::Global,
    ) {
        let Some(watcher) = self.character_patch_watcher.as_ref() else {
            return;
        };

        let mut any_applied = false;
        let mut completed_requests: Vec<String> = Vec::new();

        while let Some(event) = watcher.try_recv() {
            match event {
                server::valkey::character_patch::CharacterPatchEvent::Apply(patch) => {
                    if Self::apply_character_patch(characters, &patch) {
                        any_applied = true;
                    }
                }
                server::valkey::character_patch::CharacterPatchEvent::ReloadCompleted {
                    request_id,
                } => {
                    completed_requests.push(request_id);
                }
            }
        }

        if any_applied {
            globals.set_dirty(true);
        }

        if completed_requests.is_empty() {
            return;
        }

        for request_id in completed_requests {
            self.queue_admin_status(AdminStatusKind::CharacterPatch, request_id);
        }
    }

    /// Merge a single patch into `gs.characters`, preserving dynamic fields.
    ///
    /// # Arguments
    ///
    /// * `characters` - Character table.
    /// * `patch` - Static-field overrides from the admin API.
    ///
    /// # Returns
    ///
    /// * `true` when the slot was updated.
    /// * `false` when the patch targets an out-of-range slot.
    fn apply_character_patch(
        characters: &mut [core::types::Character],
        patch: &core::character_store::CharacterPatch,
    ) -> bool {
        let idx = patch.id as usize;
        let Some(slot) = characters.get_mut(idx) else {
            log::warn!("character patch: dropping out-of-range slot {}", patch.id);
            return false;
        };
        patch.apply_to(slot);
        true
    }

    /// Drain pending admin world actions and execute them on the tick thread.
    ///
    /// Actions are queued by the admin API in Valkey. The watcher only moves
    /// requests onto an in-process channel; this method performs every
    /// mutation while `GameState` is owned by the main server loop.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable game state to mutate and persist.
    pub fn drain_world_actions(&mut self, gs: &mut GameState) {
        self.drain_world_action_save_completions();
        let Some(watcher) = self.world_action_watcher.as_ref() else {
            return;
        };

        let mut requests = Vec::new();
        while let Some(request) = watcher.try_recv() {
            requests.push(request);
        }

        for request in requests {
            self.apply_world_action(gs, request);
        }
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

    /// Drain pending live ban actions and execute them on the tick thread.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable game state whose online sessions may be disconnected.
    pub fn drain_ban_actions(&mut self, gs: &mut GameState) {
        let Some(watcher) = self.ban_action_watcher.as_ref() else {
            return;
        };

        let mut requests = Vec::new();
        while let Some(request) = watcher.try_recv() {
            requests.push(request);
        }

        for request in requests {
            self.apply_ban_action(gs, request);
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
        if let Some(mut worker) = self.tick_valkey_worker.take() {
            log::info!("Stopping tick-loop Valkey worker...");
            worker.shutdown();
        }
        if let Some(mut watcher) = self.template_reload_watcher.take() {
            log::info!("Stopping template reload watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.text_reload_watcher.take() {
            log::info!("Stopping text reload watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.map_patch_watcher.take() {
            log::info!("Stopping map patch watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.item_patch_watcher.take() {
            log::info!("Stopping item patch watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.character_patch_watcher.take() {
            log::info!("Stopping character patch watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.world_action_watcher.take() {
            log::info!("Stopping world action watcher...");
            watcher.shutdown();
        }
        if let Some(mut watcher) = self.ban_action_watcher.take() {
            log::info!("Stopping ban action watcher...");
            watcher.shutdown();
        }
        if let Some(mut monitor) = self.capacity_monitor.take() {
            log::info!("Stopping capacity monitor...");
            monitor.shutdown();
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
    /// Iterates connected players and attempts to compress their `tbuf` data
    /// into each player's `zs` encoder. Updates buffer pointers and resets
    /// `tptr` after compressing.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn compress_ticks(&mut self, gs: &mut GameState) {
        gs.flush_outbox();

        let header_from_int = |v: i32| {
            let b = v.to_ne_bytes();
            [b[0], b[1]]
        };

        let ring_free_space = |iptr: usize, optr: usize, cap: usize| -> usize {
            let used = if iptr >= optr {
                iptr - optr
            } else {
                cap - optr + iptr
            };
            cap.saturating_sub(used + 1)
        };

        for n in 1..gs.players.len() {
            if gs.players[n].sock.is_none() {
                continue;
            }
            if gs.players[n].ticker_started == 0 {
                continue;
            }

            let p = &mut gs.players[n];

            if p.usnr >= core::constants::MAXCHARS {
                p.usnr = 0;
            }

            let ilen = p.tptr;
            let olen_uncompressed_i32: i32 = (ilen + 2) as i32;

            let tbuf_data: Vec<u8> = if ilen > 0 {
                p.tbuf[..ilen].to_vec()
            } else {
                Vec::new()
            };
            // Formatting several hundred bytes per player per tick is not free.
            let trace_enabled = log::log_enabled!(log::Level::Trace);
            let raw_bytes = if trace_enabled {
                format!("{:02x?}", tbuf_data)
            } else {
                String::new()
            };

            let (olen_i32, header, payload): (i32, [u8; 2], Vec<u8>) = if olen_uncompressed_i32 > 16
            {
                if let Some(zs) = p.zs.as_mut() {
                    let before = zs.get_ref().len();
                    let _ = zs.write_all(&tbuf_data);
                    let _ = zs.flush();

                    let after = zs.get_ref().len();
                    let produced = after.saturating_sub(before);
                    let csize = produced.min(core::constants::OBUFSIZE);

                    if produced > csize {
                        log::warn!(
                            "compress_ticks: compressed output truncated for player {} (produced {}, capped {}, ilen {}, usnr {})",
                            n,
                            produced,
                            csize,
                            ilen,
                            p.usnr
                        );
                        zs.get_mut().truncate(before + csize);
                    }

                    if csize + 2 >= 0x8000 {
                        log::error!(
                            "compress_ticks: compressed packet length too large for player {} (csize {}, len_with_header {}, ilen {}, usnr {})",
                            n,
                            csize,
                            csize + 2,
                            ilen,
                            p.usnr
                        );
                    }

                    let olen_i32 = ((csize + 2) as i32) | 0x8000;
                    let header = header_from_int(olen_i32);
                    let payload = zs.get_ref()[before..before + csize].to_vec();
                    (olen_i32, header, payload)
                } else {
                    let header = header_from_int(olen_uncompressed_i32);
                    (olen_uncompressed_i32, header, tbuf_data)
                }
            } else {
                let header = header_from_int(olen_uncompressed_i32);
                (olen_uncompressed_i32, header, tbuf_data)
            };

            let needed = 2usize + payload.len();
            let free = ring_free_space(p.iptr, p.optr, p.obuf.len());
            if needed > free {
                log::warn!(
                    "compress_ticks: obuf overflow risk for player {} (need {}, free {}, iptr {}, optr {}, ilen {}, olen_i32 {}, usnr {})",
                    n,
                    needed,
                    free,
                    p.iptr,
                    p.optr,
                    ilen,
                    olen_i32,
                    p.usnr
                );
                p.tptr = 0;
                continue;
            }

            let mut wire_frame = Vec::with_capacity(needed);
            wire_frame.extend_from_slice(&header);
            wire_frame.extend_from_slice(&payload);
            if trace_enabled {
                log::trace!(
                    "tick_compression tick={} player={} character={} raw_len={} raw_bytes={} compressed={} payload_len={} payload_bytes={:02x?} wire_len={} wire_bytes={:02x?}",
                    gs.globals.ticker,
                    n,
                    p.usnr,
                    ilen,
                    raw_bytes,
                    olen_i32 & 0x8000 != 0,
                    payload.len(),
                    payload,
                    wire_frame.len(),
                    wire_frame,
                );
            }

            let mut iptr = p.iptr;
            let obuf_len = p.obuf.len();
            for &b in &wire_frame {
                p.obuf[iptr] = b;
                iptr += 1;
                if iptr >= obuf_len {
                    iptr = 0;
                }
            }

            p.iptr = iptr;

            let usnr = p.usnr;
            if usnr < core::constants::MAXCHARS {
                gs.characters[usnr].comp_volume = gs.characters[usnr]
                    .comp_volume
                    .wrapping_add(olen_i32 as u32);
                gs.characters[usnr].raw_volume =
                    gs.characters[usnr].raw_volume.wrapping_add(ilen as u32);
            }

            p.tptr = 0;
        }
    }

    /// Accept new connections and perform per-player network IO.
    ///
    /// Accepts up to `MAX_ACCEPTS_PER_TICK` new TCP connections, advances
    /// pending TLS handshakes without blocking, and hands completed ones to
    /// `new_player`. For existing connections, it calls `rec_player` and
    /// `send_player` to handle receive and send activity.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    fn handle_network_io(&mut self, gs: &mut GameState) {
        if let (Some(listener), Some(config)) = (&self.sock, &self.tls_config) {
            for _ in 0..MAX_ACCEPTS_PER_TICK {
                match listener.accept() {
                    Ok((stream, addr)) => {
                        if self.pending_tls.len() >= MAX_PENDING_HANDSHAKES {
                            log::warn!(
                                "Dropping connection from {addr}: too many pending TLS handshakes"
                            );
                            continue;
                        }
                        log::info!("New connection from {}", addr);
                        tls::configure_accepted_tcp_stream(&stream);
                        match tls::PendingTls::new(
                            stream,
                            addr,
                            config.clone(),
                            TLS_HANDSHAKE_TIMEOUT,
                        ) {
                            Ok(pending) => self.pending_tls.push(pending),
                            Err(e) => log::warn!("TLS setup failed for {}: {}", addr, e),
                        }
                    }
                    Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        log::error!("Error accepting connection: {}", e);
                        break;
                    }
                }
            }
        }

        let now = Instant::now();
        for mut pending in std::mem::take(&mut self.pending_tls) {
            match pending.poll() {
                Ok(true) => {
                    log::info!("TLS handshake completed for {}", pending.addr);
                    let ip = pending.addr.ip();
                    self.new_player(gs, pending.into_stream(), ip);
                }
                Ok(false) if !pending.is_expired(now) => self.pending_tls.push(pending),
                Ok(false) => log::warn!("TLS handshake timed out for {}", pending.addr),
                Err(e) => log::warn!("TLS handshake failed for {}: {}", pending.addr, e),
            }
        }

        // Handle existing player connections
        for player_idx in 1..gs.players.len() {
            if gs.players[player_idx].sock.is_none() {
                continue;
            }

            self.rec_player(gs, player_idx);

            self.send_player(gs, player_idx);
        }
    }

    /// Accept a new incoming connection and assign it a player slot.
    ///
    /// Converts the peer address into a u32 (IPv4) and initializes a fresh
    /// `ServerPlayer` including zlib compression state. If no free slot is
    /// available, the connection is closed.
    ///
    /// # Arguments
    ///
    /// * `gs` - Reference to the unified game state (for reading ticker).
    /// * `stream` - The accepted game stream (plain or TLS).
    /// * `addr` - The peer IP address.
    fn new_player(&mut self, gs: &mut GameState, stream: GameStream, addr: std::net::IpAddr) {
        let _ = stream.set_nonblocking(true);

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
            return;
        };

        // Lines still queued for the slot's previous connection must not
        // reach the new one.
        gs.flush_outbox();
        gs.players[n] = ServerPlayer::new();
        gs.players[n].sock = Some(stream);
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

        log::info!("New connection assigned to slot {}", n);
    }

    /// Read available bytes from a player's socket into their input buffer.
    ///
    /// This method attempts a non-blocking read into `inbuf` and updates
    /// `in_len` accordingly. IO errors and disconnects are handled similarly
    /// to the original server behavior.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `_player_idx` - The player slot index.
    fn rec_player(&self, gs: &mut GameState, player_idx: usize) {
        if player_idx >= gs.players.len() {
            log::error!("rec_player: invalid player index {}", player_idx);
            return;
        }

        if gs.players[player_idx].sock.is_none() {
            log::error!("rec_player: no socket for player index {}", player_idx);
            return;
        }

        let in_len = gs.players[player_idx].in_len;
        if in_len >= gs.players[player_idx].inbuf.len() {
            return;
        }

        if let Some(mut sock) = gs.players[player_idx].sock.take() {
            match sock.read(&mut gs.players[player_idx].inbuf[in_len..]) {
                Ok(0) => {
                    log::info!("Connection closed (recv)");
                    let cn = gs.players[player_idx].usnr;
                    gs.players[player_idx].ltick = 0;
                    gs.players[player_idx].rtick = 0;
                    gs.players[player_idx].zs = None;
                    let _ = sock.shutdown(Shutdown::Both);
                    player::connection::plr_logout(gs, cn, player_idx, LogoutReason::Unknown);
                }
                Ok(len) => {
                    gs.players[player_idx].in_len += len;
                    gs.globals.recv += len as i64;
                    gs.players[player_idx].sock = Some(sock);
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                    gs.players[player_idx].sock = Some(sock);
                }
                Err(e) => {
                    log::error!("Connection closed (recv error): {}", e);
                    let cn = gs.players[player_idx].usnr;
                    gs.players[player_idx].ltick = 0;
                    gs.players[player_idx].rtick = 0;
                    gs.players[player_idx].zs = None;
                    let _ = sock.shutdown(Shutdown::Both);
                    player::connection::plr_logout(gs, cn, player_idx, LogoutReason::Unknown);
                }
            }
        }
    }

    /// Flush pending output bytes from `obuf` to the player's TCP socket.
    ///
    /// Handles partial writes and advances the circular buffer pointers. On
    /// fatal socket errors the player slot may be disconnected.
    ///
    /// # Arguments
    ///
    /// * `gs` - Mutable reference to the unified game state.
    /// * `player_idx` - The player slot index.
    fn send_player(&self, gs: &mut GameState, player_idx: usize) {
        if player_idx >= gs.players.len() {
            log::error!("send_player: invalid player index {}", player_idx);
            return;
        }
        if gs.players[player_idx].sock.is_none() {
            log::error!("send_player: no socket for player index {}", player_idx);
            return;
        }

        let iptr = gs.players[player_idx].iptr;
        let optr = gs.players[player_idx].optr;
        let obuf_len = gs.players[player_idx].obuf.len();

        let (len, slice_start) = if iptr < optr {
            (obuf_len - optr, optr)
        } else {
            (iptr - optr, optr)
        };

        if len == 0 {
            return;
        }

        if let Some(mut sock) = gs.players[player_idx].sock.take() {
            let end = slice_start + len;
            let to_send = &gs.players[player_idx].obuf
                [slice_start..end.min(gs.players[player_idx].obuf.len())];

            match sock.write(to_send) {
                Ok(0) => {
                    log::error!("Connection closed (send, wrote 0)");
                    let cn = gs.players[player_idx].usnr;
                    gs.players[player_idx].ltick = 0;
                    gs.players[player_idx].rtick = 0;
                    gs.players[player_idx].zs = None;
                    let _ = sock.shutdown(Shutdown::Both);
                    player::connection::plr_logout(gs, cn, player_idx, LogoutReason::Unknown);
                }
                Ok(ret) => {
                    gs.globals.send += ret as i64;
                    gs.players[player_idx].optr += ret;
                    if gs.players[player_idx].optr >= gs.players[player_idx].obuf.len() {
                        gs.players[player_idx].optr = 0;
                    }
                    gs.players[player_idx].sock = Some(sock);
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                    gs.players[player_idx].sock = Some(sock);
                }
                Err(e) => {
                    log::error!("Connection closed (send error): {}", e);
                    let cn = gs.players[player_idx].usnr;
                    gs.players[player_idx].ltick = 0;
                    gs.players[player_idx].rtick = 0;
                    gs.players[player_idx].zs = None;
                    let _ = sock.shutdown(Shutdown::Both);
                    player::connection::plr_logout(gs, cn, player_idx, LogoutReason::Unknown);
                }
            }
        }
    }
}

impl Drop for Server {
    /// Ensure background writes drain before process teardown.
    ///
    /// In the normal shutdown path `shutdown_background_saver()` will already
    /// have been called explicitly (and will have taken the saver out of
    /// `self.background_saver`), so this call is a no-op there.  In abnormal
    /// exit / panic scenarios the saver may still hold queued jobs; calling
    /// `shutdown_background_saver()` here ensures those writes complete and
    /// that the Valkey connection is cleanly closed during teardown.
    fn drop(&mut self) {
        self.shutdown_background_saver();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    /// Test the Server::new() constructor
    #[test]
    fn test_server_new() {
        let server = Server::new();

        // Verify initial state
        assert!(server.sock.is_none());
        assert!(server.last_tick_time.is_none());
        assert_eq!(server.measurement_interval, 20);

        // Verify statistics buffers are initialized with correct capacity
        // Note: We can't directly access the internal state of StatisticsBuffer,
        // but we can verify they were created without panicking
        let _ = &server.tick_perf_stats;
        let _ = &server.net_io_perf_stats;
    }

    /// Test Server struct field access and initialization
    #[test]
    fn test_server_struct_initialization() {
        let server = Server::new();

        // Test that we can access all fields (compilation test)
        let _ = &server.sock;
        let _ = &server.last_tick_time;
        let _ = &server.tick_perf_stats;
        let _ = &server.net_io_perf_stats;
        let _ = &server.measurement_interval;

        // Test that statistics buffers are properly initialized
        // (We can't inspect their internal state, but we can verify they exist)
        let server2 = Server::new();
        // Each server should have its own statistics buffers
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
            assert!(Server::apply_map_patch(&mut gs.map, &patch));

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
            assert!(!Server::apply_map_patch(&mut gs.map, &patch));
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
            assert!(Server::apply_item_patch(&mut gs.items, &patch));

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
            assert!(!Server::apply_item_patch(&mut gs.items, &patch));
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
            assert!(Server::apply_character_patch(&mut gs.characters, &patch));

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
            assert!(!Server::apply_character_patch(&mut gs.characters, &patch));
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
}
