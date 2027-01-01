//! The main in-game scene — owns the gameplay HUD, world rendering, input
//! handling, and network event loop.
//!
//! The bulk of the logic is split across submodules for maintainability:
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`profile`] | Load/save per-character preference profiles |
//! | [`world_render`] | Isometric tile/sprite/shadow/effect drawing |
//! | [`net_events`] | Per-frame network tick processing and auto-look |
//! | [`perf_profiler`] | Wall-clock profiler for rendering functions (activated from escape menu) |

mod controller_input;
mod game_math;
mod lighting;
mod net_events;
mod perf_profiler;
mod profile;
mod tick_scheduler;
mod weather;
mod world_input;
mod world_interpolation;
mod world_render;

use mag_core::traits::class_from_kindred;
use perf_profiler::{PerfLabel, PerfProfiler};
use tick_scheduler::{MAX_TICKS_PER_FRAME, TickScheduler};
use world_interpolation::WorldInterpolator;

use std::collections::{HashSet, VecDeque};
use std::io::Write;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::write::GzEncoder;
use sdl2::{event::Event, keyboard::Keycode, pixels::Color, render::Canvas, video::Window};

use mag_core::{
    client_commands::ClientCommand,
    constants::{MF_INDOORS, TILEX, TILEY},
    ranks, skills,
    skills::{
        SK_BLAST, SK_CONTAGION, SK_CURSE, SK_ICE_STUN, SK_INNER_STRENGTH, SK_LAVA_BLAST, SK_STUN,
        SK_THUNDEROUS_FURY, SK_WARCRY, SkillIndex,
    },
    types::api::{MAX_SYSTEM_INFO_BYTES, NetworkTestSummary},
};

use crate::ui::keybindings::{KeyBindings, KeybindAction};
use crate::ui::keymodifiers::KeyModifiers;
use crate::{
    account_api, cert_trust,
    constants::{
        TARGET_HEIGHT_INT, TARGET_WIDTH_INT, UI_SCALE_DEFAULT, set_ui_scale, ui_height, ui_scale,
        ui_width, world_to_ui_point,
    },
    gfx_cache::GraphicsCache,
    network::NetworkRuntime,
    player_state::{CompletionSnapshot, PlayerState},
    preferences::{self, CharacterIdentity},
    quests::QuestLog,
    scenes::scene::{Scene, SceneType},
    state::{AppState, apply_global_settings_action},
    system_info::{self, DiagCapture},
    types::mouse::{
        ExtraMouseButton, FIRST_HIGH_RAW_BUTTON_INDEX, LAST_HIGH_RAW_BUTTON_INDEX, MouseModifier,
    },
    ui::{
        self, RenderContext,
        forms::cert_dialog::CertDialog,
        hud::announcement_window::AnnouncementWindow,
        hud::button_bar::HudButtonBar,
        hud::chat_box::ChatBox,
        hud::compass::Compass,
        hud::helper_window::{HELPER_WINDOW_W, HelperWindow},
        hud::inventory_panel::InventoryPanel,
        hud::journal_panel::{JOURNAL_PANEL_H, JOURNAL_PANEL_W, JournalPanel},
        hud::look_panel::LookPanel,
        hud::minimap_widget::MinimapWidget,
        hud::mode_button::ModeButton,
        hud::settings_panel::{SETTINGS_PANEL_H, SettingsPanel, SettingsPanelData},
        hud::shop_panel::ShopPanel,
        hud::skill_bar::{SkillBar, TOP_CELL_POSITIONS},
        hud::skill_picker_popup::SkillPickerPopup,
        hud::skills_panel::SkillsPanel,
        hud::talent_panel::{TALENT_PANEL_H, TALENT_PANEL_W, TalentPanel},
        hud::weapon_armor_panel::WeaponArmorPanel,
        style::{Background, Border, Padding},
        visuals::rank_progress_line::RankProgressLine,
        visuals::rank_sigil::RankSigil,
        visuals::spell_effect_icons::SpellEffectIcons,
        visuals::vitality_bars::VitalityChevrons,
        widget::{Bounds, HudPanel, UiEvent, Widget, WidgetAction},
        widgets::button::RectButton,
        widgets::on_screen_keyboard::OnScreenKeyboard,
    },
};

// ---------------------------------------------------------------------------
// Layout / tuning constants (all pub(super) so submodules can import them)
// ---------------------------------------------------------------------------

// ---- Right-side HUD button fade ---- //

/// Seconds to fade in from invisible to fully opaque.
const HUD_FADE_IN_SECS: f32 = 0.5;
/// Seconds of idle (mouse outside the right zone) before fade-out begins.
const HUD_FADE_OUT_DELAY_SECS: f32 = 3.0;
/// Seconds to fade out from fully opaque to invisible.
const HUD_FADE_OUT_SECS: f32 = 1.0;
/// Width of the right-side zone (in UI pixels) that keeps HUD buttons visible.
const HUD_FADE_ZONE_WIDTH: i32 = 150;

pub(super) const QSIZE: u32 = 8;
/// Duration of a diagnostics network-test run.
const NETWORK_TEST_DURATION_SECS: u64 = 10;
/// Tick cadence used by the diagnostics network-test profile.
const NETWORK_TEST_SAMPLE_INTERVAL_MS: u64 = 50;
/// Per-request timeout for diagnostics network-test probes and summary upload.
const NETWORK_TEST_REQUEST_TIMEOUT_MS: u64 = 750;
/// Fixed client command packet size on the gameplay TCP protocol.
const NETWORK_TEST_CLIENT_PAYLOAD_BYTES: usize = 16;
/// Representative server tick payload sizes cycled during the test.
const NETWORK_TEST_SERVER_PAYLOAD_BYTES: [u16; 4] = [2, 18, 31, 50];
/// Maximum raw client-log bytes retained for one diagnostics upload.
const MAX_CLIENT_LOG_UPLOAD_BYTES: usize = 8 * 1024 * 1024;
/// Maximum base64-encoded compressed payload accepted by the diagnostics API.
const MAX_CLIENT_LOG_UPLOAD_B64_BYTES: usize = 12 * 1024 * 1024;
/// Maximum base64-encoded screenshot accepted by the diagnostics API.
const MAX_SCREENSHOT_UPLOAD_B64_BYTES: usize = 12 * 1024 * 1024;
/// Amount removed from the oldest side of the log when shrinking an upload.
const CLIENT_LOG_UPLOAD_SHRINK_STEP_BYTES: usize = 256 * 1024;

/// Final computed diagnostics network-test metrics.
#[derive(Clone, Debug)]
struct NetworkTestMetrics {
    duration_ms: u32,
    total_samples: u32,
    failed_samples: u32,
    min_rtt_ms: Option<u32>,
    avg_rtt_ms: Option<u32>,
    max_rtt_ms: Option<u32>,
    jitter_ms: Option<u32>,
    quality_rating: String,
}

/// Completion message sent from network-test worker thread to `GameScene`.
#[derive(Debug)]
struct NetworkTestRunResult {
    run_id: String,
    metrics: NetworkTestMetrics,
    summary_submit_error: Option<String>,
    cancelled: bool,
}

/// Computes a jitter estimate from sequential RTT samples.
///
/// # Arguments
///
/// * `samples` - Successful probe RTT values in milliseconds.
///
/// # Returns
///
/// * `Some(jitter_ms)` when at least 2 samples are present.
/// * `None` when jitter cannot be computed.
fn estimate_jitter_ms(samples: &[u32]) -> Option<u32> {
    if samples.len() < 2 {
        return None;
    }

    let mut sum_abs_delta: u64 = 0;
    for pair in samples.windows(2) {
        let a = i64::from(pair[0]);
        let b = i64::from(pair[1]);
        sum_abs_delta += (b - a).unsigned_abs();
    }
    let steps = (samples.len() - 1) as u64;
    Some((sum_abs_delta / steps).min(u64::from(u32::MAX)) as u32)
}

/// Classifies network quality from latency and failure-rate metrics.
///
/// # Arguments
///
/// * `avg_rtt_ms` - Mean successful RTT value.
/// * `failed_samples` - Number of failed probes.
/// * `total_samples` - Number of attempted probes.
///
/// # Returns
///
/// * String quality rating (`Good`, `Fair`, `Poor`).
fn classify_network_quality(
    avg_rtt_ms: Option<u32>,
    failed_samples: u32,
    total_samples: u32,
) -> String {
    if total_samples == 0 {
        return "Poor".to_owned();
    }

    let failure_ratio = failed_samples as f32 / total_samples as f32;
    if failure_ratio > 0.20 {
        return "Poor".to_owned();
    }

    match avg_rtt_ms.unwrap_or(u32::MAX) {
        0..=120 => {
            if failure_ratio > 0.05 {
                "Fair".to_owned()
            } else {
                "Good".to_owned()
            }
        }
        121..=250 => "Fair".to_owned(),
        _ => "Poor".to_owned(),
    }
}

/// Formats an optional millisecond value for player-facing logs.
///
/// # Arguments
///
/// * `value` - Optional millisecond value.
///
/// # Returns
///
/// * Value formatted as `<n>ms` or `N/A`.
fn format_optional_ms(value: Option<u32>) -> String {
    value
        .map(|v| format!("{}ms", v))
        .unwrap_or_else(|| "N/A".to_owned())
}

/// Returns the base64 output length for `byte_len` input bytes.
fn base64_encoded_len(byte_len: usize) -> usize {
    byte_len.div_ceil(3) * 4
}

/// Returns a newest-log slice aligned to a line boundary when truncation occurs.
///
/// # Arguments
///
/// * `log_bytes` - Full log-file contents read from disk.
/// * `retained_bytes` - Target number of newest bytes to retain.
///
/// # Returns
///
/// * `(slice, slice_len)` where `slice` starts on a log-line boundary when possible.
fn newest_log_slice_for_upload(log_bytes: &[u8], retained_bytes: usize) -> (&[u8], usize) {
    let start = log_bytes.len().saturating_sub(retained_bytes);
    if start == 0 || log_bytes[start - 1] == b'\n' {
        return (&log_bytes[start..], log_bytes.len() - start);
    }

    let tail = &log_bytes[start..];
    if let Some(offset) = tail.iter().position(|byte| *byte == b'\n') {
        let aligned_start = (start + offset + 1).min(log_bytes.len());
        (&log_bytes[aligned_start..], log_bytes.len() - aligned_start)
    } else {
        (&log_bytes[start..], log_bytes.len() - start)
    }
}

/// Reads the active client log and the newest retained rotated files in
/// chronological order, bounded to the diagnostics upload window.
///
/// # Arguments
///
/// * `log_path` - Path to the active client log.
///
/// # Returns
///
/// * The newest bounded log history, or an error if the active log cannot be
///   read.
fn read_client_log_history(log_path: &std::path::Path) -> Result<Vec<u8>, String> {
    let active = std::fs::read(log_path)
        .map_err(|error| format!("failed to read active log {}: {error}", log_path.display()))?;
    let mut remaining = MAX_CLIENT_LOG_UPLOAD_BYTES;
    let mut chunks = VecDeque::new();

    // Keeps only whole lines so the oldest uploaded line still has its timestamp.
    // Once a file is cut, older files are skipped to avoid a gap in the history.
    let append_newest_chunk =
        |bytes: Vec<u8>, remaining: &mut usize, chunks: &mut VecDeque<Vec<u8>>| {
            if *remaining == 0 {
                return;
            }
            let (slice, len) = newest_log_slice_for_upload(&bytes, *remaining);
            *remaining = if len < bytes.len() {
                0
            } else {
                *remaining - len
            };
            chunks.push_front(slice.to_vec());
        };

    append_newest_chunk(active, &mut remaining, &mut chunks);
    for index in 0..mag_core::ROTATING_LOG_BACKUPS {
        if remaining == 0 {
            break;
        }
        let rotated_path = std::path::PathBuf::from(format!("{}.{}", log_path.display(), index));
        if let Ok(bytes) = std::fs::read(rotated_path) {
            append_newest_chunk(bytes, &mut remaining, &mut chunks);
        }
    }

    let mut history = Vec::new();
    for chunk in chunks {
        if !history.is_empty() && history.last() != Some(&b'\n') {
            history.push(b'\n');
        }
        history.extend_from_slice(&chunk);
    }
    Ok(history)
}

/// Compresses the newest slice of the client log so it fits the diagnostics API.
///
/// # Arguments
///
/// * `log_bytes` - Full log-file contents read from disk.
///
/// # Returns
///
/// * `Ok((compressed_bytes, retained_plaintext_bytes))` when the upload payload fits.
/// * `Err(String)` when compression fails or no fitting slice can be produced.
fn compress_log_for_upload(log_bytes: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if log_bytes.is_empty() {
        return Err("log file is empty".to_owned());
    }

    let mut retained_bytes = log_bytes.len().min(MAX_CLIENT_LOG_UPLOAD_BYTES);
    while retained_bytes > 0 {
        let (slice, actual_retained_bytes) = newest_log_slice_for_upload(log_bytes, retained_bytes);

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(slice)
            .map_err(|err| format!("compression error: {err}"))?;
        let compressed = encoder
            .finish()
            .map_err(|err| format!("compression error: {err}"))?;

        if base64_encoded_len(compressed.len()) <= MAX_CLIENT_LOG_UPLOAD_B64_BYTES {
            return Ok((compressed, actual_retained_bytes));
        }

        if retained_bytes <= CLIENT_LOG_UPLOAD_SHRINK_STEP_BYTES {
            break;
        }
        retained_bytes -= CLIENT_LOG_UPLOAD_SHRINK_STEP_BYTES;
    }

    Err("log file is too large to upload after compression".to_owned())
}

/// Reads, compresses, and uploads the client log plus an optional screenshot
/// and system report.
///
/// Runs on a worker thread. Screenshot and the SDL report section are
/// best-effort: if the main loop does not deliver them in time, the log is
/// sent with only the OS part of the system report.
///
/// # Arguments
///
/// * `base_url` - API base URL.
/// * `diag_token` - Diagnostics token issued with the game login ticket.
/// * `character_id` - Character the upload is attributed to.
/// * `capture_rx` - Receives the next rendered frame and SDL report section.
///
/// # Returns
///
/// * `Ok(message)` with a player-facing success message.
/// * `Err(message)` describing why the upload failed.
fn upload_client_diagnostics(
    base_url: &str,
    diag_token: &str,
    character_id: u64,
    capture_rx: &Receiver<DiagCapture>,
) -> Result<String, String> {
    let log_path = preferences::log_file_path();
    let log_bytes = read_client_log_history(&log_path).map_err(|err| {
        log::warn!("Diagnostics upload failed reading log history: {err}");
        format!("could not read log file {}", log_path.display())
    })?;
    let (compressed, retained_log_bytes) = compress_log_for_upload(&log_bytes)?;
    if retained_log_bytes < log_bytes.len() {
        log::info!(
            "Diagnostics upload trimming client log from {} to {} bytes",
            log_bytes.len(),
            retained_log_bytes
        );
    }

    let capture = capture_rx.recv_timeout(Duration::from_secs(2)).ok();
    let (screenshot, sdl_report) = match capture {
        Some(c) => (c.screenshot_png, Some(c.sdl_report)),
        None => (None, None),
    };
    let report = system_info::build_report(sdl_report.as_deref());
    let local_report = preferences::log_file_path().with_file_name("diag_system_info.txt");
    if let Err(err) = std::fs::write(&local_report, &report) {
        log::warn!("Diagnostics system report local copy failed: {err}");
    }
    let report = Some(report).filter(|r| {
        let fits = r.len() <= MAX_SYSTEM_INFO_BYTES;
        if !fits {
            log::warn!(
                "Diagnostics system report omitted: {} bytes exceeds upload limit",
                r.len()
            );
        }
        fits
    });
    let screenshot = screenshot.filter(|png| {
        let fits = base64_encoded_len(png.len()) <= MAX_SCREENSHOT_UPLOAD_B64_BYTES;
        if !fits {
            log::warn!(
                "Diagnostics screenshot omitted: {} bytes exceeds upload limit",
                png.len()
            );
        }
        fits
    });

    let saved_file = account_api::upload_client_log(
        base_url,
        diag_token,
        character_id,
        &compressed,
        screenshot.as_deref(),
        report.as_deref(),
    )?;

    let mut message = format!("Diagnostics uploaded: {saved_file}");
    if screenshot.is_some() {
        message.push_str(" + screenshot");
    }
    if report.is_some() {
        message.push_str(" + system info");
    }
    if retained_log_bytes < log_bytes.len() {
        message.push_str(&format!(" (latest {retained_log_bytes} bytes)"));
    }
    Ok(message)
}

/// Builds the fixed-width probe payload used to approximate one gameplay client command.
///
/// # Arguments
///
/// * `sample_index` - Zero-based diagnostics sample index.
///
/// # Returns
///
/// * A deterministic 16-byte payload.
fn build_network_test_client_payload(sample_index: u32) -> [u8; NETWORK_TEST_CLIENT_PAYLOAD_BYTES] {
    let mut payload = [0_u8; NETWORK_TEST_CLIENT_PAYLOAD_BYTES];
    payload[0] = mag_core::client_commands::ClientCommandType::Ping as u8;
    payload[1..5].copy_from_slice(&sample_index.to_le_bytes());
    payload[5..9].copy_from_slice(&sample_index.wrapping_mul(50).to_le_bytes());
    payload[9..13].copy_from_slice(&(sample_index ^ 0x5a5a_1234).to_le_bytes());
    payload[13] = 0x11;
    payload[14] = 0x22;
    payload[15] = 0x33;
    payload
}

