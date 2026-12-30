//! Per-client simulation task.
//!
//! Each call to [`run`] represents one bot client.  The flow is:
//!
//! 1. Sleep for the staggered ramp-up delay.
//! 2. Call the account API to ensure an account + character exist (`bootstrap_client`).
//! 3. Acquire exclusive access to the shared [`LoginGate`] (`run.login_stagger_secs`),
//!    which serializes ticket-mint/connect/handshake across all clients so recently
//!    spawned characters have time to move away from the spawn point before the next
//!    one arrives — the gate is held until this client's login actually finishes (or
//!    fails), not released on a pre-computed schedule.
//! 4. Mint a fresh one-time login ticket (`mint_ticket`).
//! 5. Establish a TLS connection and complete the game-login handshake, then release
//!    the `LoginGate`.
//! 6. Enter the main loop:
//!    - Read framed server packets, track position from `SV_SETORIGIN`, record RTT from `SV_PONG`.
//!    - Increment the client ticker on each frame; send `CL_CTICK` every 16 frames.
//!    - The first time a position is known, and if `movement.enable_dispersion` is set,
//!      say the god password and `/goto` a random in-bounds location once (see
//!      [`maybe_send_dispersion`]), spreading newly spawned characters away from the
//!      shared spawn point.
//!    - Send a random movement command every `movement.interval_ms` milliseconds.
//!    - Optionally send `CL_PING` every `ping.interval_secs` seconds.
//!    - Send each configured `[[commands]]` entry (e.g. `/rank`, `/who`) on its
//!      own `interval_secs` (see [`maybe_send_commands`]).
//!    - When enabled under `[behavior]`, periodically cast a known spell
//!      (`behavior.cast`), say a chat line (`behavior.chat`), or `CL_USE` a
//!      nearby usable item (`behavior.interact`). Decisions come from the
//!      bot's [`BotProfile`] (class, known skills) and its [`WorldView`].
//! 7. On shutdown, the task exits and bumps the disconnect counter.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use mag_core::autoloot::AutolootConfig;
use mag_core::client_commands::ClientCommand;
use mag_core::constants::{HOME_START_X, HOME_START_Y, SERVER_MAPX, SERVER_MAPY};
use mag_core::depot::DepotActionKind;
use mag_core::server_commands::{ServerCommand, ServerCommandData};
use mag_core::skills::get_skill_name;
use rand::Rng;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{Semaphore, broadcast};
use tokio::time::{Duration, MissedTickBehavior, interval};
use tokio_rustls::TlsConnector;

use crate::api_bootstrap::{BotCharacter, RateLimiter, bootstrap_client, mint_ticket};
use crate::behavior::{BotProfile, Persona, pick_chat_message, pick_interact_target};
use crate::config::LoadTestConfig;
use crate::login_gate::LoginGate;
use crate::metrics::Metrics;
use crate::net_impair;
use crate::protocol::{FramedReader, GameStream, TlsGameStream};
use crate::valkey_bootstrap::{SeededBot, ValkeyBootstrapper};
use crate::world_view::WorldView;

/// Shared bootstrap backend selected for the run (`api` vs `valkey`).
#[derive(Clone)]
pub enum BootstrapBackend {
    /// Traditional HTTP account API bootstrap + ticket minting.
    Api {
        http: Arc<reqwest::Client>,
        rate_limiter: Arc<RateLimiter>,
    },
    /// Pre-seeded Valkey bots + direct Valkey ticket minting.
    Valkey {
        bootstrapper: Arc<ValkeyBootstrapper>,
        seeded: Arc<Vec<SeededBot>>,
    },
}

/// Margin (in tiles) kept away from the map edges when picking a random
/// dispersion `/goto` target, avoiding `usize` underflow in the server's
/// fuzzy-placement logic (`God::transfer_char` tries the target ± 3 tiles).
const DISPERSION_MARGIN: i32 = 20;

/// Chebyshev radius around the Temple of Rebirth spawn point
/// (`HOME_START_X`, `HOME_START_Y`) within which a bot is considered still
/// crowding the spawn room (e.g. its initial `/goto` hit an unwalkable area or
/// it died and respawned) and will retry dispersion.
const SPAWN_CROWDING_RADIUS: i32 = 20;

/// Minimum interval between dispersion `/goto` retries when a bot remains near
/// the spawn point, staying well below the server's 1 say/sec limit.
const DISPERSION_RETRY_INTERVAL: Duration = Duration::from_secs(3);

// ---------------------------------------------------------------------------
// Per-client state
// ---------------------------------------------------------------------------

struct ClientState {
    /// Number of server tick frames received since login.
    client_ticker: u32,
    /// Value of `client_ticker` the last time `CL_CTICK` was sent.
    last_ctick_sent: u32,
    /// Known world X position (from the most recent `SV_SETORIGIN`).
    self_x: Option<i16>,
    /// Known world Y position (from the most recent `SV_SETORIGIN`).
    self_y: Option<i16>,
    /// Sequence counter for outgoing `CL_PING` packets.
    ping_seq: u32,
    /// Map from ping sequence number to the time the ping was sent.
    ping_times: HashMap<u32, Instant>,
    /// Instant of the most recently received tick frame (for gap detection).
    last_tick_instant: Option<Instant>,
    /// Milliseconds elapsed since the task started, used as CL_PING timestamp.
    start: Instant,
    /// Whether the initial login dispersion sequence (god password + `/goto`)
    /// has already been sent for this client.
    dispersion_done: bool,
    /// When the most recent dispersion `/goto` was sent, used to throttle
    /// retries if the bot is still (or back) near the shared spawn point.
    last_dispersion_attempt: Option<Instant>,
    /// Tracked identity (class, sex, name) and server-reported skills.
    profile: BotProfile,
    /// Bot-side model of the visible map window (usable items, characters).
    world: WorldView,
}

