mod area;
mod aura;
mod capacity_monitor;
mod dialogue;
mod driver;
mod effect;
mod game_state;
mod god;

#[cfg(test)]
mod test_helpers;

#[macro_use]
pub mod helpers;
mod lab9;
mod live_status;
mod network_manager;
mod npc_speech;
mod outbox;
mod path_finding;
mod player;
mod player_logging;
mod points;
mod populate;
mod quest_completion;
mod server;
mod shutdown;
mod state;
mod talk;
mod tls;

use core::logout_reasons::LogoutReason;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::game_state::GameState;

fn main() -> Result<(), String> {
    dialogue::validate()?;
    driver::special::validate_zoetje_dialogue()?;
    let _: Vec<String> = env::args().collect();

    let log_dir = env::var_os("MAG_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("logs"));
    fs::create_dir_all(&log_dir).map_err(|error| {
        format!(
            "Failed to create server log directory '{}': {}",
            log_dir.display(),
            error
        )
    })?;
    player_logging::initialize(&log_dir).map_err(|error| {
        format!(
            "Failed to initialize player log directory '{}': {}",
            log_dir.display(),
            error
        )
    })?;
    let log_path = log_dir.join("server.log");
    let perf_log_path = log_dir.join("server_perf.log");
    let log_path = log_path.to_string_lossy();
    let perf_log_path = perf_log_path.to_string_lossy();

    core::initialize_rotating_logger(
        log::LevelFilter::Info,
        Some(log_path.as_ref()),
        Some(perf_log_path.as_ref()),
    )
    .unwrap_or_else(|e| {
        eprintln!("Failed to initialize logger: {}. Exiting.", e);
        process::exit(1);
    });

    log::info!(
        "Starting Men Among Gods: Reforged Server v{}",
        env!("CARGO_PKG_VERSION")
    );
    log::info!("Process PID: {}", process::id());

    let quit_flag = Arc::new(AtomicBool::new(false));
    let quit_flag_clone = quit_flag.clone();

    let handler_result = ctrlc::set_handler(move || {
        if !quit_flag_clone.load(Ordering::SeqCst) {
            log::info!("Shutdown signal received. Shutdown initiated...");
        } else {
            log::info!("Shutdown already in progress.");
        }
        quit_flag_clone.store(true, Ordering::SeqCst);
    });

    if let Err(e) = handler_result {
        log::error!("Error setting Ctrl-C handler: {}. Exiting.", e);
        process::exit(1);
    }

    let god_password = match env::var("MAG_GOD_PASSWORD") {
        Ok(v) if !v.is_empty() => v,
        _ => {
            log::error!("Environment variable MAG_GOD_PASSWORD is not set or is empty. Exiting.");
            process::exit(1);
        }
    };

    let mut gs = GameState::initialize().unwrap_or_else(|e| {
        log::error!("Failed to initialize game state: {}. Exiting.", e);
        process::exit(1);
    });

    if let Err(e) = dialogue::validate_world(&gs.character_templates, &gs.item_templates) {
        log::error!("{e}. Exiting.");
        process::exit(1);
    }
    match npc_speech::validate_world(&gs.character_templates) {
        Ok(warnings) => {
            for warning in warnings {
                log::warn!("npc_speech.yaml: {warning}");
            }
        }
        Err(e) => {
            log::error!("{e}. Exiting.");
            process::exit(1);
        }
    }

    if env::var("MAG_PLAYTEST")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        gs.playtest_mode = true;
        log::info!("Playtest mode enabled (MAG_PLAYTEST is set).");
    }

    gs.god_password = god_password;
    log::info!("God password loaded from MAG_GOD_PASSWORD.");

    if gs.globals.is_dirty() {
        log::warn!("************************************************************");
        log::warn!("Valkey game state was not closed cleanly last time.");
        log::warn!("Continuing startup; recent gameplay may be missing or partially persisted.");
        log::warn!("Consider exporting a recovery snapshot before making manual repairs.");
        log::warn!("************************************************************");
    }

    let mut server = server::Server::new();

    server.initialize(&mut gs).unwrap_or_else(|e| {
        log::error!("Failed to initialize server: {}. Exiting.", e);
        process::exit(1);
    });

    log::info!("Entering main game loop...");

    let mut restart = false;
    while !quit_flag.load(Ordering::SeqCst) {
        server.drain_template_reloads();
        server.drain_text_reloads();
        server.drain_map_patches(&mut gs.map, &mut gs.globals);
        server.drain_item_patches(&mut gs.items, &mut gs.globals);
        server.drain_character_patches(&mut gs.characters, &mut gs.globals);
        server.drain_ban_actions(&mut gs);
        server.drain_world_actions(&mut gs);
        if let Some(requested_restart) = shutdown::tick(&mut gs) {
            restart = requested_restart;
            log::info!(
                "Scheduled {} countdown expired.",
                if restart { "restart" } else { "shutdown" }
            );
            break;
        }
        core::measure!(server.tick(&mut gs));
    }

    log::info!("Shutdown signal received, exiting main loop...");
    let mut logout_entries: Vec<(usize, usize)> = Vec::new();
    for player_idx in 1..gs.players.len() {
        logout_entries.push((gs.players[player_idx].usnr, player_idx));
    }
    for (usnr, n) in &logout_entries {
        player::connection::plr_logout(&mut gs, *usnr, *n, LogoutReason::Shutdown);
    }

    log::info!("Enqueueing full save of all game data before shutdown...");
    server.enqueue_full_save(&gs.map, &gs.items, &gs.characters, &gs.effects, &gs.globals);

    server.shutdown_background_saver();

    gs.shutdown();

    log::info!("Server shutdown complete.");

    if restart {
        // `process::exit` skips destructors; the saver is already shut down above.
        log::info!(
            "Exiting with code {} to request a restart.",
            core::world_action_store::RESTART_EXIT_CODE
        );
        log::logger().flush();
        process::exit(core::world_action_store::RESTART_EXIT_CODE);
    }

    Ok(())
}