/// Returns the representative server payload size for one diagnostics sample.
///
/// # Arguments
///
/// * `sample_index` - Zero-based diagnostics sample index.
///
/// # Returns
///
/// * One of the configured representative tick payload sizes.
fn network_test_server_payload_bytes(sample_index: u32) -> u16 {
    NETWORK_TEST_SERVER_PAYLOAD_BYTES
        [sample_index as usize % NETWORK_TEST_SERVER_PAYLOAD_BYTES.len()]
}

// ---- Layout constants (ported from engine.c / layout.rs) ---- //

/// Width in pixels of one ground diamond.
pub(super) const FLOOR_TILE_WIDTH: i32 = 32;

/// Height in pixels of one ground diamond.
pub(super) const FLOOR_TILE_HEIGHT: i32 = 16;

/// Optional X nudge applied after centering (positive = right).
pub(super) const MAP_X_TWEAK: i32 = 0;

/// Optional Y nudge applied after centering (positive = down).
pub(super) const MAP_Y_TWEAK: i32 = 0;

/// X origin offset that places tile (TILEX/2, TILEY/2) at the horizontal
/// center of the logical viewport.
pub(super) const MAP_ORIGIN_X: i32 = (crate::constants::TARGET_WIDTH_INT as i32) / 2
    - ((TILEX / 2) as i32 * (FLOOR_TILE_WIDTH / 2)
        + (TILEY / 2) as i32 * (FLOOR_TILE_WIDTH / 2)
        + FLOOR_TILE_WIDTH)
    + MAP_X_TWEAK;

/// Y origin offset that places tile (TILEX/2, TILEY/2) at the vertical
/// center of the logical viewport.
pub(super) const MAP_ORIGIN_Y: i32 = (crate::constants::TARGET_HEIGHT_INT as i32) / 2
    - (FLOOR_TILE_HEIGHT / 2)
    - ((TILEX / 2) as i32 * (FLOOR_TILE_WIDTH / 4) - (TILEY / 2) as i32 * (FLOOR_TILE_WIDTH / 4))
    + MAP_Y_TWEAK;

const CHATBOX_W: u32 = 300;
const CHATBOX_H: u32 = 192 + crate::ui::widgets::title_bar::TITLE_BAR_H as u32;

// ---- HUD button bar layout ---- //

/// Legacy arc radius, still used for panel vertical positioning.
const HUD_ARC_RADIUS: u32 = 60;
/// Radius of each individual HUD button.
pub(super) const HUD_BUTTON_RADIUS: u32 = 16;
/// Vertical spacing between adjacent HUD button centers.
pub(super) const HUD_BTN_SPACING: u32 = 40;

// ---- Skill bar ---- //
/// Width of each togglable HUD panel.
pub(super) const HUD_PANEL_W: u32 = 300;
/// Wider width for the skills panel (extra room for base values).
pub(super) const SKILLS_PANEL_W: u32 = 340;
/// Taller height for the skills panel (extra room for column headers).
pub(super) const SKILLS_PANEL_H: u32 = 264;
/// Height of each togglable HUD panel.
const HUD_PANEL_H: u32 = 250;
/// Wider width for the inventory panel (two grids + scrollbar + gap).
pub(super) const INV_PANEL_W: u32 = 190;
/// Taller height for the inventory panel.
pub(super) const INV_PANEL_H: u32 = 280;
/// Semi-transparent background color shared by all HUD panels.
const HUD_PANEL_BG: Color = Color::RGBA(10, 10, 30, 180);

// ---- Mode button (lower-right) ---- //

/// Radius of the circular speed-mode button.
const MODE_BTN_RADIUS: u32 = 18;

// ---- Helper window ---- //

/// Size (width and height) of the small `?` button next to the skill bar.
const HELPER_TOGGLE_BTN_SIZE: u32 = 20;

// ---- Look panel ---- //

/// Width of the look panel.
const LOOK_PANEL_W: u32 = 130;
/// Height of the look panel.
const LOOK_PANEL_H: u32 = 260;

// ---- Shop panel (centered on screen) ---- //

/// Width of the shop panel.
const SHOP_PANEL_W: u32 = crate::ui::hud::shop_panel::SHOP_PANEL_W;
/// Height of the shop panel.
const SHOP_PANEL_H: u32 = crate::ui::hud::shop_panel::SHOP_PANEL_H;

/// Dynamic UI-space layout anchors computed for a given `(ui_w, ui_h)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct UiAnchors {
    pub ui_w: u32,
    pub ui_h: u32,
    pub hud_center_x: i32,
    pub panel_bottom: i32,
    pub chatbox_x: i32,
    pub chatbox_y: i32,
    pub hud_btn_cx: i32,
    pub hud_btn_bottom_cy: i32,
    pub mode_btn_cx: i32,
    pub mode_btn_cy: i32,
    pub compass_cx: i32,
    pub compass_cy: i32,
    pub helper_window_x: i32,
    pub helper_window_y: i32,
    pub helper_toggle_btn_x: i32,
    pub helper_toggle_btn_y: i32,
    pub look_panel_x: i32,
    pub look_panel_y: i32,
    pub shop_panel_x: i32,
    pub shop_panel_y: i32,
    pub journal_panel_x: i32,
    pub journal_panel_y: i32,
    pub weapon_armor_x: i32,
    pub weapon_armor_y: i32,
    pub vitality_x: i32,
    pub vitality_y: i32,
    pub rank_line_x: i32,
    pub rank_line_y: i32,
    pub skill_bar_x: i32,
    pub skill_bar_y: i32,
    pub positive_icons_x: i32,
}

impl UiAnchors {
    /// Computes all anchored HUD coordinates for the given UI logical dimensions.
    pub(super) const fn for_size(ui_w: u32, ui_h: u32) -> Self {
        let w = ui_w as i32;
        let h = ui_h as i32;
        let hud_center_x = w / 2;
        let panel_bottom = h - HUD_ARC_RADIUS as i32 - HUD_BUTTON_RADIUS as i32 - 20;
        let chatbox_x = w - CHATBOX_W as i32 - 4;
        let chatbox_y = 4;
        let mode_btn_cx = w - 30;
        let mode_btn_cy = h - 30;
        let hud_btn_cx = w - 30;
        let hud_btn_bottom_cy =
            mode_btn_cy - MODE_BTN_RADIUS as i32 - HUD_BUTTON_RADIUS as i32 - 10;
        let compass_cx = mode_btn_cx - MODE_BTN_RADIUS as i32 - 28;
        let compass_cy = mode_btn_cy;
        let helper_window_x = hud_btn_cx - HUD_BUTTON_RADIUS as i32 - 8 - HELPER_WINDOW_W as i32;
        let helper_window_y = chatbox_y + CHATBOX_H as i32;
        let skill_bar_x = (w - SkillBar::width() as i32) / 2;
        let skill_bar_y = h - SkillBar::height() as i32;
        let helper_toggle_btn_x = (w + SkillBar::width() as i32) / 2 - 10;
        let helper_toggle_btn_y = h - 21;
        let look_panel_x = 4;
        let look_panel_y = (h - LOOK_PANEL_H as i32) / 4;
        let shop_panel_x = (w - SHOP_PANEL_W as i32) / 2;
        let shop_panel_y = (h - SHOP_PANEL_H as i32) / 2;
        let journal_panel_x = (w - JOURNAL_PANEL_W as i32) / 2;
        let journal_panel_y = (h - JOURNAL_PANEL_H as i32) / 2;
        let weapon_armor_x = skill_bar_x + 362;
        let weapon_armor_y = h - 33;
        let vitality_x = hud_center_x;
        let vitality_y = h - 42;
        let rank_line_x = (w - 370) / 2;
        let rank_line_y = h - 40;
        let positive_icons_x = skill_bar_x + TOP_CELL_POSITIONS[0].0;
        Self {
            ui_w,
            ui_h,
            hud_center_x,
            panel_bottom,
            chatbox_x,
            chatbox_y,
            hud_btn_cx,
            hud_btn_bottom_cy,
            mode_btn_cx,
            mode_btn_cy,
            compass_cx,
            compass_cy,
            helper_window_x,
            helper_window_y,
            helper_toggle_btn_x,
            helper_toggle_btn_y,
            look_panel_x,
            look_panel_y,
            shop_panel_x,
            shop_panel_y,
            journal_panel_x,
            journal_panel_y,
            weapon_armor_x,
            weapon_armor_y,
            vitality_x,
            vitality_y,
            rank_line_x,
            rank_line_y,
            skill_bar_x,
            skill_bar_y,
            positive_icons_x,
        }
    }

    /// Computes all anchored HUD coordinates for the currently active UI scale.
    pub(super) fn current() -> Self {
        Self::for_size(ui_width(), ui_height())
    }
}

/// Maps any mouse coordinates embedded in a [`UiEvent`] from `960 × 540`
/// logical world space into the active UI coordinate space.
fn scale_ui_event(event: UiEvent) -> UiEvent {
    match event {
        UiEvent::MouseMove { x, y } => {
            let (ux, uy) = world_to_ui_point(x, y);
            UiEvent::MouseMove { x: ux, y: uy }
        }
        UiEvent::MouseDown {
            x,
            y,
            button,
            modifiers,
        } => {
            let (ux, uy) = world_to_ui_point(x, y);
            UiEvent::MouseDown {
                x: ux,
                y: uy,
                button,
                modifiers,
            }
        }
        UiEvent::MouseClick {
            x,
            y,
            button,
            modifiers,
        } => {
            let (ux, uy) = world_to_ui_point(x, y);
            UiEvent::MouseClick {
                x: ux,
                y: uy,
                button,
                modifiers,
            }
        }
        UiEvent::MouseWheel { x, y, delta } => {
            let (ux, uy) = world_to_ui_point(x, y);
            UiEvent::MouseWheel {
                x: ux,
                y: uy,
                delta,
            }
        }
        other => other,
    }
}
/// Maximum character count for one helper-text line.
const HELPER_TEXT_MAX_CHARS: u32 = 50;
/// Minimum margin (in logical pixels) between helper text and the screen
/// edges. The tooltip is repositioned to honour this margin.
const HELPER_TEXT_SCREEN_MARGIN: i32 = 4;
/// Horizontal gap between the cursor and the helper-text block when drawn to
/// the right of (or flipped to the left of) the cursor.
const HELPER_TEXT_CURSOR_GAP_X: i32 = 12;
/// Vertical gap between the cursor and the helper-text block when drawn
/// below (or flipped above) the cursor.
const HELPER_TEXT_CURSOR_GAP_Y: i32 = 16;
/// Vertical gap used when the helper text is flipped to sit above the cursor.
const HELPER_TEXT_CURSOR_FLIP_GAP_Y: i32 = 4;

/// Skill pairs where a talent replaces a base skill with an upgraded version.
const REPLACEMENT_SKILL_PAIRS: [(usize, usize); 5] = [
    (SK_BLAST, SK_LAVA_BLAST),
    (SK_CURSE, SK_CONTAGION),
    (SK_STUN, SK_ICE_STUN),
    (SK_WARCRY, SK_THUNDEROUS_FURY),
    (SK_WARCRY, SK_INNER_STRENGTH),
];

/// Rewrite saved keybinds for talent-replaced skills to match what is learned.
///
/// # Arguments
///
/// * `primary` - Primary skill-bar keybinds to normalize.
/// * `secondary` - Secondary skill-bar keybinds to normalize.
/// * `skills` - Latest skill rows received from the server.
///
/// # Returns
///
/// * `true` if any saved keybind was changed.
fn normalize_replacement_skill_keybind_arrays(
    primary: &mut [Option<usize>],
    secondary: &mut [Option<usize>],
    skills: &[[u16; SkillIndex::MaxIndex as usize]],
) -> bool {
    let mut changed = false;

    for (base, replacement) in REPLACEMENT_SKILL_PAIRS {
        let base_learned = skills[base][SkillIndex::BaseValue as usize] > 0;
        let replacement_learned = skills[replacement][SkillIndex::BaseValue as usize] > 0;
        let rewrite = match (base_learned, replacement_learned) {
            (false, true) => Some((base, replacement)),
            (true, false) => Some((replacement, base)),
            _ => None,
        };

        let Some((from, to)) = rewrite else {
            continue;
        };

        for slot in primary.iter_mut().chain(secondary.iter_mut()) {
            if *slot == Some(from) {
                *slot = Some(to);
                changed = true;
            }
        }
    }

    changed
}

/// Computes the on-screen origin for a helper-text block of the given pixel
/// size, given the cursor position and the logical screen dimensions.
///
/// Defaults to placing the text below and to the right of the cursor. Flips
/// horizontally (text to the left of the cursor) when the default placement
/// would overflow the right edge, and vertically (above the cursor) when it
/// would overflow the bottom edge. Finally clamps both axes into the
/// `[margin, screen - margin - dim]` range as a safety net for tooltips
/// larger than the space on either side of the cursor.
///
/// # Arguments
///
/// * `cursor_x` - Cursor X position in logical pixels.
/// * `cursor_y` - Cursor Y position in logical pixels.
/// * `text_w`   - Width of the wrapped text block in pixels.
/// * `text_h`   - Height of the wrapped text block in pixels.
/// * `screen_w` - Logical screen width in pixels.
/// * `screen_h` - Logical screen height in pixels.
///
/// # Returns
///
/// * `(x, y)` origin in logical pixels for the top-left of the text block.
fn helper_text_origin(
    cursor_x: i32,
    cursor_y: i32,
    text_w: i32,
    text_h: i32,
    screen_w: i32,
    screen_h: i32,
) -> (i32, i32) {
    let margin = HELPER_TEXT_SCREEN_MARGIN;
    let mut x = cursor_x + HELPER_TEXT_CURSOR_GAP_X;
    let mut y = cursor_y + HELPER_TEXT_CURSOR_GAP_Y;

    if x + text_w > screen_w - margin {
        x = cursor_x - HELPER_TEXT_CURSOR_GAP_X - text_w;
    }
    if y + text_h > screen_h - margin {
        y = cursor_y - HELPER_TEXT_CURSOR_FLIP_GAP_Y - text_h;
    }

    let max_x = (screen_w - margin - text_w).max(margin);
    let max_y = (screen_h - margin - text_h).max(margin);
    x = x.clamp(margin, max_x);
    y = y.clamp(margin, max_y);

    (x, y)
}

// Minimap
pub(super) const MINIMAP_WORLD_SIZE: usize = 1024;

// ---- Rank sigil (upper-left) ---- //

/// X position of the rank sigil widget.
const RANK_SIGIL_X: i32 = 4;
/// Y position of the rank sigil widget.
const RANK_SIGIL_Y: i32 = 4;

// ---------------------------------------------------------------------------
// GameScene struct
// ---------------------------------------------------------------------------

