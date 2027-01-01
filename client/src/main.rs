// Never open a console window on Windows (e.g. when launched from Steam).
// `platform::attach_console_if_launched_by_cargo` restores terminal output
// for `cargo run`.
#![windows_subsystem = "windows"]

use std::path::Path;
use std::process;
use std::time::{Duration, Instant};

use sdl2::event::WindowEvent;
use sdl2::gfx::framerate::FPSManager;
use sdl2::image::InitFlag;
use sdl2::mixer::{AUDIO_S16LSB, DEFAULT_CHANNELS};
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::surface::Surface;
use sdl2::video::FullscreenType;

use client::automation::AutomationDriver;
use client::font_cache::TextEngine;
use client::frame_target::{self, FrameTarget};
use client::gfx_cache::GraphicsCache;
use client::platform::PlatformProfile;
use client::preferences::DisplayMode;
use client::scenes::scene::SceneType;
use client::sfx_cache::SoundCache;
use client::state::{ApiTokenState, AppState, DisplayCommand};
use client::steam::integration::{Presence, Steam, SteamApi, presence_for};
use client::system_info::{self, DiagCapture};
use client::ui::visuals::panning_background::PanningBackground;
use client::ui::widget::Bounds;
use client::ui_viewport::DisplayMetrics;
use client::{constants, dpi_scaling, filepaths, hosts, preferences, scenes};
use mag_core::constants::{TILEX, TILEY};
use mag_core::measure;
use mag_core::traits::KIN_PURPLE;

