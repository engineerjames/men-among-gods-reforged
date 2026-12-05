//! Plain-text system report (OS, hardware, displays, renderer, settings)
//! uploaded alongside the client log by "Send logs".
//!
//! The SDL/window part must be gathered on the main thread
//! ([`collect_sdl_report`]); the OS probes shell out to platform tools and
//! run on the upload worker ([`build_report`]).

use std::ffi::CStr;
use std::fmt::Write as _;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use chrono::{Local, SecondsFormat, Utc};
use sdl2::render::Canvas;
use sdl2::video::Window;

use crate::hosts;
use crate::state::AppState;

/// Data the main loop captures for a pending diagnostics upload.
pub struct DiagCapture {
    /// PNG bytes of the next rendered frame, or `None` if the capture failed.
    pub screenshot_png: Option<Vec<u8>>,
    /// SDL, display, renderer, and settings section from [`collect_sdl_report`].
    pub sdl_report: String,
}

/// Upper bound on how long one OS probe command may run.
const OS_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Environment variables that influence the client or SDL backend selection.
const ENV_VARS: &[&str] = &[
    "MAG_SERVER_IP",
    "MAG_API_URL",
    "MAG_BASE_URL",
    "SDL_VIDEODRIVER",
    "SDL_RENDER_DRIVER",
    "SDL_AUDIODRIVER",
    "SteamDeck",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "WAYLAND_DISPLAY",
    "LANG",
    "LC_ALL",
];

/// OS probes as `(label, program, args)`. Avoid probes that expose the
/// host or user name (e.g. plain `uname -a`).
#[cfg(target_os = "macos")]
const OS_PROBES: &[(&str, &str, &[&str])] = &[
    ("OS", "sw_vers", &[]),
    ("Kernel", "uname", &["-srvm"]),
    ("CPU", "sysctl", &["-n", "machdep.cpu.brand_string"]),
    ("Model", "sysctl", &["-n", "hw.model"]),
    ("Power settings", "pmset", &["-g"]),
    ("GPU / displays", "system_profiler", &["SPDisplaysDataType"]),
];

/// OS probes as `(label, program, args)`. Avoid probes that expose the
/// host or user name (e.g. plain `uname -a`).
#[cfg(target_os = "windows")]
const OS_PROBES: &[(&str, &str, &[&str])] = &[(
    "System",
    "powershell",
    &[
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-CimInstance Win32_OperatingSystem | Format-List Caption,Version,BuildNumber,OSArchitecture; \
         Get-CimInstance Win32_Processor | Format-List Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed; \
         Get-CimInstance Win32_VideoController | Format-List Name,DriverVersion,CurrentHorizontalResolution,CurrentVerticalResolution,CurrentRefreshRate; \
         powercfg /getactivescheme",
    ],
)];

/// OS probes as `(label, program, args)`. Avoid probes that expose the
/// host or user name (e.g. plain `uname -a`).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const OS_PROBES: &[(&str, &str, &[&str])] = &[
    ("OS", "cat", &["/etc/os-release"]),
    ("Kernel", "uname", &["-srvm"]),
    ("Hardware", "cat", &["/sys/class/dmi/id/product_name"]),
    ("CPU", "lscpu", &[]),
    ("Memory", "free", &["-m"]),
    ("GPU", "sh", &["-c", "lspci | grep -iE 'vga|3d|display'"]),
];