/// The primary in-game scene.
///
/// Holds all transient gameplay state: input buffer, modifier-key flags,
/// scroll positions, pending stat raises, minimap pixel buffer, and escape
/// menu state. Created fresh each time the player enters the game world.
pub struct GameScene {
    pub(super) weapon_armor_panel: WeaponArmorPanel,
    pub(super) rank_sigil: RankSigil,
    pub(super) chat_box: ChatBox,
    pub(super) hud_buttons: HudButtonBar,
    pub(super) rank_progress_line: RankProgressLine,
    pub(super) skills_panel: SkillsPanel,
    pub(super) talent_panel: TalentPanel,
    pub(super) journal_panel: JournalPanel,
    pub(super) inventory_panel: InventoryPanel,
    pub(super) settings_panel: SettingsPanel,
    pub(super) minimap_widget: MinimapWidget,
    pub(super) mode_button: ModeButton,
    /// N/E/W/S compass (lower-right by default; draggable, position persisted).
    pub(super) compass: Compass,
    /// Control hints + "what to do next" window (closed via `(X)`, reopened via `?`).
    pub(super) helper_window: HelperWindow,
    /// Small `?` button next to the bottom skill bar to toggle [`Self::helper_window`].
    pub(super) helper_toggle_button: RectButton,
    /// Completion snapshot and total points the quest log was last built
    /// from; the log is rebuilt only when these change.
    quest_log_inputs: Option<(CompletionSnapshot, i32)>,
    pub(super) look_panel: LookPanel,
    pub(super) shop_panel: ShopPanel,
    pub(super) vitality_bars: VitalityChevrons,
    pub(super) spell_effect_icons: SpellEffectIcons,
    pub(super) skill_bar: SkillBar,
    pub(super) skill_picker: SkillPickerPopup,
    /// Lazily loaded textures for NPC danger glyphs (skull, flaming skull).
    pub(super) danger_glyph_ids: [Option<usize>; 2],
    pub(super) last_synced_log_len: usize,
    pub(super) pending_exit: Option<String>,
    pub(super) certificate_mismatch: Option<cert_trust::FingerprintMismatch>,
    /// SDL2 certificate-mismatch dialog (created on demand when a mismatch is detected).
    cert_dialog: Option<CertDialog>,
    /// Server announcement / shutdown-countdown popup, until the player closes it.
    pub(super) announcement_window: Option<AnnouncementWindow>,
    pub(super) ctrl_held: bool,
    pub(super) shift_held: bool,
    pub(super) alt_held: bool,
    /// Whether a mouse side button currently contributes Ctrl behavior.
    pub(super) mouse_ctrl_held: bool,
    /// Whether a mouse side button currently contributes Shift behavior.
    pub(super) mouse_shift_held: bool,
    /// Whether a mouse side button currently contributes Alt behavior.
    pub(super) mouse_alt_held: bool,
    /// Last polled SDL button-state bitmask for raw button indices 6 and above.
    pub(super) high_mouse_button_state: u32,
    /// Whether the controller's left bumper (LB) is held.
    pub(super) lb_held: bool,
    /// Whether the controller's right bumper (RB) is held.
    pub(super) rb_held: bool,
    /// Whether the controller's left trigger (LT) is past the press threshold.
    pub(super) lt_held: bool,
    /// Whether the controller's right trigger (RT) is past the press threshold.
    pub(super) rt_held: bool,
    pub(super) skill_scroll: usize,
    pub(super) inv_scroll: usize,
    pub(super) mouse_x: i32,
    pub(super) mouse_y: i32,
    /// Pending stat raises not yet committed to the server (indices 0-7 = attrib/HP/End/Mana,
    /// 8-107 = sorted skill positions).
    pub(super) stat_raised: [i32; 108],
    /// Points already spent on pending raises (sum of costs for each `stat_raised[n]`).
    pub(super) stat_points_used: i32,
    /// Persistent 1024×1024 world map for minimap rendering.
    /// Layout: 4 bytes per cell [R,G,B,A], cell index = `(gy + gx * 1024) * 4`.
    /// This matches the C xmap column-major storage: `xmap[map[m].y + map[m].x*1024]`.
    pub(super) minimap_xmap: Vec<u8>,
    pub(super) minimap_last_xy: Option<(u16, u16)>,
    pub(super) look_step: u32,
    pub(super) last_look_tick: u32,
    /// World-coordinate keys `(x, y)` of tombstone tiles for which a
    /// `CmdAutoloot` has already been sent this session.  Prevents
    /// re-sending the command every tick for the same grave.
    /// Cleared on scene enter (new game session / re-login).
    pub(super) autoloot_visited: HashSet<(u16, u16)>,
    /// When set, the player has right-clicked a skill and is choosing a spell-bar slot.
    /// Value is the skilltab index of the skill being assigned.
    pub(super) pending_skill_assignment: Option<usize>,
    pub(super) active_profile_character: Option<CharacterIdentity>,
    /// Wall-clock profiler for rendering functions (activated from escape menu).
    perf_profiler: PerfProfiler,
    /// Active client-side weather/ambient overlay state.
    pub(super) weather: weather::WeatherState,
    /// Last UI logical dimensions `(ui_w, ui_h)` applied to HUD widget layout.
    last_ui_size: (u32, u32),
    /// `true` when the player is using a game controller (mirrors
    /// `AppState::controller_active`). Stored locally so `handle_event` can
    /// read it without re-borrowing `AppState`.
    pub(super) controller_mode: bool,
    /// Virtual cursor X position (sub-pixel) for controller-driven cursor movement.
    pub(super) vcursor_x: f32,
    /// Virtual cursor Y position (sub-pixel) for controller-driven cursor movement.
    pub(super) vcursor_y: f32,
    /// Current raw left-stick X axis value (−32768..32767), updated each frame.
    pub(super) left_stick_x: i16,
    /// Current raw left-stick Y axis value (−32768..32767), updated each frame.
    pub(super) left_stick_y: i16,
    /// Current raw right-stick X axis value (−32768..32767), updated each frame.
    pub(super) right_stick_x: i16,
    /// Current raw right-stick Y axis value (−32768..32767), updated each frame.
    pub(super) right_stick_y: i16,
    /// Cooldown timer (seconds) to debounce right-stick skill bar navigation.
    pub(super) right_stick_cooldown: f32,
    /// Timestamp of the most recent left-stick press (L3) for
    /// short-press (select) vs hold (look) detection.
    pub(super) l3_pressed_at: Option<Instant>,
    /// Controller navigation tracker for HUD panels (settings menu, etc.).
    pub(super) hud_nav: crate::ui::controller_nav::ControllerNavState,
    /// Rising-edge flag: left-stick X was positive (right) last frame, for keyboard nav.
    pub(super) kb_stick_pos_x: bool,
    /// Rising-edge flag: left-stick X was negative (left) last frame, for keyboard nav.
    pub(super) kb_stick_neg_x: bool,
    /// Rising-edge flag: left-stick Y was positive (down) last frame, for keyboard nav.
    pub(super) kb_stick_pos_y: bool,
    /// Rising-edge flag: left-stick Y was negative (up) last frame, for keyboard nav.
    pub(super) kb_stick_neg_y: bool,
    /// On-screen keyboard for controller chat input.
    keyboard: OnScreenKeyboard,
    /// Seconds elapsed since the mouse last left the right-side HUD zone.
    hud_btn_idle_elapsed: f32,
    /// Current fade factor for right-side HUD buttons (0.0 = invisible, 1.0 = opaque).
    hud_btn_fade_t: f32,
    /// Result receiver for an active background diagnostics network-test run.
    network_test_result_rx: Option<Receiver<NetworkTestRunResult>>,
    /// `true` while a diagnostics network-test worker is active.
    network_test_running: bool,
    /// Cancellation flag for the active diagnostics network-test worker.
    network_test_cancel: Option<Arc<AtomicBool>>,
    /// Result receiver for an in-flight background log upload.
    log_upload_rx: Option<Receiver<Result<String, String>>>,
    /// Complete server packets waiting for their matching animation step.
    pending_tick_batches: VecDeque<crate::network::ServerTickBatch>,
    /// Local simulation ticker used by legacy animation stepping.
    sim_ticker: u32,
    /// Fixed-cadence pacer deciding when queued server ticks are applied.
    tick_scheduler: TickScheduler,
    /// Interpolates camera and character positions between applied ticks.
    world_interpolator: WorldInterpolator,
    /// Smoothed per-tile light used by Smooth lighting.
    light_field: lighting::LightField,
    /// Reused floor-lightmap texel buffer (`[r, g, b, a]` bytes).
    lightmap_pixels: Vec<u8>,
    /// Reused per-texel source-light accumulator for the floor lightmap.
    lightmap_scratch: Vec<f32>,
    /// When the light field was last updated (drives its fade).
    last_light_update: Option<Instant>,
    /// Set when the renderer rejects geometry or the lightmap texture;
    /// forces Classic lighting.
    smooth_lighting_failed: bool,
    /// Time origin for light-source flicker.
    light_epoch: Instant,
}

impl GameScene {
    /// Rewrite saved keybinds for talent-replaced skills to what is learned.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Mutable application state containing active character settings.
    /// * `skills` - Latest skill rows received from the server.
    fn normalize_replacement_skill_keybinds(
        &self,
        app_state: &mut AppState<'_>,
        skills: &[[u16; SkillIndex::MaxIndex as usize]],
    ) {
        if normalize_replacement_skill_keybind_arrays(
            &mut app_state.settings.character.skill_keybinds,
            &mut app_state.settings.character.skill_keybinds_secondary,
            skills,
        ) {
            self.save_active_profile(app_state);
        }
    }