/// Application entry point.
///
/// Initialises logging, SDL2 subsystems (video, audio, mixer), creates the
/// window and canvas, builds the scene manager, and enters the main loop.
/// The loop polls events, updates the active scene, renders world + UI layers,
/// and presents every frame at display rate (vsync, or a 60 FPS cap via
/// `FPSManager` when vsync is off). Gameplay ticks are paced separately
/// inside the game scene, which interpolates between them.
fn main() -> Result<(), String> {
    client::platform::attach_console_if_launched_by_cargo();

    // Build the log-file path relative to the executable so that the logger
    // resolves correctly inside a macOS .app bundle (where the OS sets CWD to
    // "/" rather than the MacOS/ directory).
    let log_path = preferences::log_file_path();
    let perf_log_path = preferences::perf_log_file_path();

    let perf_log_path_str = perf_log_path.to_string_lossy();
    let log_path_str = log_path.to_string_lossy();
    mag_core::initialize_rotating_logger(
        log::LevelFilter::Info,
        Some(log_path_str.as_ref()),
        Some(perf_log_path_str.as_ref()),
    )
    .unwrap_or_else(|e| {
        eprintln!("Failed to initialize logger: {}. Exiting.", e);
        process::exit(1);
    });

    // Optional scripted UI session (MAG_AUTOMATION_SCRIPT). A malformed
    // script is a hard error so automated runs fail fast.
    let mut automation = AutomationDriver::from_env().map_err(|e| {
        log::error!("{e}");
        e
    })?;

    let platform = PlatformProfile::detect();
    let is_first_run = !preferences::profile_exists();

    log::info!("Initializing SDL2 contexts...");
    let mut fps_manager = FPSManager::new();
    fps_manager.set_framerate(60)?;
    let sdl_context = sdl2::init()?;
    let _image_context = sdl2::image::init(InitFlag::PNG)?;
    let _audio_subsystem = sdl_context
        .audio()
        .map_err(|e| {
            log::warn!("Failed to initialise audio subsystem (audio will be disabled): {e}");
            e
        })
        .ok();

    // --- Game controller subsystem ----------------------------------------
    let game_controller_subsystem = sdl_context.game_controller().map_err(|e| {
        log::warn!("Failed to initialize game controller subsystem: {e}");
        e
    });
    let mut _open_controllers: Vec<sdl2::controller::GameController> = Vec::new();
    if let Ok(ref gc_subsystem) = game_controller_subsystem {
        let num_joysticks = gc_subsystem.num_joysticks().map_err(|e| e.to_string())?;
        log::info!("Detected {num_joysticks} joystick(s) at startup");
        for i in 0..num_joysticks {
            if gc_subsystem.is_game_controller(i) {
                match gc_subsystem.open(i) {
                    Ok(controller) => {
                        log::info!("Opened game controller {i}: \"{}\"", controller.name());
                        _open_controllers.push(controller);
                    }
                    Err(e) => {
                        log::warn!("Failed to open game controller {i}: {e}");
                    }
                }
            }
        }
    }
    // ----------------------------------------------------------------------

    let frequency = 44_100;
    let format = AUDIO_S16LSB;
    let channels = DEFAULT_CHANNELS; // Stereo
    let chunk_size = 1_024;
    let audio_available = _audio_subsystem.is_some()
        && sdl2::mixer::open_audio(frequency, format, channels, chunk_size)
            .map_err(|e| log::warn!("Failed to open audio device (audio will be disabled): {e}"))
            .is_ok()
        && sdl2::mixer::init(sdl2::mixer::InitFlag::MP3)
            .map_err(|e| {
                log::warn!("Failed to initialise SDL2_mixer (audio will be disabled): {e}");
            })
            .is_ok();

    if audio_available {
        // SDL2_mixer only allocates 8 mixing channels by default, which the game
        // exhausts quickly. Reserving the first channel keeps music playback from
        // being stolen by `Mix_PlayChannel(-1)` sfx requests.
        let allocated = sdl2::mixer::allocate_channels(client::sfx_cache::MIXER_CHANNEL_COUNT);
        let reserved = sdl2::mixer::reserve_channels(client::sfx_cache::RESERVED_CHANNEL_COUNT);
        log::info!("Audio mixer channels allocated={allocated} reserved={reserved}");
    }

    log::info!("Creating window and event pump...");
    let video = sdl_context.video()?;
    let window_title = "Men Among Gods - Reforged".to_owned();
    let mut window = video
        .window(
            &window_title,
            constants::TARGET_WIDTH_INT,
            constants::TARGET_HEIGHT_INT,
        )
        .position_centered()
        .allow_highdpi()
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;

    let _ = window.set_minimum_size(constants::TARGET_WIDTH_INT, constants::TARGET_HEIGHT_INT);

    let mut canvas = window.into_canvas().build().map_err(|e| e.to_string())?;

    let mut event_pump = sdl_context.event_pump()?;

    log::info!("Initializing graphics and sound caches (audio_available={audio_available})...");
    let texture_creator = canvas.texture_creator();
    let gfx_cache = GraphicsCache::new(filepaths::get_gfx_zipfile(), &texture_creator);

    // SDL TTF context: leak to 'static so AppState only needs the existing
    // 'tc lifetime (matching gfx_cache). Single-process resource that lives
    // for the entire run, so leaking is acceptable.
    let ttf_ctx_static: &'static sdl2::ttf::Sdl2TtfContext =
        Box::leak(Box::new(sdl2::ttf::init().map_err(|e| e.to_string())?));
    let mut text_engine = TextEngine::new(
        ttf_ctx_static,
        &texture_creator,
        filepaths::get_fonts_directory(),
        1.0,
    );
    text_engine.sync_dpi_scale_from_canvas(&canvas)?;

    let sfx_cache = if audio_available {
        SoundCache::new(
            filepaths::get_sfx_directory(),
            filepaths::get_music_directory(),
        )
    } else {
        SoundCache::new_disabled()
    };
    let api_state = ApiTokenState::new(hosts::get_api_base_url());

    let asset_gfx = filepaths::get_asset_directory().join("gfx");
    let bg_paths = vec![
        asset_gfx.join("login_pents.png"),
        asset_gfx.join("login_black_stronghold.png"),
        asset_gfx.join("login_last_gate.png"),
        asset_gfx.join("login_skua_temple.png"),
        asset_gfx.join("login_tower.png"),
    ];
    let panning_background = PanningBackground::new(
        Bounds::new(
            0,
            0,
            constants::TARGET_WIDTH_INT,
            constants::TARGET_HEIGHT_INT,
        ),
        bg_paths,
        6.0,
        2.0,
        0.9,
        Some(sdl2::pixels::Color::RGBA(10, 10, 30, 100)),
    );

    let mut app_state = AppState::new(
        gfx_cache,
        text_engine,
        sfx_cache,
        api_state,
        panning_background,
        platform,
    );

    // Track the previous controller_active state so we can detect transitions
    // and toggle the system cursor accordingly.
    let mut prev_controller_active = false;

    // --- Apply persisted display settings ---------------------------------
    app_state.settings = preferences::load_global_settings();

    // On the very first run apply platform-specific defaults, then persist
    // them immediately so subsequent runs treat them as the user's baseline.
    if is_first_run {
        platform.apply_first_run_defaults(&mut app_state.settings);
        if let Err(e) = preferences::save_global_settings(&app_state.settings) {
            log::warn!("Failed to persist first-run platform defaults: {e}");
        }
    }

    // Display mode
    let requested_mode = app_state.settings.display_mode;
    let applied_startup_mode = apply_display_mode(&mut canvas, requested_mode);
    app_state.settings.display_mode = applied_startup_mode;
    if applied_startup_mode != requested_mode {
        save_global_display_settings(&app_state);
    }

    // VSync (runtime toggle via raw SDL2 FFI)
    let mut effective_vsync_enabled = apply_vsync(&canvas, app_state.settings.vsync_enabled, false);
    // ----------------------------------------------------------------------

    let mut scene_manager = scenes::scene::SceneManager::new();
    let mut last_frame = Instant::now();
    let mut pixel_perfect_resize_deadline = None;

    let logical_size = (constants::TARGET_WIDTH_INT, constants::TARGET_HEIGHT_INT);
    let mut max_render_scale = if canvas.render_target_supported() {
        frame_target::max_render_scale(&canvas.info(), logical_size)
    } else {
        log::warn!("Renderer lacks render-target support; falling back to logical-size scaling");
        0
    };
    let mut frame: Option<FrameTarget<'_>> = None;

    // Log info about the monitor, graphics card, etc.
    if let Ok(video_subsystem) = sdl_context.video() {
        for i in 0..video_subsystem.num_video_displays().unwrap_or(0) {
            if let Ok(display_mode) = video_subsystem.desktop_display_mode(i) {
                log::info!(
                    "Display mode: {}x{} @ {}Hz",
                    display_mode.w,
                    display_mode.h,
                    display_mode.refresh_rate
                );

                let dpi = video_subsystem.display_dpi(i).unwrap_or((0.0, 0.0, 0.0));
                log::info!(
                    "Display DPI: {:.2} (horizontal), {:.2} (vertical), {:.2} (diagonal)",
                    dpi.0,
                    dpi.1,
                    dpi.2
                );
            } else {
                log::warn!("Failed to get display mode information for display {}", i);
            }
        }

        log::info!(
            "Current video driver: {}",
            video_subsystem.current_video_driver()
        );
    } else {
        log::error!("Failed to get video subsystem");
        process::exit(1);
    }

    // Initialize Steam
    let steam_client = Steam::init();
    let mut last_presence: Option<Presence> = None;

    'running: loop {
        let now = Instant::now();
        let dt = now.duration_since(last_frame);
        last_frame = now;

        #[cfg(feature = "measure-time")]
        log::info!(target: "perf", "[measure-time] client.frame took {:?}", dt);

        // Publish this frame's presentation metrics before polling events so
        // the game scene resolves a crisp UI scale for input and rendering.
        let mut presentation = compute_presentation(
            canvas.window(),
            app_state.settings.pixel_perfect_scaling,
            max_render_scale,
        );
        app_state.display_metrics = presentation.metrics;
        let mut presentation_dirty = false;

        // Poll events
        measure!(
            "client.handle_events",
            for event in event_pump.poll_iter() {
                // The game scene shows a quit confirmation instead of exiting immediately.
                if let sdl2::event::Event::Quit { .. } = event
                    && scene_manager.get_scene() != SceneType::Game
                {
                    scene_manager.request_scene_change(SceneType::Exit, &mut app_state);
                }

                if matches!(
                    event,
                    sdl2::event::Event::Window {
                        win_event: WindowEvent::Resized(_, _) | WindowEvent::SizeChanged(_, _),
                        ..
                    }
                ) {
                    presentation_dirty = true;
                    if should_fit_pixel_perfect_window(
                        app_state.settings.display_mode,
                        app_state.settings.pixel_perfect_scaling,
                        window_occupies_display(canvas.window()),
                    ) {
                        pixel_perfect_resize_deadline =
                            Some(Instant::now() + Duration::from_millis(200));
                    }
                }

                // --- Controller input mode detection --------------------------
                // Any gamepad input switches to controller mode; any
                // keyboard/mouse input switches back.
                match &event {
                    sdl2::event::Event::ControllerButtonDown { .. }
                        if !app_state.controller_active =>
                    {
                        log::info!("Controller input detected — switching to controller mode");
                        app_state.controller_active = true;
                    }
                    sdl2::event::Event::ControllerAxisMotion { value, .. } => {
                        // Ignore small axis values inside the deadzone.
                        // Use saturating_abs to avoid overflow on i16::MIN (-32768).
                        const DEADZONE: i16 = 8000;
                        if value.saturating_abs() > DEADZONE && !app_state.controller_active {
                            log::info!("Controller input detected — switching to controller mode");
                            app_state.controller_active = true;
                        }
                    }
                    sdl2::event::Event::ControllerDeviceAdded { which, .. } => {
                        if let Ok(ref gc_subsystem) = game_controller_subsystem {
                            match gc_subsystem.open(*which) {
                                Ok(controller) => {
                                    log::info!(
                                        "Game controller connected: \"{}\" (index {which})",
                                        controller.name()
                                    );
                                    _open_controllers.push(controller);
                                }
                                Err(e) => {
                                    log::warn!(
                                        "Failed to open newly connected controller {which}: {e}"
                                    );
                                }
                            }
                        }
                    }
                    sdl2::event::Event::ControllerDeviceRemoved { which, .. } => {
                        log::info!("Game controller disconnected (instance id {which})");
                        _open_controllers.retain(|c| c.instance_id() != *which);
                    }
                    sdl2::event::Event::KeyDown { .. }
                    | sdl2::event::Event::KeyUp { .. }
                    | sdl2::event::Event::MouseButtonDown { .. }
                    | sdl2::event::Event::MouseButtonUp { .. }
                    | sdl2::event::Event::MouseMotion { .. }
                    | sdl2::event::Event::MouseWheel { .. }
                    | sdl2::event::Event::TextInput { .. }
                        if app_state.controller_active =>
                    {
                        log::info!("Keyboard/mouse input detected — leaving controller mode");
                        app_state.controller_active = false;
                    }
                    _ => {}
                }
                // --------------------------------------------------------------

                let (event, pointer_logical) =
                    dpi_scaling::adjust_mouse_event_for_hidpi_with_pointer(
                        event,
                        canvas.window(),
                        constants::TARGET_WIDTH,
                        constants::TARGET_HEIGHT,
                        app_state.settings.pixel_perfect_scaling,
                    );
                app_state.pointer_logical = pointer_logical;

                scene_manager.handle_event(&mut app_state, &event);
                app_state.pointer_logical = None;

                if scene_manager.get_scene() == SceneType::Exit {
                    break 'running;
                }
            }
        );

        if let Some(driver) = automation.as_mut() {
            if let Err(err) = driver.step(&mut scene_manager, &mut app_state) {
                log::error!("Automation script failed: {err}");
                return Err(err);
            }
            if driver.is_finished() {
                automation = None;
            }
            if scene_manager.get_scene() == SceneType::Exit {
                break 'running;
            }
        }

        if pixel_perfect_resize_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            if !window_occupies_display(canvas.window()) {
                fit_pixel_perfect_window(&mut canvas);
                presentation_dirty = true;
            }
            pixel_perfect_resize_deadline = None;
        }

        // --- Apply any pending display commands from the UI ---------------
        if let Some(cmd) = app_state.display_command.take() {
            match cmd {
                DisplayCommand::SetDisplayMode(mode) => {
                    let applied_mode = apply_display_mode(&mut canvas, mode);
                    if applied_mode != mode {
                        log::warn!(
                            "Requested display mode {} adjusted to {}",
                            mode,
                            applied_mode
                        );
                    }
                    app_state.settings.display_mode = applied_mode;
                    if should_fit_pixel_perfect_window(
                        applied_mode,
                        app_state.settings.pixel_perfect_scaling,
                        window_occupies_display(canvas.window()),
                    ) {
                        fit_pixel_perfect_window(&mut canvas);
                    }
                    presentation_dirty = true;
                    save_global_display_settings(&app_state);
                }
                DisplayCommand::SetPixelPerfectScaling(enabled) => {
                    app_state.settings.pixel_perfect_scaling = enabled;
                    if should_fit_pixel_perfect_window(
                        app_state.settings.display_mode,
                        enabled,
                        window_occupies_display(canvas.window()),
                    ) {
                        fit_pixel_perfect_window(&mut canvas);
                    }
                    presentation_dirty = true;
                    save_global_display_settings(&app_state);
                }
                DisplayCommand::SetVSync(enabled) => {
                    effective_vsync_enabled =
                        apply_vsync(&canvas, enabled, effective_vsync_enabled);
                    app_state.settings.vsync_enabled = enabled;
                    save_global_display_settings(&app_state);
                }
            }
        }
        // ------------------------------------------------------------------

        // Refresh presentation metrics and supersampled frame target before
        // `update` so scenes see the exact metrics this frame will render with.
        if presentation_dirty {
            presentation = compute_presentation(
                canvas.window(),
                app_state.settings.pixel_perfect_scaling,
                max_render_scale,
            );
            app_state.display_metrics = presentation.metrics;
        }
        let wanted_scale = presentation.metrics.px_per_world;
        if max_render_scale > 0 && frame.as_ref().map(FrameTarget::scale) != Some(wanted_scale) {
            match FrameTarget::new(&texture_creator, logical_size, wanted_scale) {
                Ok(target) => {
                    log::info!(
                        "Rendering at {wanted_scale}x supersample ({}x{} viewport)",
                        presentation.view_w,
                        presentation.view_h
                    );
                    frame = Some(target);
                }
                Err(err) => {
                    log::warn!(
                        "Failed to create {wanted_scale}x frame target, using direct viewport scaling: {err}"
                    );
                    frame = None;
                    max_render_scale = 0;
                    presentation = compute_presentation(
                        canvas.window(),
                        app_state.settings.pixel_perfect_scaling,
                        max_render_scale,
                    );
                    app_state.display_metrics = presentation.metrics;
                }
            }
        }

        // --- Toggle system cursor visibility on controller mode changes ---
        if app_state.controller_active != prev_controller_active {
            sdl_context
                .mouse()
                .show_cursor(!app_state.controller_active);
            prev_controller_active = app_state.controller_active;
        }

        measure!("client.update", scene_manager.update(&mut app_state, dt));

        let mut screenshot_request = automation
            .as_mut()
            .and_then(AutomationDriver::take_pending_screenshot);

        measure!("client.render_world", {
            let viewport = sdl2::rect::Rect::new(
                presentation.view_x.round() as i32,
                presentation.view_y.round() as i32,
                presentation.view_w.round().max(1.0) as u32,
                presentation.view_h.round().max(1.0) as u32,
            );
            if let Some(target) = frame.as_mut() {
                let scale = target.scale();
                app_state.render_scale = scale;
                app_state.text_engine.set_dpi_scale(scale as f32);
                let exact = frame_target::blit_is_exact(
                    scale,
                    presentation.view_w,
                    constants::TARGET_WIDTH,
                );
                if let Err(err) = target.render_frame(&mut canvas, viewport, exact, |c| {
                    scene_manager.render_world(&mut app_state, c);
                    Ok(())
                }) {
                    log::error!("Frame render failed: {err}");
                }
            } else {
                // Fallback without render targets: draw directly into the
                // presentation viewport with explicit canvas scale (no SDL
                // logical size) so HUD UI-scale switching works identically to
                // the FrameTarget path.
                let scale_x = presentation.view_w / constants::TARGET_WIDTH;
                let scale_y = presentation.view_h / constants::TARGET_HEIGHT;
                app_state.render_scale = app_state.display_metrics.px_per_world;
                app_state.text_engine.set_dpi_scale(scale_x.min(scale_y));
                canvas.set_draw_color(Color::RGB(0, 0, 0));
                canvas.clear();
                let _ = canvas.set_viewport(viewport);
                let _ = canvas.set_scale(scale_x, scale_y);
                scene_manager.render_world(&mut app_state, &mut canvas);
                let _ = canvas.set_scale(1.0, 1.0);
                let _ = canvas.set_viewport(None);
            }
        });

        if let Some(path) = screenshot_request.take()
            && let Err(err) = save_screenshot(&canvas, &path)
        {
            log::error!("Failed to save screenshot {}: {err}", path.display());
        }

        // Diagnostics capture: a local screenshot copy is kept next to the log file.
        if let Some(tx) = app_state.diag_capture_request.take() {
            let path = preferences::log_file_path().with_file_name("diag_screenshot.png");
            let screenshot_png = save_screenshot(&canvas, &path)
                .and_then(|()| std::fs::read(&path).map_err(|e| e.to_string()))
                .inspect_err(|err| log::warn!("Diagnostics screenshot failed: {err}"))
                .ok();
            let _ = tx.send(DiagCapture {
                screenshot_png,
                sdl_report: system_info::collect_sdl_report(&sdl_context, &canvas, &app_state),
            });
        }

        if scene_manager.get_scene() == SceneType::Exit {
            break 'running;
        }

        measure!("client.present", canvas.present());

        // Run Steam callbacks
        if steam_client.is_active() {
            let ps = app_state.player_state.as_ref();
            let center = ps
                .and_then(|p| p.map().tile_at_xy(TILEX / 2, TILEY / 2))
                .map(|t| (t.x, t.y));
            // TODO: also hide gods; the client isn't sent the God flag yet.
            let hide_area = ps.is_some_and(|p| p.character_info().kindred as u32 & KIN_PURPLE != 0);
            let presence = presence_for(scene_manager.get_scene(), center, hide_area);
            if last_presence != Some(presence) {
                steam_client.set_presence(presence);
                last_presence = Some(presence);
            }
            steam_client.run_callbacks();
        }

        if !effective_vsync_enabled {
            fps_manager.delay();
        }
    }

    Ok(())
}

