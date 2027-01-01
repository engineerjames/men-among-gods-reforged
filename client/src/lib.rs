//! Shared library crate for the Men Among Gods client.
//!
//! Re-exports all modules so that both the main client binary and auxiliary

pub mod account_api;
pub mod automation;
pub mod cert_trust;
pub mod constants;
pub mod dpi_scaling;
pub mod filepaths;
pub mod font_cache;
pub mod frame_target;
pub mod game_map;
pub mod gfx_cache;
pub mod hosts;
pub mod journal;
pub mod legacy_engine;
pub mod motd_feed;
pub mod network;
pub mod platform;
pub mod player_state;
pub mod preferences;
pub mod quests;
pub mod scenes;
pub mod server_status;
pub mod sfx_cache;
pub mod state;
pub mod steam;
pub mod system_info;
pub mod types;
pub mod ui;
pub mod ui_viewport;