/// Builds the SDL, display, window, renderer, and settings report section.
///
/// Must run on the main thread, since it queries the live window and renderer.
///
/// # Arguments
///
/// * `sdl` - Initialized SDL context.
/// * `canvas` - The main window canvas.
/// * `app_state` - Application state carrying settings and connection info.
///
/// # Returns
///
/// * Multi-line plain-text report section.
pub fn collect_sdl_report(
    sdl: &sdl2::Sdl,
    canvas: &Canvas<Window>,
    app_state: &AppState<'_>,
) -> String {
    let mut out = String::new();
    let window = canvas.window();
    let video = window.subsystem();

    let _ = writeln!(out, "== Client ==");
    let _ = writeln!(out, "Version: {}", env!("CARGO_PKG_VERSION"));
    let build = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let _ = writeln!(out, "Build: {build}");
    let _ = writeln!(
        out,
        "Target: {}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(out, "Platform profile: {:?}", app_state.platform.platform);
    let _ = writeln!(
        out,
        "Steam integration: {}",
        cfg!(feature = "steam-integration")
    );
    let _ = writeln!(out, "API URL: {}", app_state.api.base_url);
    let _ = writeln!(out, "Game server: {}", hosts::get_server_ip());
    let _ = writeln!(
        out,
        "Controller mode active: {}",
        app_state.controller_active
    );

    let _ = writeln!(out, "\n== SDL ==");
    let _ = writeln!(
        out,
        "SDL {} on {}",
        sdl2::version::version(),
        sdl2::get_platform()
    );
    let _ = writeln!(out, "Video driver: {}", video.current_video_driver());
    let _ = writeln!(out, "Audio driver: {}", current_audio_driver());
    let _ = writeln!(out, "Mixer spec: {:?}", sdl2::mixer::query_spec());
    let _ = writeln!(
        out,
        "Screen saver enabled: {}",
        video.is_screen_saver_enabled()
    );
    let locales: Vec<String> = sdl2::locale::get_preferred_locales()
        .map(|l| l.to_string())
        .collect();
    let _ = writeln!(out, "Preferred locales: {}", locales.join(", "));

    let _ = writeln!(out, "\n== CPU / memory ==");
    let _ = writeln!(out, "Logical CPUs: {}", sdl2::cpuinfo::cpu_count());
    let _ = writeln!(out, "System RAM: {} MiB", sdl2::cpuinfo::system_ram());
    let _ = writeln!(
        out,
        "Cache line: {} bytes",
        sdl2::cpuinfo::cpu_cache_line_size()
    );
    let features: Vec<&str> = [
        ("SSE", sdl2::cpuinfo::has_sse()),
        ("SSE2", sdl2::cpuinfo::has_sse2()),
        ("SSE3", sdl2::cpuinfo::has_sse3()),
        ("SSE4.1", sdl2::cpuinfo::has_sse41()),
        ("SSE4.2", sdl2::cpuinfo::has_sse42()),
        ("AVX", sdl2::cpuinfo::has_avx()),
        ("AVX2", sdl2::cpuinfo::has_avx2()),
        ("AVX-512F", sdl2::cpuinfo::has_avx512f()),
        ("AltiVec", sdl2::cpuinfo::has_alti_vec()),
    ]
    .into_iter()
    .filter_map(|(name, present)| present.then_some(name))
    .collect();
    let _ = writeln!(out, "CPU features: {}", features.join(" "));
    let _ = writeln!(out, "Power: {}", power_info());

    let _ = writeln!(out, "\n== Displays ==");
    for i in 0..video.num_video_displays().unwrap_or(0) {
        let _ = writeln!(
            out,
            "Display {i}: {}",
            video.display_name(i).unwrap_or_else(|e| e)
        );
        let _ = writeln!(out, "  Bounds: {:?}", video.display_bounds(i));
        let _ = writeln!(out, "  Usable bounds: {:?}", video.display_usable_bounds(i));
        let _ = writeln!(out, "  Desktop mode: {:?}", video.desktop_display_mode(i));
        let _ = writeln!(out, "  Current mode: {:?}", video.current_display_mode(i));
        let _ = writeln!(out, "  DPI (d, h, v): {:?}", video.display_dpi(i));
        let _ = writeln!(out, "  Orientation: {:?}", video.display_orientation(i));
    }

    let _ = writeln!(out, "\n== Window / renderer ==");
    let _ = writeln!(out, "Window size: {:?}", window.size());
    let _ = writeln!(out, "Drawable size: {:?}", window.drawable_size());
    let _ = writeln!(out, "Renderer output size: {:?}", canvas.output_size());
    let _ = writeln!(out, "On display: {:?}", window.display_index());
    let _ = writeln!(out, "Fullscreen state: {:?}", window.fullscreen_state());
    let _ = writeln!(out, "Window flags: {:#x}", window.window_flags());
    let _ = writeln!(out, "Render scale: {}", app_state.render_scale);
    let info = canvas.info();
    let _ = writeln!(out, "Renderer: {} (flags {:#x})", info.name, info.flags);
    let _ = writeln!(
        out,
        "Max texture: {}x{}",
        info.max_texture_width, info.max_texture_height
    );
    let _ = writeln!(out, "Texture formats: {:?}", info.texture_formats);

    let _ = writeln!(out, "\n== Controllers ==");
    match sdl.game_controller() {
        Ok(gc) => {
            for i in 0..gc.num_joysticks().unwrap_or(0) {
                let kind = if gc.is_game_controller(i) {
                    "controller"
                } else {
                    "joystick"
                };
                let name = gc.name_for_index(i).unwrap_or_else(|e| e.to_string());
                let _ = writeln!(out, "{i}: {name} ({kind})");
            }
        }
        Err(err) => {
            let _ = writeln!(out, "unavailable: {err}");
        }
    }

    let _ = writeln!(out, "\n== Settings ==");
    let settings = serde_json::to_string_pretty(&app_state.settings)
        .unwrap_or_else(|err| format!("failed to serialize settings: {err}"));
    let _ = writeln!(out, "{settings}");
    out
}

/// Assembles the full system report: timestamps, OS probes, environment,
/// and the main-thread SDL section.
///
/// Runs external commands, so call it off the main thread.
///
/// # Arguments
///
/// * `sdl_report` - Output of [`collect_sdl_report`], or `None` if the main
///   loop did not deliver one.
///
/// # Returns
///
/// * The complete plain-text report.
pub fn build_report(sdl_report: Option<&str>) -> String {
    let now = Local::now();
    let mut out = String::new();
    let _ = writeln!(out, "Men Among Gods client system report");
    let _ = writeln!(
        out,
        "Captured (client UTC): {}",
        now.with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true)
    );
    let _ = writeln!(
        out,
        "Captured (client local): {}",
        now.to_rfc3339_opts(SecondsFormat::Millis, false)
    );
    let _ = writeln!(out, "Client log timestamps are UTC.");

    for (label, program, args) in OS_PROBES {
        let _ = writeln!(out, "\n== {label} ==\n{}", run_probe(program, args));
    }

    let _ = writeln!(out, "\n== Environment ==");
    for name in ENV_VARS {
        if let Ok(value) = std::env::var(name) {
            let _ = writeln!(out, "{name}={value}");
        }
    }

    out.push('\n');
    out.push_str(sdl_report.unwrap_or("== SDL ==\nunavailable: main loop did not respond\n"));
    out
}