/// Presentation viewport and derived display metrics for a single frame.
struct PresentationFrame {
    view_x: f32,
    view_y: f32,
    view_w: f32,
    view_h: f32,
    metrics: DisplayMetrics,
}

/// Computes the presentation viewport rectangle and [`DisplayMetrics`] for the
/// current window state in one pass.
///
/// # Arguments
///
/// * `window` - Active SDL window.
/// * `pixel_perfect_scaling` - Whether integer scaling is active.
/// * `max_render_scale` - Maximum frame-target supersample factor, or `0` for
///   direct viewport scaling.
///
/// # Returns
///
/// * A [`PresentationFrame`] containing the viewport rect and display metrics.
fn compute_presentation(
    window: &sdl2::video::Window,
    pixel_perfect_scaling: bool,
    max_render_scale: u32,
) -> PresentationFrame {
    let (view_x, view_y, view_w, view_h) = dpi_scaling::logical_viewport(
        window,
        constants::TARGET_WIDTH,
        constants::TARGET_HEIGHT,
        pixel_perfect_scaling,
    );
    let metrics = DisplayMetrics::for_viewport(view_w, view_h, max_render_scale);
    PresentationFrame {
        view_x,
        view_y,
        view_w,
        view_h,
        metrics,
    }
}

/// Returns whether windowed pixel-perfect fitting is appropriate for the
/// current display state.
///
/// # Arguments
///
/// * `display_mode` - Display mode selected in game settings.
/// * `pixel_perfect_scaling` - Whether integer scaling is enabled.
/// * `window_occupies_display` - Whether the OS has maximized or fullscreened
///   the window independently of the in-game display setting.
///
/// # Returns
///
/// * `true` only for ordinary, non-maximized pixel-perfect windows.
fn should_fit_pixel_perfect_window(
    display_mode: DisplayMode,
    pixel_perfect_scaling: bool,
    window_occupies_display: bool,
) -> bool {
    display_mode == DisplayMode::Windowed && pixel_perfect_scaling && !window_occupies_display
}