    /// Create a new `GameScene` with default (zeroed) state.
    ///
    /// # Returns
    ///
    /// A fresh `GameScene` ready to be entered via [`Scene::on_enter`].
    pub fn new() -> Self {
        let anchors = UiAnchors::current();

        // HUD panels are centered horizontally, positioned so their bottom
        // edge sits 20 px above the top of the button arc.
        let panel_x = anchors.hud_center_x - HUD_PANEL_W as i32 / 2;
        let panel_bottom = anchors.panel_bottom;
        let panel_y = panel_bottom - HUD_PANEL_H as i32;
        let mut keyboard = OnScreenKeyboard::new();
        let keyboard_x = (anchors.ui_w as i32 - keyboard.bounds().width as i32) / 2;
        let keyboard_y = anchors.ui_h as i32
            - keyboard.bounds().height as i32
            - SkillBar::height() as i32
            - 8;
        keyboard.set_position(keyboard_x, keyboard_y);

        // Compute spell-effect icon positions:
        // - Positive icons start at the first skill-bar slot's x position.
        // - Negative icons right-align with the weapon/armor panel.
        let weapon_armor_panel =
            WeaponArmorPanel::new(anchors.weapon_armor_x, anchors.weapon_armor_y, HUD_PANEL_BG);
        let wap_bounds = weapon_armor_panel.bounds();
        let negative_right_x = wap_bounds.x + wap_bounds.width as i32;

        let hud_buttons = HudButtonBar::new(
            anchors.hud_btn_cx,
            anchors.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HUD_BUTTON_RADIUS,
        );
        let (minimap_cx, minimap_cy) = HudButtonBar::panel_center(
            anchors.hud_btn_cx,
            anchors.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HudPanel::Minimap,
        )
        .expect("HUD button bar must include the minimap button");

        Self {
            weapon_armor_panel,
            rank_sigil: RankSigil::new(RANK_SIGIL_X, RANK_SIGIL_Y, HUD_PANEL_BG),
            chat_box: ChatBox::new(
                Bounds::new(anchors.chatbox_x, anchors.chatbox_y, CHATBOX_W, CHATBOX_H),
                Color::RGBA(10, 10, 30, 180),
                Padding::uniform(4),
            ),
            hud_buttons,
            rank_progress_line: RankProgressLine::new(
                anchors.rank_line_x,
                anchors.rank_line_y,
                370,
                4,
            ),
            skills_panel: SkillsPanel::new(
                Bounds::new(
                    anchors.hud_center_x - SKILLS_PANEL_W as i32 / 2,
                    panel_bottom - SKILLS_PANEL_H as i32,
                    SKILLS_PANEL_W,
                    SKILLS_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            inventory_panel: InventoryPanel::new(
                Bounds::new(
                    anchors.hud_center_x - INV_PANEL_W as i32 / 2,
                    panel_bottom - INV_PANEL_H as i32,
                    INV_PANEL_W,
                    INV_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            settings_panel: SettingsPanel::new(
                Bounds::new(
                    anchors.hud_center_x - HUD_PANEL_W as i32 / 2,
                    panel_bottom - SETTINGS_PANEL_H as i32,
                    HUD_PANEL_W,
                    SETTINGS_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            talent_panel: TalentPanel::new(
                {
                    let (tx, ty) = crate::ui::widgets::title_bar::clamp_to_viewport(
                        panel_x,
                        panel_y,
                        TALENT_PANEL_W,
                        TALENT_PANEL_H,
                    );
                    Bounds::new(tx, ty, TALENT_PANEL_W, TALENT_PANEL_H)
                },
                HUD_PANEL_BG,
            ),
            journal_panel: JournalPanel::new(
                Bounds::new(
                    anchors.journal_panel_x,
                    anchors.journal_panel_y,
                    JOURNAL_PANEL_W,
                    JOURNAL_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            minimap_widget: MinimapWidget::new(minimap_cx, minimap_cy, HUD_BUTTON_RADIUS),
            mode_button: ModeButton::new(anchors.mode_btn_cx, anchors.mode_btn_cy, MODE_BTN_RADIUS),
            compass: Compass::new(anchors.compass_cx, anchors.compass_cy),
            helper_window: HelperWindow::new(anchors.helper_window_x, anchors.helper_window_y),
            helper_toggle_button: RectButton::new(
                Bounds::new(
                    anchors.helper_toggle_btn_x,
                    anchors.helper_toggle_btn_y,
                    HELPER_TOGGLE_BTN_SIZE,
                    HELPER_TOGGLE_BTN_SIZE,
                ),
                Background::SolidColor(HUD_PANEL_BG),
            )
            .with_border(Border {
                color: Color::RGBA(120, 120, 140, 200),
                width: 1,
            })
            .with_label("?", 1),
            quest_log_inputs: None,
            vitality_bars: VitalityChevrons::new(anchors.vitality_x, anchors.vitality_y),
            spell_effect_icons: SpellEffectIcons::new(
                anchors.positive_icons_x,
                negative_right_x,
                anchors.vitality_x,
                anchors.vitality_y,
            ),
            look_panel: LookPanel::new(
                Bounds::new(
                    anchors.look_panel_x,
                    anchors.look_panel_y,
                    LOOK_PANEL_W,
                    LOOK_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            shop_panel: ShopPanel::new(
                Bounds::new(
                    anchors.shop_panel_x,
                    anchors.shop_panel_y,
                    SHOP_PANEL_W,
                    SHOP_PANEL_H,
                ),
                HUD_PANEL_BG,
            ),
            skill_bar: SkillBar::new(),
            skill_picker: SkillPickerPopup::new(),
            danger_glyph_ids: [None; 2],
            last_synced_log_len: 0,
            pending_exit: None,
            certificate_mismatch: None,
            cert_dialog: None,
            announcement_window: None,
            ctrl_held: false,
            shift_held: false,
            alt_held: false,
            mouse_ctrl_held: false,
            mouse_shift_held: false,
            mouse_alt_held: false,
            high_mouse_button_state: 0,
            lb_held: false,
            rb_held: false,
            lt_held: false,
            rt_held: false,
            skill_scroll: 0,
            inv_scroll: 0,
            mouse_x: 0,
            mouse_y: 0,
            stat_raised: [0; 108],
            stat_points_used: 0,
            minimap_xmap: vec![0u8; MINIMAP_WORLD_SIZE * MINIMAP_WORLD_SIZE * 4],
            minimap_last_xy: None,
            look_step: 0,
            last_look_tick: 0,
            autoloot_visited: HashSet::new(),
            pending_skill_assignment: None,
            active_profile_character: None,
            perf_profiler: PerfProfiler::new(),
            weather: weather::WeatherState::new(),
            last_ui_size: (anchors.ui_w, anchors.ui_h),
            controller_mode: false,
            vcursor_x: TARGET_WIDTH_INT as f32 / 2.0,
            vcursor_y: TARGET_HEIGHT_INT as f32 / 2.0,
            left_stick_x: 0,
            left_stick_y: 0,
            right_stick_x: 0,
            right_stick_y: 0,
            right_stick_cooldown: 0.0,
            l3_pressed_at: None,
            hud_nav: crate::ui::controller_nav::ControllerNavState::new(),
            kb_stick_pos_x: false,
            kb_stick_neg_x: false,
            kb_stick_pos_y: false,
            kb_stick_neg_y: false,
            keyboard,
            hud_btn_idle_elapsed: 0.0,
            hud_btn_fade_t: 1.0,
            network_test_result_rx: None,
            network_test_running: false,
            log_upload_rx: None,
            network_test_cancel: None,
            pending_tick_batches: VecDeque::new(),
            sim_ticker: 0,
            tick_scheduler: TickScheduler::new(Instant::now()),
            world_interpolator: WorldInterpolator::new(),
            light_field: lighting::LightField::default(),
            lightmap_pixels: Vec::new(),
            lightmap_scratch: Vec::new(),
            last_light_update: None,
            smooth_lighting_failed: false,
            light_epoch: Instant::now(),
        }
    }

    /// Applies `scale` as the live in-game UI scale and repositions anchored
    /// HUD widgets whenever the logical UI dimensions `(ui_w, ui_h)` change.
    pub(super) fn sync_ui_scale(&mut self, scale: f32) {
        set_ui_scale(scale);
        let new_size = (ui_width(), ui_height());
        if new_size == self.last_ui_size {
            return;
        }
        let prev = UiAnchors::for_size(self.last_ui_size.0, self.last_ui_size.1);
        let next = UiAnchors::for_size(new_size.0, new_size.1);

        // Fixed bottom / right-edge anchored HUD widgets.
        self.skill_bar
            .set_position(next.skill_bar_x, next.skill_bar_y);
        self.vitality_bars.x = next.vitality_x;
        self.vitality_bars.y = next.vitality_y;
        self.rank_progress_line
            .set_position(next.rank_line_x, next.rank_line_y);
        self.weapon_armor_panel
            .set_position(next.weapon_armor_x, next.weapon_armor_y);
        let wap = self.weapon_armor_panel.bounds();
        self.spell_effect_icons.set_layout(
            next.positive_icons_x,
            wap.x + wap.width as i32,
            next.vitality_x,
            next.vitality_y,
        );
        self.helper_toggle_button
            .set_position(next.helper_toggle_btn_x, next.helper_toggle_btn_y);
        self.mode_button
            .set_center(next.mode_btn_cx, next.mode_btn_cy, MODE_BTN_RADIUS);
        self.hud_buttons.reposition(
            next.hud_btn_cx,
            next.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HUD_BUTTON_RADIUS,
        );
        let (minimap_cx, minimap_cy) = HudButtonBar::panel_center(
            next.hud_btn_cx,
            next.hud_btn_bottom_cy,
            HUD_BTN_SPACING,
            HudPanel::Minimap,
        )
        .expect("HUD button bar must include the minimap button");
        self.minimap_widget
            .set_button_center(minimap_cx, minimap_cy, HUD_BUTTON_RADIUS);

        // Centered / fixed-anchor overlays.
        let kb_b = *self.keyboard.bounds();
        self.keyboard.set_position(
            (next.ui_w as i32 - kb_b.width as i32) / 2,
            next.ui_h as i32 - kb_b.height as i32 - SkillBar::height() as i32 - 8,
        );
        self.look_panel
            .set_position(next.look_panel_x, next.look_panel_y);
        self.shop_panel
            .set_position(next.shop_panel_x, next.shop_panel_y);
        self.journal_panel
            .set_position(next.journal_panel_x, next.journal_panel_y);

        // Draggable panels: if still at the previous default anchor, track the
        // new default anchor smoothly; otherwise preserve custom placement
        // clamped inside the new UI bounds.
        let prev_compass = Compass::new(prev.compass_cx, prev.compass_cy);
        let next_compass = Compass::new(next.compass_cx, next.compass_cy);
        let cur_compass = *self.compass.bounds();
        if cur_compass.x == prev_compass.bounds().x && cur_compass.y == prev_compass.bounds().y {
            self.compass
                .set_position(next_compass.bounds().x, next_compass.bounds().y);
        } else {
            let (cx, cy) = crate::ui::widgets::title_bar::clamp_to_viewport(
                cur_compass.x,
                cur_compass.y,
                cur_compass.width,
                cur_compass.height,
            );
            self.compass.set_position(cx, cy);
        }

        let chat_b = *self.chat_box.bounds();
        if chat_b.x == prev.chatbox_x && chat_b.y == prev.chatbox_y {
            self.chat_box.set_window_bounds(Bounds::new(
                next.chatbox_x,
                next.chatbox_y,
                chat_b.width,
                chat_b.height,
            ));
        } else {
            self.chat_box.set_window_bounds(chat_b);
        }

        let relocate_panel = |cur: Bounds, prev_def: (i32, i32), next_def: (i32, i32)| {
            if cur.x == prev_def.0 && cur.y == prev_def.1 {
                crate::ui::widgets::title_bar::clamp_to_viewport(
                    next_def.0, next_def.1, cur.width, cur.height,
                )
            } else {
                crate::ui::widgets::title_bar::clamp_to_viewport(
                    cur.x, cur.y, cur.width, cur.height,
                )
            }
        };

        let (sx, sy) = relocate_panel(
            *self.skills_panel.bounds(),
            (
                prev.hud_center_x - SKILLS_PANEL_W as i32 / 2,
                prev.panel_bottom - SKILLS_PANEL_H as i32,
            ),
            (
                next.hud_center_x - SKILLS_PANEL_W as i32 / 2,
                next.panel_bottom - SKILLS_PANEL_H as i32,
            ),
        );
        self.skills_panel.set_position(sx, sy);

        let (ix, iy) = relocate_panel(
            *self.inventory_panel.bounds(),
            (
                prev.hud_center_x - INV_PANEL_W as i32 / 2,
                prev.panel_bottom - INV_PANEL_H as i32,
            ),
            (
                next.hud_center_x - INV_PANEL_W as i32 / 2,
                next.panel_bottom - INV_PANEL_H as i32,
            ),
        );
        self.inventory_panel.set_position(ix, iy);

        let (ex, ey) = relocate_panel(
            *self.settings_panel.bounds(),
            (
                prev.hud_center_x - HUD_PANEL_W as i32 / 2,
                prev.panel_bottom - SETTINGS_PANEL_H as i32,
            ),
            (
                next.hud_center_x - HUD_PANEL_W as i32 / 2,
                next.panel_bottom - SETTINGS_PANEL_H as i32,
            ),
        );
        self.settings_panel.set_position(ex, ey);

        let (tx, ty) = relocate_panel(
            *self.talent_panel.bounds(),
            (
                prev.hud_center_x - HUD_PANEL_W as i32 / 2,
                prev.panel_bottom - HUD_PANEL_H as i32,
            ),
            (
                next.hud_center_x - HUD_PANEL_W as i32 / 2,
                next.panel_bottom - HUD_PANEL_H as i32,
            ),
        );
        self.talent_panel.set_position(tx, ty);

        let (hx, hy) = relocate_panel(
            *self.helper_window.bounds(),
            (prev.helper_window_x, prev.helper_window_y),
            (next.helper_window_x, next.helper_window_y),
        );
        self.helper_window.set_position(hx, hy);

        self.last_ui_size = new_size;
    }

    /// Returns the player's own `ch_nr` from the canonical center map tile.
    ///
    /// The center tile `(TILEX/2, TILEY/2)` is always the local player's
    /// character. Returns `0` when the tile is not yet available.
    /// TODO: Should we just have the server do this?
    pub(super) fn own_ch_nr(ps: &PlayerState) -> u32 {
        ps.map()
            .tile_at_xy(TILEX / 2, TILEY / 2)
            .map(|t| u32::from(t.ch_nr))
            .unwrap_or(0)
    }

    /// Resolve the default skill target.
    ///
    /// Priority matches expected gameplay behavior:
    /// 1) Explicitly selected character (Alt+click), unless that character is ourselves
    /// 2) For hostile skills only, the current attack target (`attack_cn`)
    /// 3) No target (0), which the server resolves to the caster for friendly
    ///    spells and to an engaged attacker for hostile ones
    ///
    /// # Arguments
    ///
    /// * `ps` - Current player state.
    /// * `skill_nr` - Skill about to be cast.
    ///
    /// # Returns
    ///
    /// The character number to send as the skill target, or `0` for none.
    pub(super) fn default_skill_target(ps: &PlayerState, skill_nr: u32) -> u32 {
        let selected = u32::from(ps.selected_char());
        if selected != 0 && selected != Self::own_ch_nr(ps) {
            return selected;
        }

        if !skills::is_hostile_skill(skill_nr as usize) {
            return 0;
        }

        ps.character_info().attack_cn.max(0) as u32
    }

    pub(super) fn play_click_sound(&self, app_state: &AppState) {
        app_state
            .sfx_cache
            .play_click(app_state.settings.master_volume);
    }

    /// Build a [`SettingsPanelData`] snapshot from current game state.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    ///
    /// # Returns
    ///
    /// A snapshot suitable for [`SettingsPanel::sync_state`].
    fn build_settings_panel_data(&self, app_state: &AppState) -> SettingsPanelData {
        let last_rtt = app_state.network.as_ref().and_then(|net| net.last_rtt_ms);

        SettingsPanelData {
            last_rtt_ms: last_rtt,
            profiler_active: self.perf_profiler.is_active(),
            profiler_remaining_secs: if self.perf_profiler.is_active() {
                Some(self.perf_profiler.remaining_secs())
            } else {
                None
            },
            compass_debug_target: self.compass.debug_target(),
            ..SettingsPanelData::from_settings(&app_state.settings)
        }
    }

    /// Rebuilds the objectives list and compass target when the player's
    /// completion data or total points have changed.
    ///
    /// # Arguments
    ///
    /// * `ps` - Current player state.
    fn sync_quest_log(&mut self, ps: &PlayerState) {
        let inputs = (*ps.completion(), ps.character_info().points_tot);
        if self.quest_log_inputs == Some(inputs) {
            return;
        }
        self.quest_log_inputs = Some(inputs);
        let log = QuestLog::build(&inputs.0, inputs.1.max(0) as u32);
        self.helper_window.set_quest_log(&log);
        self.compass.set_target(self.helper_window.compass_target());
    }

    /// Returns whether a text field (chat or a settings input) has keyboard
    /// focus, in which case keyboard hotkeys must not fire.
    ///
    /// # Returns
    ///
    /// * `true` while the player is typing into any text field.
    pub(super) fn text_entry_focused(&self) -> bool {
        self.chat_box.is_focused() || self.settings_panel.has_text_focus()
    }

    /// Returns whether Ctrl-like behavior is currently active.
    ///
    /// # Returns
    ///
    /// * `true` when physical/controller Ctrl state or a mouse binding is held.
    pub(super) fn effective_ctrl_held(&self) -> bool {
        self.ctrl_held || self.mouse_ctrl_held
    }

    /// Returns whether Shift-like behavior is currently active.
    ///
    /// # Returns
    ///
    /// * `true` when physical/controller Shift state or a mouse binding is held.
    pub(super) fn effective_shift_held(&self) -> bool {
        self.shift_held || self.mouse_shift_held
    }

    /// Returns whether Alt-like behavior is currently active.
    ///
    /// # Returns
    ///
    /// * `true` when physical Alt state or a mouse binding is held.
    pub(super) fn effective_alt_held(&self) -> bool {
        self.alt_held || self.mouse_alt_held
    }

    /// Builds the current effective modifier set for UI events.
    ///
    /// # Returns
    ///
    /// * Current Ctrl/Shift/Alt state, including mouse-derived modifiers.
    pub(super) fn effective_key_modifiers(&self) -> KeyModifiers {
        KeyModifiers {
            ctrl: self.effective_ctrl_held(),
            shift: self.effective_shift_held(),
            alt: self.effective_alt_held(),
        }
    }

    /// Applies a raw extra mouse-button event to mouse-derived modifier state.
    ///
    /// Returns `true` when the button is bound (or is being captured by the
    /// mouse settings panel) and should be consumed before normal widget/world
    /// click handling. Unbound buttons fall through so they keep their regular
    /// UI behavior.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    /// * `button` - Extra mouse button from the SDL event.
    /// * `pressed` - `true` for button down, `false` for button up.
    ///
    /// # Returns
    ///
    /// * `(consumed, scene_change)` for the raw mouse-button event.
    fn handle_extra_mouse_button_event(
        &mut self,
        app_state: &mut AppState<'_>,
        button: ExtraMouseButton,
        pressed: bool,
    ) -> (bool, Option<SceneType>) {
        if self.settings_panel.is_mouse_modifier_listening() {
            if pressed {
                self.settings_panel.capture_mouse_modifier_button(button);
                self.mouse_ctrl_held = false;
                self.mouse_shift_held = false;
                self.mouse_alt_held = false;
                let scene_change = self.process_settings_panel_actions(app_state);
                return (true, scene_change);
            }
            return (true, None);
        }

        match app_state
            .settings
            .character
            .mouse_modifier_bindings
            .modifier_for_button(button)
        {
            Some(MouseModifier::Ctrl) => self.mouse_ctrl_held = pressed,
            Some(MouseModifier::Shift) => self.mouse_shift_held = pressed,
            Some(MouseModifier::Alt) => self.mouse_alt_held = pressed,
            None => return (false, None),
        }

        (true, None)
    }

    /// Polls SDL's raw mouse button state for buttons the SDL2 event wrapper
    /// cannot identify (raw indices 6 and above) and turns state changes into
    /// modifier updates.
    ///
    /// SDL reports those buttons as `MouseButton::Unknown` in events, so the
    /// raw button bitmask is the only way to tell them apart. Buttons 1..=5 are
    /// intentionally skipped here because they already arrive as events.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    ///
    /// # Returns
    ///
    /// * `Some(SceneType)` if handling the press requested a scene change.
    fn poll_high_index_mouse_buttons(&mut self, app_state: &mut AppState<'_>) -> Option<SceneType> {
        const HIGH_BUTTON_MASK: u32 = {
            let mut mask = 0u32;
            let mut index = FIRST_HIGH_RAW_BUTTON_INDEX;
            while index <= LAST_HIGH_RAW_BUTTON_INDEX {
                mask |= 1u32 << (index - 1);
                index += 1;
            }
            mask
        };

        let state = unsafe { sdl2::sys::SDL_GetMouseState(ptr::null_mut(), ptr::null_mut()) }
            & HIGH_BUTTON_MASK;
        let changed = state ^ self.high_mouse_button_state;
        self.high_mouse_button_state = state;
        if changed == 0 {
            return None;
        }

        let mut scene_change = None;
        for index in FIRST_HIGH_RAW_BUTTON_INDEX..=LAST_HIGH_RAW_BUTTON_INDEX {
            let mask = 1u32 << (index - 1);
            if changed & mask == 0 {
                continue;
            }
            if let Some(button) = ExtraMouseButton::from_raw_index(index) {
                let (_, sc) =
                    self.handle_extra_mouse_button_event(app_state, button, state & mask != 0);
                scene_change = scene_change.or(sc);
            }
        }

        scene_change
    }

    /// Drain pending `WidgetAction`s from the settings panel and apply
    /// the corresponding state mutations.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state (network + player state).
    ///
    /// # Returns
    ///
    /// `Some(SceneType)` if the user chose to disconnect or quit.
    fn process_settings_panel_actions(
        &mut self,
        app_state: &mut AppState<'_>,
    ) -> Option<SceneType> {
        let mut scene_change: Option<SceneType> = None;
        let mut profile_changed = false;

        for action in self.settings_panel.take_actions() {
            if apply_global_settings_action(
                &mut app_state.settings,
                &mut app_state.display_command,
                &action,
            ) {
                profile_changed = true;
                continue;
            }
            match action {
                WidgetAction::SetAutolootEnabled(v) => {
                    app_state.settings.character.auto_loot_graves = v;
                    self.autoloot_visited.clear();
                    profile_changed = true;
                }
                WidgetAction::SetAutolootConfig(cfg) => {
                    app_state.settings.character.autoloot = cfg;
                    self.send_autoloot_config(app_state);
                    // Let adjacent graves be re-scanned with the new categories.
                    self.autoloot_visited.clear();
                    profile_changed = true;
                }
                WidgetAction::Disconnect => {
                    scene_change = Some(SceneType::CharacterSelection);
                }
                WidgetAction::Quit => {
                    scene_change = Some(SceneType::Exit);
                }
                WidgetAction::OpenLogDir => {
                    let log_dir = preferences::log_file_path()
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                    crate::platform::open_directory_in_file_manager(&log_dir);
                }
                WidgetAction::StartProfiler => {
                    self.settings_panel.close();
                    self.perf_profiler.start();
                    if let Some(ps) = app_state.player_state.as_mut() {
                        ps.tlog(
                            1,
                            format!(
                                "Performance profiling started ({}s)...",
                                self.perf_profiler.remaining_secs()
                            ),
                        );
                    }
                }
                WidgetAction::SendClientLogs => {
                    if self.settings_panel.is_visible() {
                        self.settings_panel.toggle();
                    }
                    self.send_latest_client_log(app_state);
                }
                WidgetAction::RunNetworkTest => {
                    self.settings_panel.close();
                    self.start_network_test(app_state);
                }
                WidgetAction::SetCompassDebugTarget(target) => {
                    self.compass.set_debug_target(target);
                }
                WidgetAction::UpdateKeyBinding { action, binding } => {
                    app_state
                        .settings
                        .character
                        .key_bindings
                        .set_binding(action, binding);
                    self.helper_window
                        .set_key_bindings(&app_state.settings.character.key_bindings);
                    profile_changed = true;
                }
                WidgetAction::UpdateControllerBinding { slot, button } => {
                    app_state
                        .settings
                        .character
                        .controller_bindings
                        .set(slot as usize, button);
                    profile_changed = true;
                }
                WidgetAction::UpdateMouseModifierBinding { modifier, button } => {
                    app_state
                        .settings
                        .character
                        .mouse_modifier_bindings
                        .set(modifier, button);
                    self.mouse_ctrl_held = false;
                    self.mouse_shift_held = false;
                    self.mouse_alt_held = false;
                    profile_changed = true;
                }
                WidgetAction::TogglePanel(_) => {
                    profile_changed = true;
                }
                _ => {}
            }
        }

        if profile_changed {
            self.save_active_profile(app_state);
        }

        scene_change
    }

    /// Compresses the latest client log, captures a screenshot of the next
    /// frame, and uploads both to the diagnostics API on a worker thread.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state carrying API/session data.
    fn send_latest_client_log(&mut self, app_state: &mut AppState<'_>) {
        let tlog = |app_state: &mut AppState<'_>, msg: &str| {
            if let Some(ps) = app_state.player_state.as_mut() {
                ps.tlog(1, msg.to_owned());
            }
        };
        if self.log_upload_rx.is_some() {
            tlog(app_state, "Logs are already being sent...");
            return;
        }
        let target = app_state
            .api
            .login_target
            .as_ref()
            .map(|t| (t.character_id, t.diag_token.clone()));
        let Some((character_id, diag_token)) = target else {
            log::warn!("Diagnostics upload skipped: no active login target");
            tlog(
                app_state,
                "Failed to send logs: no active character session.",
            );
            return;
        };
        let Some(diag_token) = diag_token else {
            log::warn!("Diagnostics upload skipped: no diagnostics token");
            tlog(app_state, "Failed to send logs: not authenticated.");
            return;
        };
        let base_url = app_state.api.base_url.clone();

        let (capture_tx, capture_rx) = mpsc::channel();
        app_state.diag_capture_request = Some(capture_tx);
        let (tx, rx) = mpsc::channel();
        self.log_upload_rx = Some(rx);
        tlog(app_state, "Sending logs...");

        std::thread::spawn(move || {
            let _ = tx.send(upload_client_diagnostics(
                &base_url,
                &diag_token,
                character_id,
                &capture_rx,
            ));
        });
    }

    /// Reports the outcome of a finished background log upload in the chat log.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state carrying player log state.
    fn poll_log_upload_result(&mut self, app_state: &mut AppState<'_>) {
        let Some(rx) = self.log_upload_rx.as_ref() else {
            return;
        };
        let message = match rx.try_recv() {
            Ok(Ok(message)) => message,
            Ok(Err(err)) => {
                log::warn!("Diagnostics upload failed: {err}");
                format!("Failed to send logs: {err}")
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                "Failed to send logs: upload worker stopped".to_owned()
            }
        };
        self.log_upload_rx = None;
        if let Some(ps) = app_state.player_state.as_mut() {
            ps.tlog(1, message);
        }
    }

    /// Starts a timed asynchronous diagnostics network-test run.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state carrying API/session data.
    fn start_network_test(&mut self, app_state: &mut AppState<'_>) {
        if self.network_test_running {
            if let Some(ps) = app_state.player_state.as_mut() {
                ps.tlog(1, "Network test already running...");
            }
            return;
        }

        let Some(login_target) = app_state.api.login_target.as_ref() else {
            log::warn!("Network test skipped: no active login target");
            if let Some(ps) = app_state.player_state.as_mut() {
                ps.tlog(
                    1,
                    "Failed to start network test: no active character session.",
                );
            }
            return;
        };
        let Some(token) = login_target.diag_token.clone() else {
            log::warn!("Network test skipped: no diagnostics token");
            if let Some(ps) = app_state.player_state.as_mut() {
                ps.tlog(1, "Failed to start network test: not authenticated.");
            }
            return;
        };

        let character_id = login_target.character_id;
        let base_url = app_state.api.base_url.clone();
        let run_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let run_id = format!("nettest-{}-{}", character_id, run_suffix);

        if let Some(ps) = app_state.player_state.as_mut() {
            ps.tlog(
                1,
                format!("Network test started ({}s)...", NETWORK_TEST_DURATION_SECS),
            );
        }

        let (tx, rx) = mpsc::channel::<NetworkTestRunResult>();
        let cancel = Arc::new(AtomicBool::new(false));
        self.network_test_result_rx = Some(rx);
        self.network_test_running = true;
        self.network_test_cancel = Some(cancel.clone());

        std::thread::spawn(move || {
            let test_started = Instant::now();
            let client = match cert_trust::build_reqwest_client_with_timeout(Duration::from_millis(
                NETWORK_TEST_REQUEST_TIMEOUT_MS,
            )) {
                Ok(value) => value,
                Err(err) => {
                    let _ = tx.send(NetworkTestRunResult {
                        run_id,
                        metrics: NetworkTestMetrics {
                            duration_ms: 0,
                            total_samples: 0,
                            failed_samples: 0,
                            min_rtt_ms: None,
                            avg_rtt_ms: None,
                            max_rtt_ms: None,
                            jitter_ms: None,
                            quality_rating: "Poor".to_owned(),
                        },
                        summary_submit_error: Some(err),
                        cancelled: false,
                    });
                    return;
                }
            };
            let mut successful_rtts: Vec<u32> = Vec::new();
            let mut failed_samples: u32 = 0;
            let mut sample_index: u32 = 0;
            let mut next_sample_deadline = test_started;

            while test_started.elapsed() < Duration::from_secs(NETWORK_TEST_DURATION_SECS)
                && !cancel.load(Ordering::Relaxed)
            {
                let sample_started = Instant::now();
                let client_payload = build_network_test_client_payload(sample_index);
                let expected_server_payload_bytes = network_test_server_payload_bytes(sample_index);
                match account_api::run_network_test_probe(
                    &client,
                    &base_url,
                    &token,
                    character_id,
                    &run_id,
                    sample_index,
                    &client_payload,
                    expected_server_payload_bytes,
                ) {
                    Ok(_) => {
                        let rtt_ms = sample_started
                            .elapsed()
                            .as_millis()
                            .min(u128::from(u32::MAX)) as u32;
                        successful_rtts.push(rtt_ms);
                    }
                    Err(err) => {
                        failed_samples = failed_samples.saturating_add(1);
                        log::warn!(
                            "Network test probe failed (run_id={}, sample={}): {}",
                            run_id,
                            sample_index,
                            err
                        );
                    }
                }
                sample_index = sample_index.saturating_add(1);

                next_sample_deadline += Duration::from_millis(NETWORK_TEST_SAMPLE_INTERVAL_MS);
                let now = Instant::now();
                if next_sample_deadline > now {
                    std::thread::sleep(next_sample_deadline - now);
                }
            }

            let duration_ms = test_started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            let total_samples = sample_index;
            let min_rtt_ms = successful_rtts.iter().copied().min();
            let max_rtt_ms = successful_rtts.iter().copied().max();
            let avg_rtt_ms = if successful_rtts.is_empty() {
                None
            } else {
                let sum: u64 = successful_rtts.iter().map(|value| u64::from(*value)).sum();
                Some((sum / successful_rtts.len() as u64).min(u64::from(u32::MAX)) as u32)
            };
            let jitter_ms = estimate_jitter_ms(&successful_rtts);
            let quality_rating =
                classify_network_quality(avg_rtt_ms, failed_samples, total_samples);

            let metrics = NetworkTestMetrics {
                duration_ms,
                total_samples,
                failed_samples,
                min_rtt_ms,
                avg_rtt_ms,
                max_rtt_ms,
                jitter_ms,
                quality_rating,
            };

            let cancelled = cancel.load(Ordering::Relaxed);
            let summary_submit_error = if cancelled || metrics.total_samples == 0 {
                None
            } else {
                account_api::submit_network_test_summary(
                    &client,
                    &base_url,
                    &token,
                    character_id,
                    &run_id,
                    NetworkTestSummary {
                        duration_ms: metrics.duration_ms,
                        total_samples: metrics.total_samples,
                        failed_samples: metrics.failed_samples,
                        min_rtt_ms: metrics.min_rtt_ms,
                        avg_rtt_ms: metrics.avg_rtt_ms,
                        max_rtt_ms: metrics.max_rtt_ms,
                        jitter_ms: metrics.jitter_ms,
                        quality_rating: metrics.quality_rating.clone(),
                    },
                )
                .err()
            };

            let _ = tx.send(NetworkTestRunResult {
                run_id,
                metrics,
                summary_submit_error,
                cancelled,
            });
        });
    }

    /// Requests cancellation of any active diagnostics network-test worker.
    fn cancel_network_test(&mut self) {
        if let Some(cancel) = self.network_test_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.network_test_result_rx = None;
        self.network_test_running = false;
    }

    /// Polls for completion of an active diagnostics network-test run.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state carrying player log state.
    fn poll_network_test_result(&mut self, app_state: &mut AppState<'_>) {
        if !self.network_test_running {
            return;
        }

        let recv_result = match self.network_test_result_rx.as_ref() {
            Some(rx) => rx.try_recv(),
            None => {
                self.network_test_running = false;
                return;
            }
        };

        let result = match recv_result {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.network_test_running = false;
                self.network_test_result_rx = None;
                self.network_test_cancel = None;
                log::warn!("Network test worker disconnected before publishing a result");
                return;
            }
        };

        self.network_test_running = false;
        self.network_test_result_rx = None;
        self.network_test_cancel = None;

        if result.cancelled {
            log::info!("Network test cancelled: run_id={}", result.run_id);
            return;
        }

        let metrics = result.metrics;
        log::info!(
            "Network test completed: run_id={} duration_ms={} total_samples={} failed_samples={} min_rtt_ms={:?} avg_rtt_ms={:?} max_rtt_ms={:?} jitter_ms={:?} quality={}",
            result.run_id,
            metrics.duration_ms,
            metrics.total_samples,
            metrics.failed_samples,
            metrics.min_rtt_ms,
            metrics.avg_rtt_ms,
            metrics.max_rtt_ms,
            metrics.jitter_ms,
            metrics.quality_rating
        );

        if let Some(ps) = app_state.player_state.as_mut() {
            ps.tlog(
                1,
                format!(
                    "Network Test: {} | samples={} failed={} duration={}ms",
                    metrics.quality_rating,
                    metrics.total_samples,
                    metrics.failed_samples,
                    metrics.duration_ms
                ),
            );
            ps.tlog(
                1,
                format!(
                    "Latency: min={} avg={} max={} jitter={}",
                    format_optional_ms(metrics.min_rtt_ms),
                    format_optional_ms(metrics.avg_rtt_ms),
                    format_optional_ms(metrics.max_rtt_ms),
                    format_optional_ms(metrics.jitter_ms)
                ),
            );
        }

        if let Some(err) = result.summary_submit_error {
            log::warn!("Network test summary submission failed: {}", err);
            if let Some(ps) = app_state.player_state.as_mut() {
                ps.tlog(1, format!("Network test summary upload failed: {err}"));
            }
        }
    }

    /// Synchronizes the bounded `PlayerState` log snapshot into the `ChatBox`.
    ///
    /// # Arguments
    ///
    /// * `ps` - The current player state with the authoritative message log.
    fn sync_chat_messages(&mut self, ps: &PlayerState) {
        let total_pushed = ps.log_total_pushed();
        if total_pushed <= self.last_synced_log_len {
            return;
        }
        let available = ps.log_len();
        let messages = (0..available)
            .filter_map(|index| ps.log_message(index).cloned())
            .collect();
        self.chat_box.replace_messages(messages);
        self.last_synced_log_len = total_pushed;
    }

    fn is_selected_visible(ps: &PlayerState) -> bool {
        let selected = ps.selected_char();
        if selected == 0 {
            return true;
        }

        for y in 0..TILEY {
            for x in 0..TILEX {
                if let Some(tile) = ps.map().tile_at_xy(x, y)
                    && tile.ch_nr == selected
                {
                    return true;
                }
            }
        }

        false
    }

    /// Draw the currently carried item (citem) sprite under the mouse cursor.
    ///
    /// This is drawn unconditionally (regardless of inventory panel visibility)
    /// so the player always sees the item they are holding.
    ///
    /// # Arguments
    ///
    /// * `canvas` - SDL2 canvas.
    /// * `gfx` - Graphics/texture cache.
    /// * `ps` - Current player state.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success, or an SDL2 error string.
    fn draw_carried_item(
        &self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
    ) -> Result<(), String> {
        let citem = ps.character_info().citem;
        if citem <= 0 {
            return Ok(());
        }
        let tex = gfx.get_texture(citem as usize);
        let q = tex.query();
        let (ux, uy) = world_to_ui_point(self.mouse_x, self.mouse_y);
        let (x, y) = (ux - 8, uy - 8);
        canvas.copy(
            tex,
            None,
            Some(sdl2::rect::Rect::new(x, y, q.width, q.height)),
        )?;
        crate::font_cache::draw_stack_count(
            canvas,
            gfx,
            ps.character_info().citem_count,
            x,
            y,
            q.width as i32,
        )
    }

    /// Returns `true` when the mouse cursor is hovering over any visible UI
    /// widget, in which case helper text should be suppressed.
    ///
    /// # Arguments
    ///
    /// * `show_helper_window` - Whether the helper window is visible.
    ///
    /// # Returns
    ///
    /// * `true` when a visible widget is under the cursor.
    fn is_mouse_over_ui(&self, show_helper_window: bool) -> bool {
        let (mx, my) = world_to_ui_point(self.mouse_x, self.mouse_y);
        if self
            .announcement_window
            .as_ref()
            .is_some_and(|w| w.bounds().contains_point(mx, my))
        {
            return true;
        }
        if show_helper_window && self.helper_window.bounds().contains_point(mx, my) {
            return true;
        }
        if self.chat_box.is_focused() && self.chat_box.bounds().contains_point(mx, my) {
            return true;
        }
        if self.rank_sigil.is_visible() && self.rank_sigil.bounds().contains_point(mx, my) {
            return true;
        }
        if self.vitality_bars.contains_point(mx, my) {
            return true;
        }
        if self.spell_effect_icons.contains_point(mx, my) {
            return true;
        }
        if self.weapon_armor_panel.bounds().contains_point(mx, my) {
            return true;
        }
        if self.hud_buttons.bounds().contains_point(mx, my) {
            return true;
        }
        if self.skill_bar.bounds().contains_point(mx, my) {
            return true;
        }
        if self.helper_toggle_button.bounds().contains_point(mx, my) {
            return true;
        }
        if self.minimap_widget.is_visible() && self.minimap_widget.bounds().contains_point(mx, my) {
            return true;
        }
        if self.mode_button.bounds().contains_point(mx, my) {
            return true;
        }
        if self.rank_progress_line.bounds().contains_point(mx, my) {
            return true;
        }
        if self.skills_panel.is_visible() && self.skills_panel.bounds().contains_point(mx, my) {
            return true;
        }
        if self.talent_panel.is_visible() && self.talent_panel.bounds().contains_point(mx, my) {
            return true;
        }

        if self.journal_panel.is_visible() && self.journal_panel.bounds().contains_point(mx, my) {
            return true;
        }

        if self.settings_panel.is_visible() && self.settings_panel.bounds().contains_point(mx, my) {
            return true;
        }

        false
    }

    /// Returns `true` when a visible panel drawn above the skills panel is
    /// under the cursor.
    fn is_mouse_over_ui_above_skills_panel(&self) -> bool {
        let (mx, my) = world_to_ui_point(self.mouse_x, self.mouse_y);
        (self.inventory_panel.is_visible() && self.inventory_panel.bounds().contains_point(mx, my))
            || (self.settings_panel.is_visible()
                && self.settings_panel.bounds().contains_point(mx, my))
            || (self.talent_panel.is_visible() && self.talent_panel.bounds().contains_point(mx, my))
            || (self.journal_panel.is_visible()
                && self.journal_panel.bounds().contains_point(mx, my))
            || (self.shop_panel.is_visible() && self.shop_panel.bounds().contains_point(mx, my))
            || (self.skill_picker.is_visible() && self.skill_picker.bounds().contains_point(mx, my))
    }

    /// Draws context-sensitive helper text below and to the right of the
    /// mouse cursor with a drop shadow, matching the nameplate style.
    ///
    /// # Arguments
    ///
    /// * `canvas` - SDL2 canvas.
    /// * `gfx` - Graphics/texture cache.
    /// * `ps` - Current player state.
    /// * `show_helper_text` - Whether cursor helper text is enabled.
    /// * `show_positions` - Whether to show raw cursor coordinates instead.
    /// * `show_helper_window` - Whether the helper window is visible.
    /// * `keybindings` - Current key bindings.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success, or an SDL2 error string.
    fn draw_helper_text(
        &self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
        show_helper_text: bool,
        show_positions: bool,
        show_helper_window: bool,
        keybindings: &KeyBindings,
    ) -> Result<(), String> {
        if !show_helper_text {
            return Ok(());
        }
        if show_positions {
            let text = format!("({},{})", self.mouse_x, self.mouse_y);
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        // Show the rank name as a tooltip when hovering the rank sigil.
        if self.rank_sigil.is_hovered() {
            return self.draw_cursor_helper_text(canvas, gfx, self.rank_sigil.rank_name());
        }
        if let Some(text) = self.rank_progress_line.hover_text() {
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        if let Some(text) = self.vitality_bars.hover_text() {
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        if let Some(text) = self.spell_effect_icons.hover_text() {
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        if let Some(text) = self.skill_bar.hover_text() {
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        if self.helper_toggle_button.is_hovered() {
            return self.draw_cursor_helper_text(canvas, gfx, "Helper Window");
        }
        if let Some(text) = self.shop_panel.hovered_depot_tooltip() {
            return self.draw_cursor_helper_text(canvas, gfx, &text);
        }
        if let Some(text) = self.hud_buttons.hover_text(keybindings) {
            return self.draw_cursor_helper_text(canvas, gfx, text.as_str());
        }
        if let Some(text) = self.mode_button.hover_text() {
            return self.draw_cursor_helper_text(canvas, gfx, text);
        }
        if !self.is_mouse_over_ui_above_skills_panel()
            && let Some(text) = self.skills_panel.hover_text()
        {
            return self.draw_cursor_helper_text(canvas, gfx, text);
        }
        if self.is_mouse_over_ui(show_helper_window) {
            return Ok(());
        }
        let Some(text) = self.resolve_helper_text(ps) else {
            return Ok(());
        };
        self.draw_cursor_helper_text(canvas, gfx, text)
    }

    /// Draws wrapped helper text near the cursor, repositioning the block to
    /// stay fully on screen.
    ///
    /// The block defaults to the bottom-right of the cursor, flips to the
    /// left/above when it would overflow the right/bottom edges, and is
    /// clamped to a `HELPER_TEXT_SCREEN_MARGIN`-pixel inset as a final safety
    /// net (see [`helper_text_origin`]).
    ///
    /// # Arguments
    ///
    /// * `canvas` - SDL2 canvas.
    /// * `gfx` - Graphics/texture cache.
    /// * `text` - Helper text to draw.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success, or an SDL2 error string.
    fn draw_cursor_helper_text(
        &self,
        canvas: &mut Canvas<Window>,
        gfx: &mut GraphicsCache<'_>,
        text: &str,
    ) -> Result<(), String> {
        let max_width = HELPER_TEXT_MAX_CHARS * crate::font_cache::BITMAP_GLYPH_ADVANCE;
        let (text_w, text_h) = crate::font_cache::measure_wrapped_bitmap(text, max_width);
        let (ux, uy) = world_to_ui_point(self.mouse_x, self.mouse_y);
        let (x, y) = helper_text_origin(
            ux,
            uy,
            text_w as i32,
            text_h as i32,
            ui_width() as i32,
            ui_height() as i32,
        );
        crate::font_cache::draw_wrapped_text(
            canvas,
            gfx,
            1,
            text,
            x,
            y,
            max_width,
            crate::font_cache::TextStyle::drop_shadow(),
        )
        .map(|_| ())
    }

    /// Draw a crosshair cursor at the virtual cursor position when controller
    /// mode is active.
    ///
    /// # Arguments
    ///
    /// * `canvas` - SDL2 canvas.
    ///
    /// # Returns
    ///
    /// * `Ok(())` on success, or an SDL2 error string.
    fn draw_controller_cursor(&self, canvas: &mut Canvas<Window>) -> Result<(), String> {
        let (cx, cy) = world_to_ui_point(self.mouse_x, self.mouse_y);
        let size = 8i32; // arm length in pixels

        // White crosshair with slight transparency
        canvas.set_blend_mode(sdl2::render::BlendMode::BLEND);
        canvas.set_draw_color(Color::RGBA(255, 255, 255, 220));

        // Horizontal line
        canvas.draw_line(
            sdl2::rect::Point::new(cx - size, cy),
            sdl2::rect::Point::new(cx + size, cy),
        )?;
        // Vertical line
        canvas.draw_line(
            sdl2::rect::Point::new(cx, cy - size),
            sdl2::rect::Point::new(cx, cy + size),
        )?;

        // Small center dot
        canvas.set_draw_color(Color::RGBA(255, 255, 100, 255));
        canvas.draw_point(sdl2::rect::Point::new(cx, cy))?;
        canvas.draw_point(sdl2::rect::Point::new(cx + 1, cy))?;
        canvas.draw_point(sdl2::rect::Point::new(cx, cy + 1))?;
        canvas.draw_point(sdl2::rect::Point::new(cx + 1, cy + 1))?;

        Ok(())
    }

    /// Repaint the persistent 1024×1024 world minimap buffer from the current
    /// map state.
    ///
    /// Only performs work when the player has moved since the last call.
    /// The viewport extraction + rendering is handled by [`MinimapWidget`].
    ///
    /// # Arguments
    ///
    /// * `gfx` - Graphics cache (used for average-color lookups).
    /// * `ps` - Current player state (map tiles + player position).
    ///
    /// # Returns
    ///
    /// The player's center `(x, y)` in world-map coordinates, or `None` if
    /// the center tile is unavailable.
    fn update_minimap_xmap(
        &mut self,
        gfx: &mut GraphicsCache<'_>,
        ps: &PlayerState,
    ) -> Option<(u16, u16)> {
        let map = ps.map();

        let center = map.tile_at_xy(TILEX / 2, TILEY / 2)?;

        let center_xy = (center.x, center.y);

        // Only repaint xmap when the player moved.
        if self.minimap_last_xy != Some(center_xy) {
            self.minimap_last_xy = Some(center_xy);

            for idx in 0..map.len() {
                let Some(tile) = map.tile_at_index(idx) else {
                    continue;
                };
                let gx = tile.x as usize;
                let gy = tile.y as usize;
                if gx >= MINIMAP_WORLD_SIZE || gy >= MINIMAP_WORLD_SIZE {
                    continue;
                }
                let cell = (gy + gx * MINIMAP_WORLD_SIZE) * 4;

                // Uses the network-authoritative `ba_sprite`, not
                // `tile.back`, which engine_tick briefly zeroes.
                if let Some((r, g, b)) =
                    crate::ui::hud::minimap_widget::tile_color(tile, |id| gfx.get_avg_color(id))
                {
                    self.minimap_xmap[cell..cell + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
        }

        Some(center_xy)
    }

    /// Starts (or restarts) the game network session from the current login target.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state with API login target and session.
    ///
    /// # Returns
    ///
    /// * `Ok(())` if the network runtime is started.
    /// * `Err(String)` when required login target data is missing.
    fn start_game_network_session(&mut self, app_state: &mut AppState<'_>) -> Result<(), String> {
        let login_target = app_state
            .api
            .login_target
            .clone()
            .ok_or_else(|| "No login target".to_owned())?;

        let host = crate::hosts::get_host_from_api_base_url(&app_state.api.base_url)
            .unwrap_or_else(crate::hosts::get_server_ip);

        log::info!(
            "GameScene: connecting to {}:5555 with ticket={} (api_base_url={})",
            host,
            login_target.ticket,
            app_state.api.base_url
        );

        if let Some(mut net) = app_state.network.take() {
            net.shutdown();
        }

        app_state.network = Some(NetworkRuntime::new(host, 5555, login_target.ticket));

        app_state.player_state = Some(PlayerState::default());
        self.pending_exit = None;
        self.certificate_mismatch = None;
        Ok(())
    }

    /// Handles an Escape key press in the game scene.
    ///
    /// Dismisses any active modal/chat focus/skill picker or open HUD menus.
    /// When no item is currently selected on the cursor and no active menu was
    /// open, opens the settings menu instead.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    fn handle_escape_key(&mut self, app_state: &mut AppState<'_>) {
        if self.cert_dialog.is_some() {
            return;
        }

        if self.chat_box.is_focused() {
            self.chat_box.handle_event(&UiEvent::KeyDown {
                keycode: Keycode::Escape,
                modifiers: KeyModifiers::default(),
            });
            return;
        }

        if self.announcement_window.is_some() {
            self.announcement_window = None;
            return;
        }

        if self.skill_picker.is_visible() {
            self.skill_picker.hide();
            return;
        }

        if self.pending_skill_assignment.take().is_some() {
            return;
        }

        // Send CmdReset to cancel ongoing movement/actions (preserving legacy behavior).
        if let Some(net) = app_state.network.as_ref() {
            self.play_click_sound(app_state);
            net.send(ClientCommand::new_reset());
        }

        let closed_any_menu = self.close_open_menus_on_escape(app_state.player_state.as_mut());
        let has_selected_item = app_state
            .player_state
            .as_ref()
            .is_some_and(|ps| ps.character_info().citem != 0);

        if !closed_any_menu && !has_selected_item {
            self.settings_panel.toggle();
            let data = self.build_settings_panel_data(app_state);
            self.settings_panel.sync_state(&data);
        }
    }

    /// Closes any active HUD menus when Escape is pressed.
    ///
    /// # Arguments
    ///
    /// * `player_state` - Optional active player state (for closing shop/look flags).
    ///
    /// # Returns
    ///
    /// * `true` if at least one active menu or overlay was closed.
    fn close_open_menus_on_escape(&mut self, mut player_state: Option<&mut PlayerState>) -> bool {
        let mut closed_any_menu = false;

        let shop_open = self.shop_panel.is_visible()
            || player_state
                .as_deref()
                .is_some_and(PlayerState::should_show_shop);
        if shop_open {
            // Closing the shop requires resetting the PlayerState flag as well;
            // the ShopPanelData snapshot is rebuilt from it every frame.
            if let Some(ps) = player_state.as_deref_mut() {
                ps.close_shop();
            }
            if self.shop_panel.is_visible() {
                self.shop_panel.toggle();
            }
            closed_any_menu = true;
        }

        if self.settings_panel.handle_escape() {
            closed_any_menu = true;
        }

        if self.inventory_panel.is_visible() {
            self.inventory_panel.toggle();
            self.inventory_panel.clear_controller_selection();
            closed_any_menu = true;
        }

        if self.skills_panel.is_visible() {
            self.skills_panel.toggle();
            self.skills_panel.clear_controller_focus();
            closed_any_menu = true;
        }

        if self.talent_panel.is_visible() {
            self.talent_panel.toggle();
            closed_any_menu = true;
        }

        if self.journal_panel.is_visible() {
            self.journal_panel.toggle();
            closed_any_menu = true;
        }

        if self.minimap_widget.is_visible() {
            self.minimap_widget.toggle();
            closed_any_menu = true;
        }

        if let Some(ps) = player_state
            && ps.should_show_look()
        {
            ps.close_look();
            closed_any_menu = true;
        }

        closed_any_menu
    }
}

impl Default for GameScene {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Scene trait implementation
// ---------------------------------------------------------------------------

impl Scene for GameScene {
    fn automation_targets(&self) -> Vec<(&'static str, Bounds)> {
        self.announcement_window
            .iter()
            .map(|w| ("announcement_ok", w.ok_button_bounds()))
            .chain(self.journal_panel.automation_targets())
            .chain(self.inventory_panel.automation_targets())
            .chain(self.minimap_widget.automation_targets())
            .collect()
    }

    /// Supported actions: `profile [secs]` starts the render profiler.
    fn automation_action(
        &mut self,
        app_state: &mut AppState<'_>,
        action: &str,
        args: &[String],
    ) -> Result<(), String> {
        match action {
            "lighting" => {
                app_state.settings.lighting_mode = match args.first().map(String::as_str) {
                    Some("classic") => crate::preferences::LightingMode::Classic,
                    Some("smooth") => crate::preferences::LightingMode::Smooth,
                    other => {
                        return Err(format!(
                            "lighting: expected `classic` or `smooth`, got {other:?}"
                        ));
                    }
                };
                Ok(())
            }
            "profile" => {
                let secs = match args.first() {
                    Some(raw) => raw
                        .parse::<u64>()
                        .map_err(|_| format!("profile: invalid duration `{raw}`"))?,
                    None => 10,
                };
                self.perf_profiler
                    .start_with_duration(Duration::from_secs(secs.max(1)));
                Ok(())
            }
            "send_logs" => {
                self.send_latest_client_log(app_state);
                Ok(())
            }
            other => Err(format!(
                "action `{other}` is not supported by the game scene"
            )),
        }
    }

    /// Initialise the game scene: reset all transient state, establish a TCP
    /// connection to the game server via the login ticket, and load the
    /// player's saved profile (skill-button assignments, volume, etc.).
    fn on_enter(&mut self, app_state: &mut AppState<'_>) {
        self.sync_ui_scale(app_state.settings.ui_scale);
        let anchors = UiAnchors::current();
        self.chat_box = ChatBox::new(
            Bounds::new(anchors.chatbox_x, anchors.chatbox_y, CHATBOX_W, CHATBOX_H),
            Color::RGBA(10, 10, 30, 180),
            Padding::uniform(4),
        );
        self.last_synced_log_len = 0;
        self.pending_exit = None;
        self.certificate_mismatch = None;
        self.cert_dialog = None;
        self.announcement_window = None;
        self.ctrl_held = false;
        self.shift_held = false;
        self.alt_held = false;
        self.mouse_ctrl_held = false;
        self.mouse_shift_held = false;
        self.mouse_alt_held = false;
        self.high_mouse_button_state = 0;
        self.lb_held = false;
        self.rb_held = false;
        self.skill_scroll = 0;
        self.inv_scroll = 0;
        self.mouse_x = 0;
        self.mouse_y = 0;
        self.stat_raised = [0; 108];
        self.stat_points_used = 0;
        self.minimap_xmap.fill(0);
        self.minimap_last_xy = None;
        self.look_step = 0;
        self.last_look_tick = 0;
        self.autoloot_visited.clear();
        self.pending_skill_assignment = None;
        self.active_profile_character = None;
        self.pending_tick_batches.clear();
        self.sim_ticker = 0;
        self.tick_scheduler.reset(Instant::now());
        self.world_interpolator.reset();
        self.vcursor_x = TARGET_WIDTH_INT as f32 / 2.0;
        self.vcursor_y = TARGET_HEIGHT_INT as f32 / 2.0;
        self.left_stick_x = 0;
        self.left_stick_y = 0;
        self.cancel_network_test();
        self.log_upload_rx = None;

        app_state.settings.spell_effects_enabled = true;
        app_state.settings.character.key_bindings = KeyBindings::default();
        app_state.settings.master_volume = 1.0;

        let login_target = match app_state.api.login_target.clone() {
            Some(t) => t,
            None => {
                log::error!("GameScene on_enter: no login_target set");
                self.pending_exit = Some("No login target".to_owned());
                return;
            }
        };

        log::info!(
            "Using profile JSON at {} (next to log file: {})",
            preferences::profile_file_path().display(),
            preferences::log_file_path().display()
        );

        if let Err(err) = self.start_game_network_session(app_state) {
            log::error!(
                "GameScene on_enter: failed to start network session: {}",
                err
            );
            self.pending_exit = Some(err);
            return;
        }

        let identity = CharacterIdentity {
            id: login_target.character_id,
            name: login_target.character_name,
            account_username: app_state.api.username.clone(),
        };
        self.apply_loaded_profile(app_state, &identity);
        self.active_profile_character = Some(identity);
    }

    /// Clean up: persist the active profile and shut down the network connection.
    fn on_exit(&mut self, app_state: &mut AppState<'_>) {
        self.save_active_profile(app_state);
        set_ui_scale(UI_SCALE_DEFAULT);
        self.cancel_network_test();
        self.pending_tick_batches.clear();
        self.sim_ticker = 0;
        self.world_interpolator.reset();

        if let Some(mut net) = app_state.network.take() {
            net.shutdown();
        }
        app_state.api.login_target = None;
        app_state.player_state = None;
        self.weather.reset();
    }

    /// Dispatch SDL2 events to the appropriate handler.
    ///
    /// Escape toggles the options overlay. Modifier keys are tracked for
    /// shift/ctrl/alt click behaviour. When the escape menu is open all
    /// gameplay input is suppressed.
    ///
    /// # Arguments
    ///
    /// * `app_state` - Shared application state.
    /// * `event` - The SDL2 event to handle.
    ///
    /// # Returns
    ///
    /// `Some(SceneType)` to trigger a scene transition, or `None` to stay.
    fn handle_event(&mut self, app_state: &mut AppState<'_>, event: &Event) -> Option<SceneType> {
        self.sync_ui_scale(app_state.settings.ui_scale);
        // Window close button: ask for confirmation like the in-game Quit button.
        if let Event::Quit { .. } = event {
            self.settings_panel.show_quit_confirm();
            return None;
        }

        // --- Escape key: close active menus, or open Settings when idle ---
        if let Event::KeyDown {
            keycode: Some(Keycode::Escape),
            ..
        } = event
        {
            self.handle_escape_key(app_state);
            return None;
        }

        // --- Modifier key tracking: always processed so state stays correct ---
        match event {
            Event::KeyDown {
                keycode: Some(kc), ..
            } => match *kc {
                Keycode::LCtrl | Keycode::RCtrl => {
                    self.ctrl_held = true;
                    return None;
                }
                Keycode::LShift | Keycode::RShift => {
                    self.shift_held = true;
                    return None;
                }
                Keycode::LAlt | Keycode::RAlt => {
                    self.alt_held = true;
                    return None;
                }
                _ => {}
            },
            Event::KeyUp {
                keycode: Some(kc), ..
            } => match *kc {
                Keycode::LCtrl | Keycode::RCtrl => {
                    self.ctrl_held = false;
                    return None;
                }
                Keycode::LShift | Keycode::RShift => {
                    self.shift_held = false;
                    return None;
                }
                Keycode::LAlt | Keycode::RAlt => {
                    self.alt_held = false;
                    return None;
                }
                _ => {}
            },
            Event::MouseMotion { x, y, .. } => {
                self.mouse_x = *x;
                self.mouse_y = *y;
            }
            _ => {}
        }

        match event {
            Event::MouseButtonDown { mouse_btn, .. } => {
                if let Some(button) = ExtraMouseButton::from_sdl2(*mouse_btn) {
                    let (consumed, scene_change) =
                        self.handle_extra_mouse_button_event(app_state, button, true);
                    if consumed {
                        return scene_change;
                    }
                }
            }
            Event::MouseButtonUp { mouse_btn, .. } => {
                if let Some(button) = ExtraMouseButton::from_sdl2(*mouse_btn) {
                    let (consumed, scene_change) =
                        self.handle_extra_mouse_button_event(app_state, button, false);
                    if consumed {
                        return scene_change;
                    }
                }
            }
            _ => {}
        }

        // --- UI widget stack ---
        let mut ui_consumed = false;
        if let Some(ui_event) = ui::sdl_to_ui_event(
            event,
            self.mouse_x,
            self.mouse_y,
            self.effective_key_modifiers(),
        ) {
            let ui_event = scale_ui_event(ui_event);
            match self.handle_ui_widget_events(app_state, &ui_event) {
                net_events::UiHandleResult::SceneChange(sc) => return Some(sc),
                net_events::UiHandleResult::Consumed => {
                    ui_consumed = true;
                }
                net_events::UiHandleResult::NotConsumed => {}
            }
            self.sync_ui_scale(app_state.settings.ui_scale);
        }

        // --- Keyboard bindings (suppressed while typing in a text field, unless modifiers are held) ---
        if let Event::KeyDown {
            keycode: Some(kc),
            keymod,
            ..
        } = event
        {
            let mods = KeyModifiers::from_sdl2(*keymod);
            let has_modifier = mods.ctrl || mods.alt;
            if (has_modifier || !self.text_entry_focused())
                && let Some(action) = app_state
                    .settings
                    .character
                    .key_bindings
                    .action_for_key(*kc, mods)
            {
                match action {
                    KeybindAction::ToggleSkills => self.skills_panel.toggle(),
                    KeybindAction::ToggleInventory => self.inventory_panel.toggle(),
                    KeybindAction::ToggleMinimap => self.minimap_widget.toggle(),
                    KeybindAction::ToggleJournal => self.journal_panel.toggle(),
                    KeybindAction::ToggleTalents => self.talent_panel.toggle(),
                }
                return None;
            }
        }

        // --- Controller events ---
        if matches!(
            event,
            Event::ControllerButtonDown { .. }
                | Event::ControllerButtonUp { .. }
                | Event::ControllerAxisMotion { .. }
        ) {
            return self.handle_controller_event(app_state, event);
        }

        // --- Num0-9 hotkeys ---
        if let Event::KeyDown {
            keycode: Some(kc), ..
        } = event
            && matches!(
                *kc,
                Keycode::Num0
                    | Keycode::Num1
                    | Keycode::Num2
                    | Keycode::Num3
                    | Keycode::Num4
                    | Keycode::Num5
                    | Keycode::Num6
                    | Keycode::Num7
                    | Keycode::Num8
                    | Keycode::Num9
            )
        {
            self.handle_num_hotkey(app_state, *kc);
            return None;
        }

        // --- Mouse world interactions ---
        if !ui_consumed
            && let Event::MouseButtonUp {
                mouse_btn, x, y, ..
            } = event
        {
            return self.handle_world_click(app_state, *mouse_btn, *x, *y);
        }

        None
    }

    /// Process pending network events and advance the auto-look timer.
    ///
    /// # Returns
    ///
    /// `Some(SceneType)` if a disconnect or exit was signalled, otherwise `None`.
    fn update(&mut self, app_state: &mut AppState<'_>, dt: Duration) -> Option<SceneType> {
        if let Some(scene) = self.poll_high_index_mouse_buttons(app_state) {
            return Some(scene);
        }
        self.chat_box
            .set_auto_hide(app_state.settings.chat_auto_hide);
        self.chat_box.update(dt);
        self.weapon_armor_panel.update(dt);
        self.skills_panel.update(dt);
        self.inventory_panel.update(dt);
        self.settings_panel.update(dt);
        self.talent_panel.update(dt);
        // Keep read-only settings panel values current each frame.
        if self.settings_panel.is_visible() {
            let rtt = app_state.network.as_ref().and_then(|net| net.last_rtt_ms);
            self.settings_panel.update_ping(rtt);
            self.settings_panel.update_profiler_label(
                self.perf_profiler.is_active(),
                if self.perf_profiler.is_active() {
                    Some(self.perf_profiler.remaining_secs())
                } else {
                    None
                },
            );
        }
        self.mode_button.update(dt);
        self.shop_panel.update(dt);
        if let Some(lines) = self.perf_profiler.check_expired()
            && let Some(ps) = app_state.player_state.as_mut()
        {
            for line in lines {
                ps.tlog(1, line);
            }
        }
        self.poll_network_test_result(app_state);
        self.poll_log_upload_result(app_state);

        self.sync_ui_scale(app_state.settings.ui_scale);

        // --- Right-side HUD button fade ---
        {
            let dt_secs = dt.as_secs_f32();
            let (ui_mx, _) = world_to_ui_point(self.mouse_x, self.mouse_y);
            if ui_mx > ui_width() as i32 - HUD_FADE_ZONE_WIDTH {
                self.hud_btn_idle_elapsed = 0.0;
                self.hud_btn_fade_t = (self.hud_btn_fade_t + dt_secs / HUD_FADE_IN_SECS).min(1.0);
            } else {
                self.hud_btn_idle_elapsed += dt_secs;
                if self.hud_btn_idle_elapsed >= HUD_FADE_OUT_DELAY_SECS {
                    self.hud_btn_fade_t =
                        (self.hud_btn_fade_t - dt_secs / HUD_FADE_OUT_SECS).max(0.0);
                }
            }
            let alpha = (self.hud_btn_fade_t * 255.0) as u8;
            self.hud_buttons.set_alpha(alpha);
            if self.minimap_widget.is_visible() {
                self.hud_buttons.set_panel_alpha(HudPanel::Minimap, 255);
            }
            self.mode_button.set_alpha(alpha);
        }

        // Sync controller mode from the central AppState flag.
        self.controller_mode = app_state.controller_active;

        // --- Virtual cursor movement (controller mode) ---
        // Suppress cursor movement while the on-screen keyboard, settings
        // panel, shop overlay, or skill picker popup is visible so the left
        // stick doesn't drift the crosshair underneath modal overlays.
        let modal_ui_open = self.keyboard.is_visible()
            || self.settings_panel.is_visible()
            || self.shop_panel.is_visible()
            || self.skill_picker.is_visible();
        if self.controller_mode && !modal_ui_open {
            const DEADZONE: f32 = 8000.0;
            const MAX_AXIS: f32 = 32767.0;
            const CURSOR_SPEED: f32 = 300.0; // pixels per second

            let dt_secs = dt.as_secs_f32();

            let raw_x = f32::from(self.left_stick_x);
            let raw_y = f32::from(self.left_stick_y);

            let norm_x = if raw_x.abs() > DEADZONE {
                ((raw_x.abs() - DEADZONE) / (MAX_AXIS - DEADZONE))
                    .min(1.0)
                    .copysign(raw_x)
            } else {
                0.0
            };
            let norm_y = if raw_y.abs() > DEADZONE {
                ((raw_y.abs() - DEADZONE) / (MAX_AXIS - DEADZONE))
                    .min(1.0)
                    .copysign(raw_y)
            } else {
                0.0
            };

            self.vcursor_x += norm_x * CURSOR_SPEED * dt_secs;
            self.vcursor_y += norm_y * CURSOR_SPEED * dt_secs;

            // Clamp to viewport
            self.vcursor_x = self.vcursor_x.clamp(0.0, TARGET_WIDTH_INT as f32 - 1.0);
            self.vcursor_y = self.vcursor_y.clamp(0.0, TARGET_HEIGHT_INT as f32 - 1.0);

            // Override mouse_x/mouse_y so all existing consumers use the virtual cursor
            self.mouse_x = self.vcursor_x as i32;
            self.mouse_y = self.vcursor_y as i32;

            // Dispatch a synthetic MouseMove so widgets see hover state
            // changes from the virtual cursor (left stick) just like they
            // would from a real mouse.
            let (ux, uy) = world_to_ui_point(self.mouse_x, self.mouse_y);
            let synthetic_move = UiEvent::MouseMove { x: ux, y: uy };
            // A MouseMove is not expected to trigger a scene change, but
            // handle it defensively without returning early — the rest of
            // update() (network processing, L3 hold, etc.) must still run.
            self.handle_ui_widget_events(app_state, &synthetic_move);

            // Sync modifier flags from bumpers so that helper text,
            // hover highlights, and tile snapping work with the controller
            // the same way they do with keyboard Shift/Ctrl.
            self.shift_held = self.lb_held;
            self.ctrl_held = self.rb_held;
        }

        // --- Right-stick navigation (controller mode) ---
        if self.controller_mode {
            self.right_stick_cooldown = (self.right_stick_cooldown - dt.as_secs_f32()).max(0.0);

            const RS_DEADZONE: f32 = 8000.0;
            if self.skill_picker.is_visible() {
                let rs_y = f32::from(self.right_stick_y);
                if self.right_stick_cooldown <= 0.0 && rs_y.abs() > RS_DEADZONE {
                    self.skill_picker
                        .controller_move_selection(if rs_y > 0.0 { 1 } else { -1 });
                    self.right_stick_cooldown = 0.2;
                }
            } else {
                use crate::ui::hud::skill_bar::TOP_CELLS;

                let rs_x = f32::from(self.right_stick_x);

                if self.right_stick_cooldown <= 0.0 && rs_x.abs() > RS_DEADZONE {
                    let current = self.skill_bar.controller_selected_slot();
                    let next = if rs_x > 0.0 {
                        // Right → advance (wrap 12 → 0)
                        Some(current.map_or(0, |s| (s + 1) % TOP_CELLS))
                    } else {
                        // Left → retreat (wrap 0 → 12)
                        Some(current.map_or(TOP_CELLS - 1, |s| {
                            if s == 0 { TOP_CELLS - 1 } else { s - 1 }
                        }))
                    };
                    self.skill_bar.set_controller_selected_slot(next);
                    self.right_stick_cooldown = 0.2;
                }
            }
        }

        // --- L3 hold detection: look at nearest character ---
        if self.controller_mode
            && let Some(pressed_at) = self.l3_pressed_at
        {
            const L3_HOLD_THRESHOLD: Duration = Duration::from_millis(500);
            if pressed_at.elapsed() >= L3_HOLD_THRESHOLD {
                self.l3_pressed_at = None; // consumed
                if let Some(ps) = app_state.player_state.as_ref() {
                    let (cam_xoff, cam_yoff) = self.camera_offsets(ps);
                    if let Some((mx, my)) =
                        Self::screen_to_map_tile(self.mouse_x, self.mouse_y, cam_xoff, cam_yoff)
                    {
                        use mag_core::constants::ISCHAR;
                        if let Some((sx, sy)) = Self::nearest_tile_with_flag(ps, mx, my, ISCHAR) {
                            let tile = ps.map().tile_at_xy(sx, sy);
                            let target_cn = tile.map(|t| u32::from(t.ch_nr)).unwrap_or(0);
                            if target_cn != 0
                                && let Some(net) = app_state.network.as_ref()
                            {
                                self.play_click_sound(app_state);
                                net.send(ClientCommand::new_look(target_cn));
                            }
                        }
                    }
                }
            }
        }

        // Create the cert dialog widget when a mismatch is first detected.
        if let Some(m) = &self.certificate_mismatch
            && self.cert_dialog.is_none()
        {
            self.cert_dialog = Some(CertDialog::new(
                &m.host,
                &m.expected_fingerprint,
                &m.received_fingerprint,
            ));
        }

        let mut scene = self.process_network_events(app_state);
        if scene.is_none() {
            self.apply_due_ticks(app_state);
            if let Some(ps) = app_state.player_state.as_mut()
                && ps.take_exit_requested_reason().is_some()
            {
                scene = Some(SceneType::CharacterSelection);
            }
        }
        if scene.is_none() {
            if let Some(ps) = app_state.player_state.as_mut()
                && !Self::is_selected_visible(ps)
            {
                ps.clear_selected_char();
            }

            let tick_now = app_state
                .network
                .as_ref()
                .map(|net| net.client_ticker)
                .unwrap_or(0);
            if tick_now != self.last_look_tick {
                self.last_look_tick = tick_now;
                self.maybe_send_autolook_and_shop_refresh(app_state);
                self.maybe_send_autoloot_graves(app_state);
            }
        }
        scene
    }

    /// Render the isometric world, all HUD panels, and overlay effects.
    fn render_world(
        &mut self,
        app_state: &mut AppState<'_>,
        canvas: &mut Canvas<Window>,
    ) -> Result<(), String> {
        self.sync_ui_scale(app_state.settings.ui_scale);
        canvas.set_draw_color(Color::RGB(0, 0, 0));
        canvas.clear();
        self.world_interpolator
            .set_render_scale(app_state.render_scale);

        // Sync new log messages from PlayerState into the ChatBox before rendering.
        if let Some(ps) = app_state.player_state.as_ref() {
            self.sync_chat_messages(ps);
        }
        if let Some(skills) = app_state
            .player_state
            .as_ref()
            .map(|ps| ps.character_info().skill)
        {
            self.normalize_replacement_skill_keybinds(app_state, &skills);
        }

        self.perf_profiler.begin_frame();

        // Split borrow: gfx_cache (mut) and player_state (ref) are separate fields.
        let AppState {
            ref mut gfx_cache,
            ref mut text_engine,
            ref player_state,
            ref settings,
            ..
        } = *app_state;

        let Some(ps) = player_state.as_ref() else {
            self.perf_profiler.end_frame();
            return Ok(());
        };

        // 1. World tiles (two-pass painter order)
        let shadows_on = settings.shadows_enabled;
        let effects_on = settings.spell_effects_enabled;

        // Advance weather state up-front so its shake offset is available to
        // the world camera below. Rendering the weather overlay still happens
        // *after* the world pass so particles/tints layer on top.
        self.weather
            .set_intensity_scale(settings.weather_intensity.clamp(0.0, 1.0));
        if settings.weather_enabled {
            let center = ps.map().tile_at_xy(TILEX / 2, TILEY / 2);
            let is_indoors = center.is_some_and(|t| (t.flags2 & MF_INDOORS) != 0);
            self.weather.update_auto(
                TARGET_WIDTH_INT as i32,
                TARGET_HEIGHT_INT as i32,
                is_indoors,
                center.map(|t| (t.x, t.y)),
            );
        } else {
            // Pause (not reset) so re-enabling resumes the same effect; the
            // server only re-sends when the resolved state changes.
            self.weather.pause();
        }
        let camera_shake = if settings.weather_enabled {
            self.weather.shake_offset()
        } else {
            (0, 0)
        };

        self.perf_profiler.begin_sample(PerfLabel::DrawWorld);
        self.draw_world(
            canvas,
            gfx_cache,
            ps,
            shadows_on,
            effects_on,
            settings.show_names,
            settings.show_proz,
            settings.show_danger_glyphs,
            settings.hide,
            settings.lighting_mode,
            camera_shake,
        )?;
        self.perf_profiler.end_sample(PerfLabel::DrawWorld);

        // 1b. Weather / ambient overlay (rendered above world tiles, below HUD).
        self.perf_profiler.begin_sample(PerfLabel::DrawWeather);
        if settings.weather_enabled {
            self.weather.render_post_world(canvas)?;
        }
        self.perf_profiler.end_sample(PerfLabel::DrawWeather);

        // Switch canvas & font DPI scale into the decoupled UI coordinate
        // space (`(TARGET_WIDTH / ui_scale) × (TARGET_HEIGHT / ui_scale)`)
        // so HUD elements render at higher resolution over the 960×540 world.
        let active_ui_scale = ui_scale();
        let (prev_scale_x, prev_scale_y) = canvas.scale();
        let prev_dpi_scale = text_engine.dpi_scale();
        let _ = canvas.set_scale(
            prev_scale_x * active_ui_scale,
            prev_scale_y * active_ui_scale,
        );
        text_engine.set_dpi_scale(prev_dpi_scale * active_ui_scale);

        let hud_result = (|| -> Result<(), String> {
            // 5. Chat log + input line (via ChatBox widget)
            self.perf_profiler.begin_sample(PerfLabel::DrawChat);
            {
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                self.chat_box.render(&mut ctx)?;
                self.keyboard.render(&mut ctx)?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawChat);

            // 5a. Rank sigil + status panel (WV/AV)
            self.perf_profiler
                .begin_sample(PerfLabel::SyncAndDrawStatus);
            {
                if let Some(ps) = player_state.as_ref() {
                    let ci = ps.character_info();
                    let rank_index = ranks::points2rank(ci.points_tot as u32);
                    self.rank_sigil.sync(rank_index as usize);
                    self.weapon_armor_panel.sync(ci.weapon, ci.armor);
                    let wap = self.weapon_armor_panel.bounds();
                    self.spell_effect_icons.negative_right_x = wap.x + wap.width as i32;
                    self.rank_progress_line.sync(ci.points_tot as u32);
                    self.mode_button.sync(ci.mode);
                    self.vitality_bars.sync(
                        ci.a_hp,
                        i32::from(ci.hp[5]),
                        ci.a_end,
                        i32::from(ci.end[5]),
                        ci.a_mana,
                        i32::from(ci.mana[5]),
                    );
                    self.spell_effect_icons.sync(
                        &ci.spell,
                        &ci.active,
                        &ci.spell_type,
                        &ci.spell_power,
                    );
                    use crate::ui::hud::skills_panel::{SkillsPanel as SP, SkillsPanelData};
                    let sorted = SP::build_sorted_skills(&ci.skill);
                    self.skills_panel.update_data(SkillsPanelData {
                        attrib: ci.attrib,
                        hp: ci.hp,
                        end: ci.end,
                        mana: ci.mana,
                        skill: ci.skill,
                        points: ci.points,
                        sorted_skills: sorted,
                    });
                    self.talent_panel
                        .sync_state(*ps.talents(), class_from_kindred(ci.kindred));
                    let (active_rune, rune_cooldown_remaining_ticks) = ps.rune_state();
                    self.talent_panel
                        .sync_rune_state(active_rune, rune_cooldown_remaining_ticks);
                    self.hud_buttons.set_talent_points_badge(
                        mag_core::talent_trees::available_talent_points(ps.talents()),
                    );
                    use crate::ui::hud::journal_panel::JournalPanelData;
                    self.journal_panel.update_data(JournalPanelData {
                        completion: *ps.completion(),
                    });
                    use crate::ui::hud::inventory_panel::InventoryPanelData;
                    self.inventory_panel.update_data(InventoryPanelData {
                        items: ci.item,
                        items_p: ci.item_p,
                        item_counts: ci.item_count,
                        worn: ci.worn,
                        worn_p: ci.worn_p,
                        citem: ci.citem,
                        citem_p: ci.citem_p,
                        gold: ci.gold,
                        selected_char: ps.selected_char(),
                        shift_held: self.effective_shift_held(),
                    });

                    // Skill bar: keybinds for the 11 assignable skill slots.
                    {
                        use crate::preferences::NUMBER_OF_KEYBINDS;
                        use crate::ui::hud::skill_bar::SkillBarData;
                        let mut keybinds = [None; NUMBER_OF_KEYBINDS];
                        keybinds.copy_from_slice(
                            &settings.character.skill_keybinds[..NUMBER_OF_KEYBINDS],
                        );
                        let mut secondary_keybinds = [None; NUMBER_OF_KEYBINDS];
                        secondary_keybinds.copy_from_slice(
                            &settings.character.skill_keybinds_secondary[..NUMBER_OF_KEYBINDS],
                        );
                        let show_secondary =
                            self.effective_shift_held() || (self.controller_mode && self.lt_held);
                        self.skill_bar.update_data(SkillBarData {
                            keybinds,
                            secondary_keybinds,
                            show_secondary,
                        });
                    }

                    // Update minimap xmap buffer, then push viewport pixels to the widget.
                    if let Some((cx, cy)) = self.update_minimap_xmap(gfx_cache, ps) {
                        self.minimap_widget
                            .update_viewport(&self.minimap_xmap, cx, cy);
                    }
                }
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                if self.rank_sigil.is_visible() {
                    self.rank_sigil.render(&mut ctx)?;
                }
                self.weapon_armor_panel.render(&mut ctx)?;
                self.vitality_bars.render(&mut ctx)?;
                self.spell_effect_icons.render(&mut ctx)?;
            }
            self.perf_profiler.end_sample(PerfLabel::SyncAndDrawStatus);

            // 5b. HUD panels + button bar (rendered after chat, before legacy HUD)
            self.perf_profiler.begin_sample(PerfLabel::DrawHudPanels);
            {
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                if settings.show_helper_window {
                    self.helper_window.render(&mut ctx)?;
                }
                self.skills_panel.render(&mut ctx)?;
                self.inventory_panel.render(&mut ctx)?;
                self.settings_panel.render(&mut ctx)?;
                self.hud_buttons.render(&mut ctx)?;
                self.minimap_widget.render(&mut ctx)?;
                self.mode_button.render(&mut ctx)?;
                self.sync_quest_log(ps);
                self.compass.set_player_position(
                    ps.map()
                        .tile_at_xy(TILEX / 2, TILEY / 2)
                        .map(|t| (t.x, t.y)),
                );
                self.compass.render(&mut ctx)?;
                self.skill_bar.render(&mut ctx)?;
                self.helper_toggle_button.render(&mut ctx)?;
                self.weapon_armor_panel.render(&mut ctx)?;
                self.rank_progress_line.render(&mut ctx)?;
                // The talent panel is taller than the other HUD panels and
                // overlaps the skill bar, so it is drawn after the legacy HUD
                // chrome to keep its description box visible.
                self.talent_panel.render(&mut ctx)?;
                self.journal_panel.render(&mut ctx)?;
                self.skill_picker.render(&mut ctx)?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawHudPanels);

            // 5c-ii. Look panel (center-right, when look target is visible)
            self.perf_profiler.begin_sample(PerfLabel::DrawLookPanel);
            if let Some(ps) = player_state.as_ref() {
                self.look_panel.sync(ps);
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                self.look_panel.render(&mut ctx)?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawLookPanel);

            // 5d. Shop/depot/grave overlay (centered, when active)
            self.perf_profiler.begin_sample(PerfLabel::DrawShopPanel);
            {
                use crate::ui::hud::shop_panel::ShopPanelData;
                if let Some(ps) = player_state.as_ref() {
                    let shop = ps.shop_target();
                    let mut items = [0u16; 62];
                    let mut prices = [0u32; 62];
                    let mut counts = [0u16; 62];
                    for i in 0..62 {
                        items[i] = shop.item(i);
                        prices[i] = shop.price(i);
                        counts[i] = shop.count(i);
                    }
                    self.shop_panel.update_data(ShopPanelData {
                        items,
                        prices,
                        counts,
                        pl_price: shop.pl_price(),
                        shop_nr: shop.nr(),
                        citem: ps.character_info().citem,
                        visible: ps.should_show_shop(),
                        is_grave: ps.shop_is_grave(),
                        depot_active_tab: ps.depot_active_tab(),
                        depot_unlocked_tabs: ps.depot_unlocked_tabs(),
                        depot_bank_balance: ps.depot_bank_balance(),
                        player_gold: ps.character_info().gold,
                    });
                }
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                self.shop_panel.render(&mut ctx)?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawShopPanel);

            // 5e. Carried item (always drawn, even when inventory panel is hidden)
            self.perf_profiler.begin_sample(PerfLabel::DrawCarriedItem);
            if let Some(ps) = player_state.as_ref() {
                self.draw_carried_item(canvas, gfx_cache, ps)?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawCarriedItem);

            // 5e-ii. Controller cursor (crosshair drawn when controller mode is active
            // and no modal panel is open)
            if self.controller_mode
                && !self.settings_panel.is_visible()
                && !self.shop_panel.is_visible()
                && !self.skill_picker.is_visible()
            {
                self.draw_controller_cursor(canvas)?;
            }

            // 5f. Context-sensitive helper text near the cursor
            self.perf_profiler.begin_sample(PerfLabel::DrawHelperText);
            if let Some(ps) = player_state.as_ref() {
                self.draw_helper_text(
                    canvas,
                    gfx_cache,
                    ps,
                    settings.show_helper_text,
                    settings.show_positions,
                    settings.show_helper_window,
                    &settings.character.key_bindings,
                )?;
            }
            self.perf_profiler.end_sample(PerfLabel::DrawHelperText);

            self.perf_profiler.end_frame();

            // Render cert dialog as final overlay.
            {
                let mut ctx = RenderContext {
                    canvas,
                    gfx: gfx_cache,
                    text: text_engine,
                };
                if let Some(ref mut window) = self.announcement_window {
                    window.render(&mut ctx)?;
                }
                if let Some(ref mut dialog) = self.cert_dialog {
                    dialog.render(&mut ctx)?;
                }
            }

            Ok(())
        })();

        let _ = canvas.set_scale(prev_scale_x, prev_scale_y);
        text_engine.set_dpi_scale(prev_dpi_scale);
        hud_result
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GameScene, HELPER_TEXT_CURSOR_FLIP_GAP_Y, HELPER_TEXT_CURSOR_GAP_X,
        HELPER_TEXT_CURSOR_GAP_Y, HELPER_TEXT_SCREEN_MARGIN, MAX_CLIENT_LOG_UPLOAD_BYTES,
        NETWORK_TEST_CLIENT_PAYLOAD_BYTES, base64_encoded_len, build_network_test_client_payload,
        classify_network_quality, compress_log_for_upload, estimate_jitter_ms, helper_text_origin,
        network_test_server_payload_bytes, newest_log_slice_for_upload,
        normalize_replacement_skill_keybind_arrays, read_client_log_history,
    };
    use flate2::read::GzDecoder;
    use mag_core::skills::{
        SK_BLAST, SK_CONTAGION, SK_CURSE, SK_ICE_STUN, SK_LAVA_BLAST, SK_STUN, SkillIndex,
    };
    use std::io::Read;

    const SCREEN_W: i32 = 800;
    const SCREEN_H: i32 = 600;

    fn empty_skill_rows() -> [[u16; SkillIndex::MaxIndex as usize]; 100] {
        [[0; SkillIndex::MaxIndex as usize]; 100]
    }

    #[test]
    fn helper_text_default_anchor_in_center() {
        let (x, y) = helper_text_origin(400, 300, 60, 20, SCREEN_W, SCREEN_H);
        assert_eq!(x, 400 + HELPER_TEXT_CURSOR_GAP_X);
        assert_eq!(y, 300 + HELPER_TEXT_CURSOR_GAP_Y);
    }

    #[test]
    fn helper_text_flips_left_near_right_edge() {
        let cursor_x = SCREEN_W - 20;
        let text_w = 120;
        let (x, _) = helper_text_origin(cursor_x, 100, text_w, 20, SCREEN_W, SCREEN_H);
        assert_eq!(x, cursor_x - HELPER_TEXT_CURSOR_GAP_X - text_w);
    }

    #[test]
    fn helper_text_flips_above_near_bottom_edge() {
        let cursor_y = SCREEN_H - 10;
        let text_h = 30;
        let (_, y) = helper_text_origin(100, cursor_y, 60, text_h, SCREEN_W, SCREEN_H);
        assert_eq!(y, cursor_y - HELPER_TEXT_CURSOR_FLIP_GAP_Y - text_h);
    }

    #[test]
    fn helper_text_clamps_when_larger_than_either_side() {
        // Cursor near right edge with a tooltip wider than the space to its
        // left after flipping — the clamp keeps it within the margin.
        let text_w = SCREEN_W; // wider than the screen
        let (x, _) = helper_text_origin(SCREEN_W - 10, 100, text_w, 20, SCREEN_W, SCREEN_H);
        assert_eq!(x, HELPER_TEXT_SCREEN_MARGIN);
    }

    #[test]
    fn effective_modifiers_include_mouse_held_state() {
        let mut scene = GameScene::new();

        scene.mouse_ctrl_held = true;
        scene.mouse_shift_held = true;
        let modifiers = scene.effective_key_modifiers();

        assert!(scene.effective_ctrl_held());
        assert!(scene.effective_shift_held());
        assert!(modifiers.ctrl);
        assert!(modifiers.shift);
        assert!(!modifiers.alt);

        scene.mouse_ctrl_held = false;
        scene.ctrl_held = true;
        assert!(scene.effective_ctrl_held());
    }

    #[test]
    fn lava_blast_keybind_normalization_rewrites_blast_when_replacement_is_learned() {
        let mut primary = [None; 10];
        let mut secondary = [None; 10];
        primary[0] = Some(SK_BLAST);
        secondary[1] = Some(SK_BLAST);
        let mut skills = empty_skill_rows();
        skills[SK_LAVA_BLAST][SkillIndex::BaseValue as usize] = 4;

        let changed =
            normalize_replacement_skill_keybind_arrays(&mut primary, &mut secondary, &skills);

        assert!(changed);
        assert_eq!(primary[0], Some(SK_LAVA_BLAST));
        assert_eq!(secondary[1], Some(SK_LAVA_BLAST));
    }

    #[test]
    fn lava_blast_keybind_normalization_rewrites_back_after_reset() {
        let mut primary = [None; 10];
        let mut secondary = [None; 10];
        primary[0] = Some(SK_LAVA_BLAST);
        secondary[1] = Some(SK_LAVA_BLAST);
        let mut skills = empty_skill_rows();
        skills[SK_BLAST][SkillIndex::BaseValue as usize] = 4;

        let changed =
            normalize_replacement_skill_keybind_arrays(&mut primary, &mut secondary, &skills);

        assert!(changed);
        assert_eq!(primary[0], Some(SK_BLAST));
        assert_eq!(secondary[1], Some(SK_BLAST));
    }

    #[test]
    fn contagion_keybind_normalization_rewrites_curse_when_replacement_is_learned() {
        let mut primary = [None; 10];
        let mut secondary = [None; 10];
        primary[0] = Some(SK_CURSE);
        secondary[1] = Some(SK_CURSE);
        let mut skills = empty_skill_rows();
        skills[SK_CONTAGION][SkillIndex::BaseValue as usize] = 4;

        let changed =
            normalize_replacement_skill_keybind_arrays(&mut primary, &mut secondary, &skills);

        assert!(changed);
        assert_eq!(primary[0], Some(SK_CONTAGION));
        assert_eq!(secondary[1], Some(SK_CONTAGION));
    }

    #[test]
    fn contagion_keybind_normalization_rewrites_back_after_reset() {
        let mut primary = [None; 10];
        let mut secondary = [None; 10];
        primary[0] = Some(SK_CONTAGION);
        secondary[1] = Some(SK_CONTAGION);
        let mut skills = empty_skill_rows();
        skills[SK_CURSE][SkillIndex::BaseValue as usize] = 4;

        let changed =
            normalize_replacement_skill_keybind_arrays(&mut primary, &mut secondary, &skills);

        assert!(changed);
        assert_eq!(primary[0], Some(SK_CURSE));
        assert_eq!(secondary[1], Some(SK_CURSE));
    }

    #[test]
    fn ice_stun_keybind_normalization_rewrites_stun_when_replacement_is_learned() {
        let mut primary = [None; 10];
        let mut secondary = [None; 10];
        primary[2] = Some(SK_STUN);
        secondary[3] = Some(SK_STUN);
        let mut skills = empty_skill_rows();
        skills[SK_ICE_STUN][SkillIndex::BaseValue as usize] = 4;

        let changed =
            normalize_replacement_skill_keybind_arrays(&mut primary, &mut secondary, &skills);

        assert!(changed);
        assert_eq!(primary[2], Some(SK_ICE_STUN));
        assert_eq!(secondary[3], Some(SK_ICE_STUN));
    }

    #[test]
    fn jitter_estimate_uses_average_delta() {
        assert_eq!(estimate_jitter_ms(&[100, 110, 90, 120]), Some(20));
        assert_eq!(estimate_jitter_ms(&[100]), None);
    }

    #[test]
    fn quality_classification_respects_latency_and_failures() {
        assert_eq!(classify_network_quality(Some(90), 0, 20), "Good");
        assert_eq!(classify_network_quality(Some(90), 2, 20), "Fair");
        assert_eq!(classify_network_quality(Some(260), 0, 20), "Poor");
        assert_eq!(classify_network_quality(Some(90), 5, 20), "Poor");
    }

    #[test]
    fn network_test_payload_profile_matches_protocol_shape() {
        let payload = build_network_test_client_payload(12);
        assert_eq!(payload.len(), NETWORK_TEST_CLIENT_PAYLOAD_BYTES);
        assert_eq!(
            payload[0],
            mag_core::client_commands::ClientCommandType::Ping as u8
        );
        assert_eq!(network_test_server_payload_bytes(0), 2);
        assert_eq!(network_test_server_payload_bytes(1), 18);
        assert_eq!(network_test_server_payload_bytes(2), 31);
        assert_eq!(network_test_server_payload_bytes(3), 50);
        assert_eq!(network_test_server_payload_bytes(4), 2);
    }

    #[test]
    fn compress_log_for_upload_keeps_small_logs_intact() {
        let log = b"hello\nworld\n".repeat(128);

        let (compressed, retained_bytes) = compress_log_for_upload(&log).unwrap();

        assert_eq!(retained_bytes, log.len());
        assert!(!compressed.is_empty());
        assert!(base64_encoded_len(compressed.len()) > 0);
    }

    #[test]
    fn compress_log_for_upload_trims_to_upload_window() {
        let log = vec![b'x'; MAX_CLIENT_LOG_UPLOAD_BYTES + 4096];

        let (_compressed, retained_bytes) = compress_log_for_upload(&log).unwrap();

        assert_eq!(retained_bytes, MAX_CLIENT_LOG_UPLOAD_BYTES);
    }

    #[test]
    fn newest_log_slice_for_upload_skips_partial_first_line() {
        let log = b"first line\nsecond line\nthird line\n";

        let (slice, retained_bytes) = newest_log_slice_for_upload(log, log.len() - 3);

        assert_eq!(slice, b"second line\nthird line\n");
        assert_eq!(retained_bytes, slice.len());
    }

    #[test]
    fn compress_log_for_upload_outputs_complete_first_line_after_trim() {
        let mut log = b"pan=0\n2026-05-02 full line\n2026-05-02 another line\n".to_vec();
        log.extend(vec![b'x'; MAX_CLIENT_LOG_UPLOAD_BYTES + 3 - log.len()]);

        let (compressed, _retained_bytes) = compress_log_for_upload(&log).unwrap();
        let mut decoded = String::new();
        GzDecoder::new(compressed.as_slice())
            .read_to_string(&mut decoded)
            .unwrap();

        assert!(decoded.starts_with("2026-05-02"));
        assert!(!decoded.starts_with("=0"));
    }

    #[test]
    fn read_client_log_history_orders_rotated_files_before_active_log() {
        let directory =
            std::env::temp_dir().join(format!("mag-client-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let active_path = directory.join("mag_client.log");
        std::fs::write(&active_path, b"active\n").unwrap();
        std::fs::write(directory.join("mag_client.log.0"), b"newest-rotated\n").unwrap();
        std::fs::write(directory.join("mag_client.log.1"), b"oldest-rotated\n").unwrap();

        let history = read_client_log_history(&active_path).unwrap();

        assert_eq!(history, b"oldest-rotated\nnewest-rotated\nactive\n");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn read_client_log_history_starts_on_whole_line_when_trimmed() {
        let directory =
            std::env::temp_dir().join(format!("mag-client-trim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let active_path = directory.join("mag_client.log");
        let mut active = b"ab\n".to_vec();
        active.extend(std::iter::repeat_n(b'c', MAX_CLIENT_LOG_UPLOAD_BYTES - 2));
        active.push(b'\n');
        std::fs::write(&active_path, &active).unwrap();
        std::fs::write(directory.join("mag_client.log.0"), b"older\n").unwrap();

        let history = read_client_log_history(&active_path).unwrap();

        assert_eq!(history, &active[3..]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn close_open_menus_on_escape_closes_all_hud_panels() {
        let mut scene = GameScene::new();
        assert!(!scene.close_open_menus_on_escape(None));

        scene.inventory_panel.toggle();
        scene.talent_panel.toggle();
        scene.journal_panel.toggle();
        scene.minimap_widget.toggle();
        assert!(scene.close_open_menus_on_escape(None));
        assert!(!scene.inventory_panel.is_visible());
        assert!(!scene.talent_panel.is_visible());
        assert!(!scene.journal_panel.is_visible());
        assert!(!scene.minimap_widget.is_visible());
        assert!(!scene.close_open_menus_on_escape(None));
    }
}