/// Runs one OS probe command and returns its trimmed stdout or a failure note.
///
/// # Arguments
///
/// * `program` - Executable name, resolved via `PATH`.
/// * `args` - Command-line arguments.
///
/// # Returns
///
/// * Command stdout on success, otherwise a short description of the failure.
fn run_probe(program: &str, args: &[&str]) -> String {
    let mut command = Command::new(program);
    command.args(args);
    let (tx, rx) = mpsc::channel();
    // TODO: a hung probe leaks this thread until the command exits; fine for a
    // rare manual upload, upgrade to spawn + kill if that ever matters.
    std::thread::spawn(move || {
        let _ = tx.send(command.output());
    });
    match rx.recv_timeout(OS_PROBE_TIMEOUT) {
        Ok(Ok(output)) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned(),
        Ok(Ok(output)) => format!(
            "failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Ok(Err(err)) => format!("unavailable: {err}"),
        Err(_) => format!("timed out after {}s", OS_PROBE_TIMEOUT.as_secs()),
    }
}

/// Returns the name of the active SDL audio driver, or `none`.
fn current_audio_driver() -> String {
    // SAFETY: SDL returns a pointer to static memory, or null when audio is
    // not initialized.
    let ptr = unsafe { sdl2::sys::SDL_GetCurrentAudioDriver() };
    if ptr.is_null() {
        return "none".to_owned();
    }
    // SAFETY: non-null pointer to a static NUL-terminated string (see above).
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Describes the power supply state (battery vs. AC, charge, time left).
fn power_info() -> String {
    use sdl2::sys::SDL_PowerState::*;
    let (mut secs, mut pct) = (-1, -1);
    // SAFETY: both out-pointers reference live stack integers.
    let state = unsafe { sdl2::sys::SDL_GetPowerInfo(&mut secs, &mut pct) };
    let state = match state {
        SDL_POWERSTATE_ON_BATTERY => "on battery",
        SDL_POWERSTATE_NO_BATTERY => "AC, no battery",
        SDL_POWERSTATE_CHARGING => "charging",
        SDL_POWERSTATE_CHARGED => "charged",
        _ => "unknown",
    };
    format!("{state}, battery {pct}%, {secs}s left (-1 = n/a)")
}

#[cfg(test)]
mod tests {
    use super::{build_report, run_probe};

    #[test]
    fn build_report_has_timestamps_and_falls_back_without_sdl_section() {
        let report = build_report(None);
        assert!(report.contains("Captured (client UTC): "));
        assert!(report.contains("Captured (client local): "));
        assert!(report.contains("unavailable: main loop did not respond"));
        assert!(build_report(Some("== SDL ==\nmarker\n")).ends_with("marker\n"));
    }

    #[test]
    fn run_probe_reports_missing_program() {
        assert!(run_probe("mag-no-such-program", &[]).starts_with("unavailable:"));
    }
}