/// Returns whether SDL currently considers a window maximized or fullscreen.
///
/// # Arguments
///
/// * `window` - SDL window whose live native state should be inspected.
///
/// # Returns
///
/// * `true` when fitting the window size would interfere with an OS-managed
///   maximized or fullscreen state.
fn window_occupies_display(window: &sdl2::video::Window) -> bool {
    window.is_maximized() || window.fullscreen_state() != FullscreenType::Off
}

/// Shrinks a windowed canvas to the largest exact integer-scaled viewport
/// that fits in its current drawable area.
///
/// # Arguments
///
/// * `canvas` - SDL canvas whose window should be fitted.
fn fit_pixel_perfect_window(canvas: &mut sdl2::render::Canvas<sdl2::video::Window>) {
    let window = canvas.window();
    let Some(fitted_size) = dpi_scaling::fitted_pixel_perfect_window_size(
        window.size(),
        window.drawable_size(),
        (constants::TARGET_WIDTH_INT, constants::TARGET_HEIGHT_INT),
    ) else {
        return;
    };

    if fitted_size != window.size() {
        log::info!(
            "Fitting pixel-perfect window from {}x{} to {}x{}",
            window.size().0,
            window.size().1,
            fitted_size.0,
            fitted_size.1
        );
        if let Err(error) = canvas.window_mut().set_size(fitted_size.0, fitted_size.1) {
            log::warn!("Failed to fit pixel-perfect window: {error}");
        }
    }
}