impl ClientState {
    fn new(character: BotCharacter) -> Self {
        Self {
            client_ticker: 0,
            last_ctick_sent: 0,
            self_x: None,
            self_y: None,
            ping_seq: 0,
            ping_times: HashMap::new(),
            last_tick_instant: None,
            start: Instant::now(),
            dispersion_done: false,
            last_dispersion_attempt: None,
            profile: BotProfile::new(character),
            world: WorldView::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Runs a single bot client from bootstrap through the full game session.
///
/// # Arguments
///
/// * `index` - Bot index, used for username derivation and log messages.
/// * `config` - Shared load-test configuration.
/// * `rate_limiter` - Shared API rate limiter.
/// * `login_gate` - Shared gate granting exclusive access to the ticket-mint/
///   connect/handshake sequence, giving recently spawned characters time to
///   move away from the spawn point before the next character logs in.
/// * `god_password` - God password used for one-shot login dispersion; empty
///   when `movement.enable_dispersion` is disabled.
/// * `http` - Shared HTTP client reused across every bot task; building a
///   fresh client per bot/request multiplies connection-pool/TLS-context fd
///   usage and can exhaust the process's open-file limit under load.
/// * `metrics` - Shared metrics store.
/// * `shutdown` - Broadcast receiver; fires when the run duration elapses.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    index: usize,
    config: Arc<LoadTestConfig>,
    backend: BootstrapBackend,
    tls_connector: Arc<TlsConnector>,
    login_gate: Arc<LoginGate>,
    login_concurrency: Arc<Semaphore>,
    god_password: Arc<String>,
    metrics: Arc<Metrics>,
    mut shutdown: broadcast::Receiver<()>,
) {
    // Staggered ramp-up: spread connections evenly over `ramp_up_secs`.
    let ramp_delay = if config.run.num_clients <= 1 {
        Duration::ZERO
    } else {
        let slot_secs = config.run.ramp_up_secs / (config.run.num_clients - 1).max(1) as f64;
        Duration::from_secs_f64(slot_secs * index as f64)
    };

    tokio::select! {
        _ = tokio::time::sleep(ramp_delay) => {}
        _ = shutdown.recv() => return,
    }

    let persona = Persona::for_index(index);

    // Resolve character identity via either HTTP API or pre-seeded Valkey records.
    let (character, api_jwt, valkey_bot): (BotCharacter, Option<String>, Option<SeededBot>) =
        match &backend {
            BootstrapBackend::Api { http, rate_limiter } => {
                match bootstrap_client(index, &config, http, rate_limiter).await {
                    Ok((jwt, ch)) => (ch, Some(jwt), None),
                    Err(e) => {
                        log::warn!("Client {index}: bootstrap failed — {e:#}");
                        metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                }
            }
            BootstrapBackend::Valkey { seeded, .. } => match seeded.get(index) {
                Some(bot) => (bot.character.clone(), None, Some(bot.clone())),
                None => {
                    log::warn!("Client {index}: missing pre-seeded Valkey bot record");
                    metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            },
        };
    let character_id = character.id;
    metrics.record_class(character.class);
    if config.behavior.use_personas {
        metrics.record_persona(persona);
    }

    // Bound simultaneous in-flight handshakes so fast ramps never trip the
    // server's `MAX_PENDING_HANDSHAKES` / `MAX_PREAUTH_PLAYERS` caps, and
    // optionally serialize logins via `LoginGate` when `login_stagger_secs > 0`.
    let _login_permit = tokio::select! {
        p = login_concurrency.acquire() => match p {
            Ok(permit) => permit,
            Err(_) => return,
        },
        _ = shutdown.recv() => return,
    };
    let login_slot = tokio::select! {
        slot = login_gate.acquire() => slot,
        _ = shutdown.recv() => return,
    };

    // Mint a fresh one-time ticket just before connecting.
    let ticket = match (&backend, api_jwt.as_deref(), valkey_bot.as_ref()) {
        (BootstrapBackend::Api { http, rate_limiter }, Some(jwt), _) => {
            match mint_ticket(jwt, character_id, &config, http, rate_limiter).await {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("Client {index}: ticket mint failed — {e}");
                    metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
        }
        (BootstrapBackend::Valkey { bootstrapper, .. }, _, Some(bot)) => {
            match bootstrapper.mint_ticket(bot).await {
                Ok(t) => t,
                Err(e) => {
                    log::warn!("Client {index}: Valkey ticket mint failed — {e:#}");
                    metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
        }
        _ => unreachable!("bootstrap backend matches resolved identity"),
    };

    // Establish TLS connection using the shared connector.
    let mut stream = match GameStream::connect_with_connector(
        &tls_connector,
        &config.server.host,
        config.server.port,
    )
    .await
    {
        Ok(s) => s,
        Err(e) => {
            log::warn!("Client {index}: connect failed — {e}");
            metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };

    // Game-login handshake.
    if let Err(e) = stream.handshake(ticket).await {
        log::warn!("Client {index}: handshake failed — {e}");
        metrics.connect_errors.fetch_add(1, Ordering::Relaxed);
        return;
    }

    metrics.connected.fetch_add(1, Ordering::Relaxed);
    let connected_at = Instant::now();
    log::debug!(
        "Client {index}: logged in (character_id={character_id} name={} class={:?} persona={})",
        character.name,
        character.class,
        persona.as_str(),
    );

    // Release login gate and concurrency permit once the handshake finishes.
    drop(login_slot);
    drop(_login_permit);

    // Split the TLS stream so reads and writes are independent.
    let (read_half, write_half) = tokio::io::split(stream.into_inner());

    game_loop(
        index,
        persona,
        character,
        read_half,
        write_half,
        config,
        god_password,
        metrics.clone(),
        &mut shutdown,
    )
    .await;

    metrics
        .total_client_connected_ms
        .fetch_add(connected_at.elapsed().as_millis() as u64, Ordering::Relaxed);
    metrics.disconnects.fetch_add(1, Ordering::Relaxed);
    log::debug!("Client {index}: disconnected");
}

// ---------------------------------------------------------------------------
// Game loop
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn game_loop(
    index: usize,
    persona: Persona,
    character: BotCharacter,
    read_half: ReadHalf<TlsGameStream>,
    mut write_half: WriteHalf<TlsGameStream>,
    config: Arc<LoadTestConfig>,
    god_password: Arc<String>,
    metrics: Arc<Metrics>,
    shutdown: &mut broadcast::Receiver<()>,
) {
    // Background read task: continuously drains the TLS read half into a channel.
    let (data_tx, mut data_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(128);
    let metrics_read = metrics.clone();
    tokio::spawn(async move {
        let mut read_half = read_half;
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match tokio::io::AsyncReadExt::read(&mut read_half, &mut buf).await {
                Ok(0) => break, // server closed connection
                Ok(n) => {
                    metrics_read.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
                    if data_tx.send(buf[..n].to_vec()).await.is_err() {
                        break; // main loop exited
                    }
                }
                Err(e) => {
                    log::debug!("Client {index}: read error — {e}");
                    break;
                }
            }
        }
    });

    let mut state = ClientState::new(character);
    let mut framed = FramedReader::new();
    let mut rng = StdRng::from_os_rng();

    // Send one-time session setup packets matching a real client:
    // upload grave autoloot preferences and set combat stance for hunters.
    let behavior = &config.behavior;
    if behavior.combat.autoloot_graves {
        let autoloot_bytes =
            ClientCommand::new_autoloot_config(&AutolootConfig::default()).to_bytes();
        let _ = write_half.write_all(&autoloot_bytes).await;
        metrics
            .bytes_out
            .fetch_add(autoloot_bytes.len() as u64, Ordering::Relaxed);
        metrics.pkts_out.fetch_add(1, Ordering::Relaxed);
    }
    if behavior.combat.enabled && (!behavior.use_personas || persona == Persona::Hunter) {
        let mode_bytes = ClientCommand::new_mode(2).to_bytes();
        let _ = write_half.write_all(&mode_bytes).await;
        metrics
            .bytes_out
            .fetch_add(mode_bytes.len() as u64, Ordering::Relaxed);
        metrics.pkts_out.fetch_add(1, Ordering::Relaxed);
    }

    // Persona-scaled movement cadence & radius.
    let (move_interval_ms, move_radius, does_move) = if behavior.use_personas {
        match persona {
            Persona::Hunter => (
                config.movement.interval_ms.clamp(2_000, 4_500),
                config.movement.radius.min(12),
                true,
            ),
            Persona::TownSocial => (
                (config.movement.interval_ms * 2).clamp(4_500, 9_000),
                config.movement.radius.min(10),
                true,
            ),
            Persona::Explorer => (
                (config.movement.interval_ms / 2).clamp(1_500, 3_000),
                config.movement.radius.max(16),
                true,
            ),
            Persona::TownIdle => (config.movement.interval_ms.max(15_000), 0, false),
        }
    } else {
        (config.movement.interval_ms, config.movement.radius, true)
    };

    let mut move_timer = phased_interval(move_interval_ms, &mut rng);
    let mut combat_timer = phased_interval(behavior.combat.interval_ms, &mut rng);
    let mut cast_timer = phased_interval(behavior.cast.interval_ms, &mut rng);
    let mut chat_timer = phased_interval(behavior.chat.interval_ms, &mut rng);
    let mut interact_timer = phased_interval(behavior.interact.interval_ms, &mut rng);

    let ping_interval_ms = (config.ping.interval_secs * 1000.0) as u64;
    let mut ping_timer = phased_interval(ping_interval_ms.max(1), &mut rng);

    // Periodic slash-commands (`[[commands]]`) with randomized initial phase so
    // bots never fire `/who` or `/rank` in synchronized waves.
    let now = Instant::now();
    let mut command_due: Vec<Instant> = config
        .commands
        .iter()
        .map(|c| {
            let period = c.interval_secs.max(1.0);
            let initial_delay = rng.random_range(0.0..period);
            now + Duration::from_secs_f64(initial_delay)
        })
        .collect();
    let mut command_timer = interval(Duration::from_millis(500));
    command_timer.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut anchor_pos: Option<(i16, i16)> = None;
    let mut active_target: Option<u16> = None;
    let mut graceful_shutdown = false;

    'main: loop {
        let has_position = state.self_x.is_some();
        if has_position && anchor_pos.is_none() {
            anchor_pos = Some((state.self_x.unwrap(), state.self_y.unwrap()));
        }

        let ping_enabled = config.ping.enabled && state.client_ticker > 0;
        let combat_enabled = behavior.combat.enabled
            && has_position
            && (!behavior.use_personas || persona == Persona::Hunter);
        let cast_enabled = behavior.cast.enabled
            && has_position
            && (!behavior.use_personas || matches!(persona, Persona::Hunter | Persona::Explorer));
        let chat_enabled = behavior.chat.enabled
            && has_position
            && (!behavior.use_personas || persona != Persona::Explorer);
        let interact_enabled = behavior.interact.enabled
            && has_position
            && (!behavior.use_personas
                || matches!(persona, Persona::TownSocial | Persona::Explorer));

        tokio::select! {
            // Shutdown signal — send graceful CmdExit + TLS close_notify.
            _ = shutdown.recv() => {
                graceful_shutdown = true;
                break 'main;
            }

            // Inbound data from the background read task
            maybe_data = data_rx.recv() => {
                let data = match maybe_data {
                    Some(d) => d,
                    None => break 'main,
                };

                framed.feed(&data);

                loop {
                    match framed.next_frame_payload() {
                        Err(e) => {
                            log::warn!("Client {index}: frame error — {e}");
                            break 'main;
                        }
                        Ok(None) => break,
                        Ok(Some(payload)) => {
                            if !payload.is_empty() {
                                match FramedReader::split_commands(&payload) {
                                    Err(e) => {
                                        log::debug!("Client {index}: split_commands error — {e}");
                                    }
                                    Ok(cmds) => {
                                        for cmd_bytes in cmds {
                                            process_command(
                                                index,
                                                &cmd_bytes,
                                                &mut state,
                                                &metrics,
                                            );
                                            if state.client_ticker == u32::MAX {
                                                break 'main;
                                            }
                                        }
                                    }
                                }
                            }

                            on_tick(index, &mut state, &mut write_half, &metrics).await;

                            maybe_send_dispersion(
                                index,
                                &mut state,
                                &mut write_half,
                                &config,
                                &god_password,
                                &mut rng,
                                &metrics,
                            )
                            .await;
                        }
                    }
                }
            }

            // PvE Combat & Grave Auto-Loot (Hunters)
            _ = combat_timer.tick(), if combat_enabled => {
                if behavior.combat.autoloot_graves
                    && let Some(&(gx, gy)) = state
                        .world
                        .graves_within(behavior.combat.loot_radius)
                        .first()
                {
                    let cmd = ClientCommand::new_autoloot_graves(gx as i16, gy);
                    send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                    metrics.autoloots_sent.fetch_add(1, Ordering::Relaxed);
                }

                let monsters = state
                    .world
                    .hostile_monsters_within(behavior.combat.engage_radius);
                if let Some(target) = monsters.first() {
                    let ch_nr = target.ch_nr;
                    active_target = Some(ch_nr);
                    let cmd = ClientCommand::new_attack(u32::from(ch_nr));
                    send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                    metrics.attacks_sent.fetch_add(1, Ordering::Relaxed);

                    if behavior.cast.enabled
                        && behavior.cast.allow_hostile
                        && let Some(c) = state.profile.pick_offensive_cast(u32::from(ch_nr), &mut rng)
                    {
                        let skill_cmd = ClientCommand::new_skill(
                            c.skill as u32,
                            c.target,
                            u32::from(state.profile.braveness),
                        );
                        send_impaired(
                            index,
                            &mut write_half,
                            skill_cmd,
                            &config,
                            &mut rng,
                            &metrics,
                        )
                        .await;
                        metrics.casts_sent.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    active_target = None;
                }
            }

            // Periodic movement
            _ = move_timer.tick(), if has_position => {
                if !does_move {
                    if let Some(peer) = state.world.friendly_chars_within(8).choose(&mut rng) {
                        let cmd = ClientCommand::new_look(u32::from(peer.ch_nr));
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.looks_sent.fetch_add(1, Ordering::Relaxed);
                    } else {
                        let (x, y) = (state.self_x.unwrap(), state.self_y.unwrap());
                        let dx: i16 = rng.random_range(-1..=1);
                        let dy: i16 = rng.random_range(-1..=1);
                        if dx != 0 || dy != 0 {
                            let cmd = ClientCommand::new_turn(x.saturating_add(dx), i32::from(y.saturating_add(dy)));
                            send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        }
                    }
                    continue;
                }

                if behavior.use_personas && persona == Persona::Hunter && active_target.is_some() {
                    continue;
                }

                let (x, y) = (state.self_x.unwrap(), state.self_y.unwrap());
                let (base_x, base_y) = if behavior.use_personas && persona != Persona::Explorer {
                    let (ax, ay) = anchor_pos.unwrap_or((x, y));
                    let dist = (i32::from(x) - i32::from(ax))
                        .abs()
                        .max((i32::from(y) - i32::from(ay)).abs());
                    if dist > 28 { (ax, ay) } else { (x, y) }
                } else {
                    (x, y)
                };

                let dx: i16 = rng.random_range(-move_radius..=move_radius);
                let dy: i16 = rng.random_range(-move_radius..=move_radius);
                let tx = base_x.saturating_add(dx).clamp(20, SERVER_MAPX as i16 - 20);
                let ty = i32::from(base_y.saturating_add(dy)).clamp(20, SERVER_MAPY - 20);
                let cmd = ClientCommand::new_move(tx, ty);
                send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
            }

            // Periodic ping
            _ = ping_timer.tick(), if ping_enabled => {
                state.ping_seq = state.ping_seq.wrapping_add(1);
                let seq = state.ping_seq;
                let elapsed_ms = state.start.elapsed().as_millis() as u32;
                state.ping_times.insert(seq, Instant::now());
                let cmd = ClientCommand::new_ping(seq, elapsed_ms);
                send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
            }

            // Periodic slash-commands (`[[commands]]`)
            _ = command_timer.tick(), if has_position && !config.commands.is_empty() => {
                maybe_send_commands(
                    index,
                    &config,
                    &mut command_due,
                    &mut write_half,
                    &mut rng,
                    &metrics,
                )
                .await;
            }

            // Periodic healing, aura maintenance, and self-buff casting
            _ = cast_timer.tick(), if cast_enabled => {
                let choice = if behavior.use_personas {
                    state
                        .profile
                        .pick_heal_cast()
                        .or_else(|| state.profile.pick_buff_cast(&mut rng))
                } else {
                    state
                        .profile
                        .pick_cast(&state.world, behavior.cast.allow_hostile, &mut rng)
                };
                match choice {
                    Some(c) => {
                        let cmd = ClientCommand::new_skill(
                            c.skill as u32,
                            c.target,
                            u32::from(state.profile.braveness),
                        );
                        log::debug!(
                            "Client {index}: casting {} (skill={}) target={}",
                            get_skill_name(c.skill),
                            c.skill,
                            c.target,
                        );
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.casts_sent.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        metrics.casts_skipped.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }

            // Periodic chat (`[behavior.chat]`)
            _ = chat_timer.tick(), if chat_enabled => {
                let text = pick_chat_message(&behavior.chat.messages, &mut rng).to_owned();
                if send_say_text(&mut write_half, &text, &metrics).await {
                    metrics.chats_sent.fetch_add(1, Ordering::Relaxed);
                    log::trace!("Client {index}: said {text:?}");
                } else {
                    metrics.chats_errors.fetch_add(1, Ordering::Relaxed);
                }
            }

            // Periodic world interaction
            _ = interact_timer.tick(), if interact_enabled => {
                if behavior.use_personas && persona == Persona::TownSocial {
                    let roll: u8 = rng.random_range(0..10);
                    if roll < 4
                        && let Some(peer) = state.world.friendly_chars_within(10).choose(&mut rng)
                    {
                        let cmd = ClientCommand::new_look(u32::from(peer.ch_nr));
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.looks_sent.fetch_add(1, Ordering::Relaxed);
                        continue;
                    } else if roll < 6
                        && let Some(&(ix, iy)) = state.world.ground_items_within(8).choose(&mut rng)
                    {
                        let cmd = ClientCommand::new_look_item(ix as i16, iy);
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.looks_sent.fetch_add(1, Ordering::Relaxed);
                        continue;
                    } else if roll == 6 {
                        let cmd = ClientCommand::new_depot_action(DepotActionKind::SelectTab, 0);
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.interacts_sent.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                } else if behavior.use_personas
                    && persona == Persona::Explorer
                    && rng.random_bool(0.25)
                    && let Some(&(ix, iy)) = state.world.ground_items_within(4).choose(&mut rng)
                {
                    let cmd = ClientCommand::new_pickup(ix as i16, iy);
                    send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                    metrics.interacts_sent.fetch_add(1, Ordering::Relaxed);
                    continue;
                }

                match pick_interact_target(&state.world, behavior.interact.radius, &mut rng) {
                    Some((x, y)) => {
                        log::debug!("Client {index}: using item at {x},{y}");
                        let cmd = ClientCommand::new_use(x as i16, y);
                        send_impaired(index, &mut write_half, cmd, &config, &mut rng, &metrics).await;
                        metrics.interacts_sent.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        metrics.interacts_skipped.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    if graceful_shutdown {
        let exit_bytes = ClientCommand::new_exit().to_bytes();
        let _ = write_half.write_all(&exit_bytes).await;
        let _ = write_half.shutdown().await;
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Builds a periodic timer for a `[behavior.*]` action whose first tick is
/// delayed by a random fraction of the period.
///
/// Every bot builds its timers at login; without a phase offset, bots that
/// logged in during the same second would all cast/chat/interact in the
/// same tick for the rest of the run, which is an unrealistic burst pattern.
///
/// # Arguments
///
/// * `interval_ms` - Period in milliseconds (clamped to at least 1).
/// * `rng` - RNG for the phase offset.
///
/// # Returns
///
/// * A `Skip`-behaviour interval whose first tick is `0..period` in the future.
fn phased_interval(interval_ms: u64, rng: &mut impl Rng) -> tokio::time::Interval {
    let period = Duration::from_millis(interval_ms.max(1));
    let phase = Duration::from_millis(rng.random_range(0..interval_ms.max(1)));
    let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + phase, period);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    timer
}

/// Processes a single server command byte slice, updating client state.
///
/// Sets `state.client_ticker = u32::MAX` as a sentinel when `SV_EXIT` is received,
/// to signal the game loop to break.
fn process_command(index: usize, cmd_bytes: &[u8], state: &mut ClientState, metrics: &Metrics) {
    let Some(cmd) = ServerCommand::from_bytes(cmd_bytes) else {
        return;
    };

    // Keep the map window model current (scrolls, tile flags, origin).
    state.world.apply(&cmd);

    match cmd.structured_data {
        ServerCommandData::SetOrigin { .. } => {
            // Origin is the top-left of the visible grid; player sits at center.
            let was_unknown = state.self_x.is_none();
            let (x, y) = state.world.self_pos().unwrap_or((0, 0));
            state.self_x = Some(x);
            state.self_y = Some(y);
            if was_unknown {
                log::debug!(
                    "Client {index}: class={:?} castable skills: [{}]",
                    state.profile.class(),
                    state.profile.describe_skills(),
                );
            }
        }
        ServerCommandData::SetCharSkill {
            index: skill,
            values,
        } => {
            state.profile.set_skill(skill, &values);
        }
        ServerCommandData::SetCharAttrib {
            index: attrib,
            values,
        } => {
            state.profile.set_attrib(attrib, &values);
        }
        ServerCommandData::SetCharHp { values } => {
            state.profile.set_hp_max(&values);
        }
        ServerCommandData::SetCharEndur { values } => {
            state.profile.set_end_max(&values);
        }
        ServerCommandData::SetCharMana { values } => {
            state.profile.set_mana_max(&values);
        }
        ServerCommandData::SetCharAHP { value } => {
            state.profile.hp_cur = value;
        }
        ServerCommandData::SetCharAEnd { value } => {
            state.profile.end_cur = value;
        }
        ServerCommandData::SetCharAMana { value } => {
            state.profile.mana_cur = value;
        }
        ServerCommandData::SetCharSpell {
            index: slot,
            active,
            skill_nr,
            ..
        } => {
            state.profile.set_active_spell(slot, active, skill_nr);
        }
        ServerCommandData::Pong { seq, .. } => {
            if let Some(sent_at) = state.ping_times.remove(&seq) {
                let rtt_ms = sent_at.elapsed().as_millis() as u32;
                metrics.push_rtt(rtt_ms);
                log::trace!("Client {index}: RTT seq={seq} rtt={rtt_ms}ms");
            }
        }
        ServerCommandData::Exit { reason } => {
            log::info!("Client {index}: SV_EXIT reason={reason}");
            state.client_ticker = u32::MAX; // sentinel: break game loop
        }
        _ => {}
    }
}

/// Called once per received tick frame to update timing metrics and send `CL_CTICK`.
///
/// `CL_CTICK` bypasses network impairment; it must reach the server promptly or
/// the server will disconnect the client for being too slow.
async fn on_tick(
    index: usize,
    state: &mut ClientState,
    write_half: &mut WriteHalf<TlsGameStream>,
    metrics: &Metrics,
) {
    // Guard: sentinel value signals requested disconnect.
    if state.client_ticker == u32::MAX {
        return;
    }

    state.client_ticker = state.client_ticker.wrapping_add(1);
    metrics.ticks_total.fetch_add(1, Ordering::Relaxed);

    // Track inter-tick gaps to detect server slowdowns.
    let now = Instant::now();
    if let Some(prev) = state.last_tick_instant.replace(now) {
        let gap_ms = prev.elapsed().as_millis() as u32;
        if gap_ms > 100 {
            metrics.tick_gap_late.fetch_add(1, Ordering::Relaxed);
            log::trace!("Client {index}: late tick gap {gap_ms}ms");
        }
    }

    // Send CL_CTICK every 16 received frames (mirrors real client logic).
    let t = state.client_ticker;
    if t != 0 && (t & 15) == 0 && t != state.last_ctick_sent {
        state.last_ctick_sent = t;
        let cmd = ClientCommand::new_tick(t);
        let bytes = cmd.to_bytes();
        let len = bytes.len();
        if write_half.write_all(&bytes).await.is_err() {
            log::debug!("Client {index}: CTick write failed");
            state.client_ticker = u32::MAX;
            return;
        }
        metrics.bytes_out.fetch_add(len as u64, Ordering::Relaxed);
        metrics.pkts_out.fetch_add(1, Ordering::Relaxed);
    }
}

/// Sends a command with optional latency, jitter, and drop impairment applied.
///
/// `CL_CTICK` is intentionally NOT routed through this function.
async fn send_impaired(
    index: usize,
    write_half: &mut WriteHalf<TlsGameStream>,
    cmd: ClientCommand,
    config: &LoadTestConfig,
    rng: &mut StdRng,
    metrics: &Metrics,
) {
    if net_impair::should_drop(&config.impairment, rng) {
        log::trace!("Client {index}: dropped {:?}", cmd.header);
        return;
    }

    let delay = net_impair::send_delay(&config.impairment, rng);
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }

    let bytes = cmd.to_bytes();
    let len = bytes.len();
    if write_half.write_all(&bytes).await.is_err() {
        log::debug!("Client {index}: send failed");
        return;
    }
    metrics.bytes_out.fetch_add(len as u64, Ordering::Relaxed);
    metrics.pkts_out.fetch_add(1, Ordering::Relaxed);
}

/// Returns whether `(x, y)` lies within [`SPAWN_CROWDING_RADIUS`] tiles of the
/// shared starting spawn point (`HOME_START_X`, `HOME_START_Y`).
fn is_near_start_spawn(x: i16, y: i16) -> bool {
    let dx = (i32::from(x) - HOME_START_X).abs();
    let dy = (i32::from(y) - HOME_START_Y).abs();
    dx.max(dy) <= SPAWN_CROWDING_RADIUS
}

/// Sends the login dispersion sequence and retries `/goto` if the bot remains
/// (or respawns after death) near the shared starting spawn room.
///
/// The first time a world position is known (`state.self_x.is_some()`) and
/// dispersion is enabled, this says the god password (granting God/Imp flags
/// server-side) and then `/goto`s a random in-bounds map location, so the
/// character moves away from the crowded shared spawn point before normal
/// periodic movement takes over. If a `/goto` target was unwalkable or the bot
/// later dies and respawns at the Temple of Rebirth, it retries `/goto` every
/// [`DISPERSION_RETRY_INTERVAL`] until it leaves the spawn area.
///
/// # Arguments
///
/// * `index` - Bot index, used in log messages.
/// * `state` - Mutable per-client state; consulted for the current position
///   and updated to track dispersion attempts.
/// * `write_half` - Write half of the TLS connection to send packets on.
/// * `config` - Shared load-test configuration (`movement.enable_dispersion`).
/// * `god_password` - God password to say; dispersion is skipped when empty.
/// * `rng` - Shared RNG used to pick the random `/goto` target.
/// * `metrics` - Shared metrics store, updated with dispersion counters.
async fn maybe_send_dispersion(
    index: usize,
    state: &mut ClientState,
    write_half: &mut WriteHalf<TlsGameStream>,
    config: &LoadTestConfig,
    god_password: &str,
    rng: &mut StdRng,
    metrics: &Metrics,
) {
    if god_password.is_empty() || !config.movement.enable_dispersion {
        return;
    }
    let (Some(x), Some(y)) = (state.self_x, state.self_y) else {
        return;
    };

    let now = Instant::now();
    if !state.dispersion_done {
        // Mark done immediately so the god password is only sent once.
        state.dispersion_done = true;
        state.last_dispersion_attempt = Some(now);

        let (tx, ty) = random_dispersion_target(rng);
        let goto_text = format!("/goto {tx} {ty}");

        let ok = send_say_text(write_half, god_password, metrics).await
            && send_say_text(write_half, &goto_text, metrics).await;

        if ok {
            metrics.dispersion_sent.fetch_add(1, Ordering::Relaxed);
            log::info!("Client {index}: dispersion — said god password, /goto {tx} {ty}");
        } else {
            metrics.dispersion_errors.fetch_add(1, Ordering::Relaxed);
            log::warn!("Client {index}: dispersion send failed");
        }
        return;
    }

    // If the initial `/goto` hit an unwalkable area or the bot died and
    // respawned at the Temple of Rebirth, keep retrying `/goto` so the small
    // spawn room does not fill up and block subsequent logins with `NoRoom`.
    if !is_near_start_spawn(x, y) {
        return;
    }
    if state
        .last_dispersion_attempt
        .is_some_and(|last| now.duration_since(last) < DISPERSION_RETRY_INTERVAL)
    {
        return;
    }

    state.last_dispersion_attempt = Some(now);
    let (tx, ty) = random_dispersion_target(rng);
    let goto_text = format!("/goto {tx} {ty}");
    if send_say_text(write_half, &goto_text, metrics).await {
        log::debug!("Client {index}: re-dispersing from ({x},{y}) -> /goto {tx} {ty}");
    } else {
        metrics.dispersion_errors.fetch_add(1, Ordering::Relaxed);
        log::warn!("Client {index}: re-dispersion send failed");
    }
}

/// Picks a random, in-bounds `/goto` target on the server map.
///
/// Coordinates are drawn uniformly from within [`DISPERSION_MARGIN`] tiles of
/// each map edge. This is a best-effort "valid" location: it guarantees the
/// coordinates are within `SERVER_MAPX`/`SERVER_MAPY` bounds with enough
/// margin to avoid edge-underflow in the server's fuzzy placement logic, but
/// does not guarantee the target tile itself is walkable — the server's
/// `/goto` handler already retries a few nearby tiles and simply logs a
/// failure message if the whole area is blocked.
///
/// # Arguments
///
/// * `rng` - RNG used to pick the coordinates.
///
/// # Returns
///
/// * A random `(x, y)` pair within the safe map bounds.
fn random_dispersion_target(rng: &mut StdRng) -> (i32, i32) {
    let x = rng.random_range(DISPERSION_MARGIN..SERVER_MAPX - DISPERSION_MARGIN);
    let y = rng.random_range(DISPERSION_MARGIN..SERVER_MAPY - DISPERSION_MARGIN);
    (x, y)
}

/// Sends a chat/say command, bypassing network impairment.
///
/// Splits `text` into the 8 `CmdInput1..8` packets expected by the server
/// (mirrors the real client's `new_say_packets` usage) and writes them in
/// order. Like `CL_CTICK`, dispersion setup traffic is not subject to
/// simulated latency/jitter/drop, since it is one-shot setup rather than
/// simulated gameplay traffic.
///
/// # Arguments
///
/// * `write_half` - Write half of the TLS connection to send packets on.
/// * `text` - Chat text to send (up to 120 bytes; longer text is truncated).
/// * `metrics` - Shared metrics store, updated with bytes/packets sent.
///
/// # Returns
///
/// * `true` if all 8 packets were written successfully, `false` on the first
///   write error (the caller should treat this as a failed dispersion attempt).
async fn send_say_text(
    write_half: &mut WriteHalf<TlsGameStream>,
    text: &str,
    metrics: &Metrics,
) -> bool {
    for pkt in ClientCommand::new_say_packets(text.as_bytes()) {
        let bytes = pkt.to_bytes();
        let len = bytes.len();
        if write_half.write_all(&bytes).await.is_err() {
            return false;
        }
        metrics.bytes_out.fetch_add(len as u64, Ordering::Relaxed);
        metrics.pkts_out.fetch_add(1, Ordering::Relaxed);
    }
    true
}

/// Sends every configured `[[commands]]` entry whose due time has elapsed,
/// then reschedules it for `now + interval_secs`.
///
/// Called on a fixed, coarse-grained shared timer (see `command_timer` in
/// [`game_loop`]) rather than one `select!` branch per entry, since the
/// number of configured commands is only known at runtime. Rescheduling from
/// `now` (rather than accumulating `due += interval`) means a delayed check
/// only pushes that one send back instead of causing a catch-up burst.
///
/// # Arguments
///
/// * `index` - Bot index, used in log messages.
/// * `config` - Shared load-test configuration (`commands` entries).
/// * `command_due` - Mutable per-client due-time for each `config.commands`
///   entry, indexed in the same order; updated in place after a send.
/// * `write_half` - Write half of the TLS connection to send packets on.
/// * `metrics` - Shared metrics store, updated with sent/error counters.
async fn maybe_send_commands(
    index: usize,
    config: &LoadTestConfig,
    command_due: &mut [Instant],
    write_half: &mut WriteHalf<TlsGameStream>,
    rng: &mut StdRng,
    metrics: &Metrics,
) {
    let now = Instant::now();
    for (i, entry) in config.commands.iter().enumerate() {
        if now < command_due[i] {
            continue;
        }
        let base = entry.interval_secs.max(1.0);
        let jittered = base * rng.random_range(0.75..=1.25);
        command_due[i] = now + Duration::from_secs_f64(jittered);

        if send_say_text(write_half, &entry.command, metrics).await {
            metrics.commands_sent.fetch_add(1, Ordering::Relaxed);
            log::trace!("Client {index}: sent command {:?}", entry.command);
        } else {
            metrics.commands_errors.fetch_add(1, Ordering::Relaxed);
            log::debug!("Client {index}: failed to send command {:?}", entry.command);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mag_core::types::api::{Class, Sex};

    fn test_character() -> BotCharacter {
        BotCharacter {
            id: 1,
            name: "loadtesta".into(),
            class: Class::Templar,
            sex: Sex::Male,
        }
    }

    #[test]
    fn client_state_initial_values() {
        let s = ClientState::new(test_character());
        assert_eq!(s.client_ticker, 0);
        assert!(s.self_x.is_none());
        assert!(s.self_y.is_none());
        assert!(s.ping_times.is_empty());
        assert_eq!(s.profile.class(), Class::Templar);
        assert!(s.world.self_pos().is_none());
    }

    #[test]
    fn ramp_delay_distributes_evenly() {
        // First client should start immediately.
        // With num_clients=5 and ramp_up_secs=10.0:
        //   slot = 10.0 / 4 = 2.5s
        //   index 0 -> 0.0s, index 4 -> 10.0s
        let ramp_up_secs = 10.0f64;
        let num_clients = 5usize;
        let delay_for = |i: usize| {
            if num_clients <= 1 {
                0.0
            } else {
                let slot = ramp_up_secs / (num_clients - 1).max(1) as f64;
                slot * i as f64
            }
        };
        assert!((delay_for(0) - 0.0).abs() < 1e-9);
        assert!((delay_for(4) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn client_state_dispersion_starts_undone() {
        let s = ClientState::new(test_character());
        assert!(!s.dispersion_done);
    }

    #[test]
    fn set_origin_updates_position_and_world_view() {
        let metrics = Metrics::new();
        let mut s = ClientState::new(test_character());
        // Wire encoding: SetOrigin opcode followed by two little-endian i16s.
        let mut bytes = vec![mag_core::server_commands::ServerCommandType::SetOrigin as u8];
        bytes.extend_from_slice(&500i16.to_le_bytes());
        bytes.extend_from_slice(&600i16.to_le_bytes());
        process_command(0, &bytes, &mut s, &metrics);
        assert_eq!(s.self_x, Some(500 + mag_core::constants::TILEX as i16 / 2));
        assert_eq!(s.self_y, Some(600 + mag_core::constants::TILEY as i16 / 2));
        assert_eq!(
            s.world.self_pos(),
            Some((s.self_x.unwrap(), s.self_y.unwrap()))
        );
    }

    #[tokio::test]
    async fn phased_interval_handles_zero_period() {
        let mut rng = StdRng::seed_from_u64(9);
        let t = phased_interval(0, &mut rng);
        assert_eq!(t.period(), Duration::from_millis(1));
    }

    #[test]
    fn random_dispersion_target_within_bounds() {
        let mut rng = StdRng::seed_from_u64(42);
        for _ in 0..1000 {
            let (x, y) = random_dispersion_target(&mut rng);
            assert!((DISPERSION_MARGIN..SERVER_MAPX - DISPERSION_MARGIN).contains(&x));
            assert!((DISPERSION_MARGIN..SERVER_MAPY - DISPERSION_MARGIN).contains(&y));
        }
    }
}