/// Maps [`DisplayMode`] to the SDL2 fullscreen type and applies it.
fn apply_display_mode(
    canvas: &mut sdl2::render::Canvas<sdl2::video::Window>,
    mode: DisplayMode,
) -> DisplayMode {
    let mut applied_mode = mode;
    let ft = match mode {
        DisplayMode::Windowed => FullscreenType::Off,
        DisplayMode::Fullscreen => {
            #[cfg(target_os = "macos")]
            {
                log::warn!(
                    "Exclusive fullscreen is unstable on macOS; using borderless fullscreen instead"
                );
                applied_mode = DisplayMode::BorderlessFullscreen;
                FullscreenType::Desktop
            }

            #[cfg(not(target_os = "macos"))]
            {
                FullscreenType::True
            }
        }
        DisplayMode::BorderlessFullscreen => FullscreenType::Desktop,
    };

    if let Err(e) = canvas.window_mut().set_fullscreen(ft) {
        log::error!("Failed to set fullscreen mode to {mode}: {e}");
        if mode != DisplayMode::Windowed {
            if let Err(fallback_err) = canvas.window_mut().set_fullscreen(FullscreenType::Off) {
                log::error!(
                    "Failed to restore windowed mode after fullscreen failure: {fallback_err}"
                );
            }
            applied_mode = DisplayMode::Windowed;
        }
    }

    applied_mode
}

/// Toggles VSync on the renderer at runtime via raw SDL2 FFI.
///
/// # Arguments
///
/// * `canvas` - SDL renderer whose swap interval should change.
/// * `enabled` - Requested VSync state.
/// * `previous_effective` - Last VSync state successfully applied to SDL.
///
/// # Returns
///
/// * The effective VSync state after the request.
fn apply_vsync(
    canvas: &sdl2::render::Canvas<sdl2::video::Window>,
    enabled: bool,
    previous_effective: bool,
) -> bool {
    let raw = canvas.raw();
    let flag: std::os::raw::c_int = if enabled { 1 } else { 0 };
    let result = unsafe { sdl2::sys::SDL_RenderSetVSync(raw, flag) };
    if result != 0 {
        log::error!(
            "SDL_RenderSetVSync requested={} failed; retaining effective={}: {}",
            enabled,
            previous_effective,
            sdl2::get_error()
        );
        previous_effective
    } else {
        enabled
    }
}

/// Persists current display-related settings from [`AppState`] into the
/// global profile.
fn save_global_display_settings(app_state: &AppState<'_>) {
    if let Err(e) = preferences::save_global_settings(&app_state.settings) {
        log::error!("Failed to persist display settings: {e}");
    }
}

/// Writes the current (not yet presented) back buffer to `path` as PNG.
///
/// # Arguments
///
/// * `canvas` - Renderer whose back buffer holds the finished frame.
/// * `path` - Destination file; parent directories are created.
///
/// # Returns
///
/// * `Err` with the SDL or I/O error message on failure.
fn save_screenshot(
    canvas: &sdl2::render::Canvas<sdl2::video::Window>,
    path: &Path,
) -> Result<(), String> {
    use sdl2::image::SaveSurface;

    let (width, height) = canvas.output_size()?;
    let mut pixels = canvas.read_pixels(None, PixelFormatEnum::RGBA32)?;
    let surface = Surface::from_data(
        &mut pixels,
        width,
        height,
        width * 4,
        PixelFormatEnum::RGBA32,
    )?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    surface.save(path)?;
    log::info!("Saved screenshot to {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DisplayMode, should_fit_pixel_perfect_window};

    #[test]
    fn ordinary_pixel_perfect_window_is_fitted() {
        assert!(should_fit_pixel_perfect_window(
            DisplayMode::Windowed,
            true,
            false
        ));
    }

    #[test]
    fn maximized_window_is_not_fitted() {
        assert!(!should_fit_pixel_perfect_window(
            DisplayMode::Windowed,
            true,
            true
        ));
    }

    #[test]
    fn fullscreen_and_continuous_scaling_are_not_fitted() {
        assert!(!should_fit_pixel_perfect_window(
            DisplayMode::Fullscreen,
            true,
            false
        ));
        assert!(!should_fit_pixel_perfect_window(
            DisplayMode::Windowed,
            false,
            false
        ));
    }
}
