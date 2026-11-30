//! Lightweight wall-clock profiler for rendering functions.
//!
//! Activated from the escape menu via the **Profile Performance** button.
//! Collects per-frame timing for each top-level draw call for a fixed window
//! (default 10 s), then writes an aggregated summary (min / avg / max / p95
//! plus percentage of the 60 FPS budget) to the log file.

use std::time::{Duration, Instant};

const PROFILE_DURATION: Duration = Duration::from_secs(10);

/// The frame-time budget we compare against (60 FPS ≈ 16.667 ms).
const TARGET_FRAME_TIME: Duration = Duration::from_micros(16_667);

/// Type-safe labels for every instrumented rendering section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PerfLabel {
    /// Isometric tile/sprite/shadow/effect rendering.
    DrawWorld,
    /// Chat log + input line (`ChatBox` widget).
    DrawChat,
    /// Status panel data sync + render (sigil, rank arc, mode button sync).
    SyncAndDrawStatus,
    /// HUD panels: skills, inventory, settings, rank arc, hud buttons,
    /// minimap, mode button.
    DrawHudPanels,
    /// Look panel sync + render.
    DrawLookPanel,
    /// Shop/depot/grave panel data sync + render.
    DrawShopPanel,
    /// Carried-item sprite drawn under the mouse cursor.
    DrawCarriedItem,
    /// Context-sensitive helper text rendered near the cursor.
    DrawHelperText,
    /// egui overlay rendering (escape menu, certificate dialogs).
    RenderUi,
    /// Weather / ambient particle and tint overlay.
    DrawWeather,
    /// Smooth-lighting floor lightmap (nested inside `DrawWorld`).
    DrawLighting,
}

impl PerfLabel {
    /// All variants in the order they should appear in the summary.
    const ALL: [PerfLabel; 11] = [
        Self::DrawWorld,
        Self::DrawChat,
        Self::SyncAndDrawStatus,
        Self::DrawHudPanels,
        Self::DrawLookPanel,
        Self::DrawShopPanel,
        Self::DrawCarriedItem,
        Self::DrawHelperText,
        Self::RenderUi,
        Self::DrawWeather,
        Self::DrawLighting,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::DrawWorld => "draw_world",
            Self::DrawChat => "draw_chat",
            Self::SyncAndDrawStatus => "sync_and_draw_status",
            Self::DrawHudPanels => "draw_hud_panels",
            Self::DrawLookPanel => "draw_look_panel",
            Self::DrawShopPanel => "draw_shop_panel",
            Self::DrawCarriedItem => "draw_carried_item",
            Self::DrawHelperText => "draw_helper_text",
            Self::RenderUi => "render_ui",
            Self::DrawWeather => "draw_weather",
            Self::DrawLighting => "draw_lighting",
        }
    }
}

// ── Per-frame sample ────────────────────────────────────────────────────────

/// Timing data captured for a single frame while profiling is active.
struct FrameSample {
    function_times: Vec<(PerfLabel, Duration)>,
    total_frame_time: Duration,
}

/// A zero-cost-when-inactive wall-clock profiler for rendering functions.
///
/// Usage from `GameScene`:
///
/// ```ignore
/// // In update():
/// self.perf_profiler.check_expired();
///
/// // In render_world():
/// self.perf_profiler.begin_frame();
/// self.perf_profiler.begin_sample(PerfLabel::DrawWorld);
/// self.draw_world(…);
/// self.perf_profiler.end_sample(PerfLabel::DrawWorld);
/// // … more draw calls …
/// self.perf_profiler.end_frame();
/// ```
pub(super) struct PerfProfiler {
    active: bool,
    start_time: Option<Instant>,
    /// Length of the current capture window.
    duration: Duration,
    frame_samples: Vec<FrameSample>,
    /// Start timestamp set by `begin_frame`, consumed by `end_frame`.
    frame_start: Option<Instant>,
    /// Start timestamp set by `begin_sample`, consumed by `end_sample`.
    pending_sample: Option<Instant>,
    /// Function timings accumulated during the current frame.
    current_times: Vec<(PerfLabel, Duration)>,
}

impl Default for PerfProfiler {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfProfiler {
    /// Creates an inactive profiler with empty sample buffers.
    ///
    /// # Returns
    ///
    /// * A new profiler ready to start collecting frame timing samples.
    pub fn new() -> Self {
        Self {
            active: false,
            start_time: None,
            duration: PROFILE_DURATION,
            frame_samples: Vec::new(),
            frame_start: None,
            pending_sample: None,
            current_times: Vec::with_capacity(16),
        }
    }

    /// Start (or restart) a profiling session with the default window.
    pub fn start(&mut self) {
        self.start_with_duration(PROFILE_DURATION);
    }

    /// Start (or restart) a profiling session that captures for `duration`.
    ///
    /// # Arguments
    ///
    /// * `duration` - Length of the capture window.
    pub fn start_with_duration(&mut self, duration: Duration) {
        self.active = true;
        self.start_time = Some(Instant::now());
        self.duration = duration;
        self.frame_samples.clear();
        // ~60 frames per second of capture.
        self.frame_samples
            .reserve((duration.as_secs() as usize + 1) * 70);
        self.frame_start = None;
        self.pending_sample = None;
        self.current_times.clear();
        log::info!(
            "Performance profiling started ({}s window)",
            duration.as_secs()
        );
    }

    /// Whether profiling is currently active.
    ///
    /// # Returns
    ///
    /// * `true` when `is_active` succeeds or the condition is met, otherwise `false`.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Returns the number of seconds remaining in the profiling window, or 0.
    ///
    /// # Returns
    ///
    /// * Value returned by `remaining_secs`.
    pub fn remaining_secs(&self) -> u64 {
        self.start_time
            .map(|t| {
                self.duration
                    .checked_sub(t.elapsed())
                    .unwrap_or(Duration::ZERO)
                    .as_secs()
            })
            .unwrap_or(0)
    }

    /// Call once per frame (e.g. at the start of `update`) to check whether
    /// the capture window has elapsed. If so, logs the summary and deactivates.
    ///
    /// # Returns
    ///
    /// * `Some(lines)` with a short player-facing summary when the window just
    ///   finished, otherwise `None`.
    pub fn check_expired(&mut self) -> Option<Vec<String>> {
        if self.active
            && let Some(start) = self.start_time
            && start.elapsed() >= self.duration
        {
            return Some(self.finish());
        }
        None
    }

    // ── Per-frame API ───────────────────────────────────────────────────

    /// Begin timing a new frame. Call at the top of `render_world`.
    pub fn begin_frame(&mut self) {
        if self.active {
            self.current_times.clear();
            self.frame_start = Some(Instant::now());
        }
    }

    /// Start timing a single draw call. Pairs with [`end_sample`].
    /// No-op when profiling is inactive.
    ///
    /// # Arguments
    ///
    /// * `_label` - Value passed to `begin_sample`.
    pub fn begin_sample(&mut self, _label: PerfLabel) {
        if self.active {
            self.pending_sample = Some(Instant::now());
        }
    }

    /// Stop timing the draw call started by [`begin_sample`] and record it.
    /// No-op when profiling is inactive.
    ///
    /// # Arguments
    ///
    /// * `label` - Value passed to `end_sample`.
    pub fn end_sample(&mut self, label: PerfLabel) {
        if let Some(start) = self.pending_sample.take() {
            self.current_times.push((label, start.elapsed()));
        }
    }

    /// Records an externally timed duration, for spans nested inside another
    /// `begin_sample`/`end_sample` pair. No-op when profiling is inactive.
    ///
    /// # Arguments
    ///
    /// * `label` - Label to record under.
    /// * `elapsed` - Measured duration.
    pub fn record_sample(&mut self, label: PerfLabel, elapsed: Duration) {
        if self.active {
            self.current_times.push((label, elapsed));
        }
    }

    /// Finish timing the current frame and stash the sample.
    pub fn end_frame(&mut self) {
        if let Some(frame_start) = self.frame_start.take() {
            let sample = FrameSample {
                function_times: std::mem::take(&mut self.current_times),
                total_frame_time: frame_start.elapsed(),
            };
            self.frame_samples.push(sample);
        }
    }

    // ── Internal ────────────────────────────────────────────────────────

    fn finish(&mut self) -> Vec<String> {
        self.active = false;
        let lines = self.log_summary();
        self.frame_start = None;
        self.pending_sample = None;
        self.current_times.clear();
        lines
    }

    /// Writes the full summary to the log file and returns a short
    /// player-facing version of it.
    fn log_summary(&self) -> Vec<String> {
        let n = self.frame_samples.len();
        if n == 0 {
            log::info!("Performance profiling finished — no frames captured.");
            return vec!["Performance profile finished: no frames captured.".to_owned()];
        }

        let elapsed_secs = self
            .start_time
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(self.duration.as_secs_f64());

        // Collect durations per label.
        let mut per_label: [Vec<Duration>; PerfLabel::ALL.len()] =
            std::array::from_fn(|_| Vec::with_capacity(n));
        for sample in &self.frame_samples {
            for &(label, dur) in &sample.function_times {
                let idx = PerfLabel::ALL.iter().position(|&l| l == label).unwrap();
                per_label[idx].push(dur);
            }
        }

        let mut frame_times: Vec<Duration> = self
            .frame_samples
            .iter()
            .map(|s| s.total_frame_time)
            .collect();

        let budget_us = TARGET_FRAME_TIME.as_micros() as f64;
        let frames_over = frame_times
            .iter()
            .filter(|t| **t > TARGET_FRAME_TIME)
            .count();

        log::info!(
            "=== Performance Profile ({:.1}s, {} frames) ===",
            elapsed_secs,
            n
        );
        log::info!(
            "{:<40} {:>8} {:>8} {:>8} {:>8} {:>8}",
            "Function",
            "Min",
            "Avg",
            "Max",
            "p95",
            "%Budget"
        );

        let mut slowest: Option<(PerfLabel, Duration)> = None;
        for (i, label) in PerfLabel::ALL.iter().enumerate() {
            let durations = &mut per_label[i];
            if durations.is_empty() {
                continue;
            }
            let stats = compute_stats(durations);
            if slowest.is_none_or(|(_, avg)| stats.avg > avg) {
                slowest = Some((*label, stats.avg));
            }
            log::info!(
                "{:<40} {:>8} {:>8} {:>8} {:>8} {:>7.1}%",
                label.as_str(),
                format_duration(stats.min),
                format_duration(stats.avg),
                format_duration(stats.max),
                format_duration(stats.p95),
                stats.avg.as_micros() as f64 / budget_us * 100.0,
            );
        }

        let total_stats = compute_stats(&mut frame_times);
        log::info!(
            "{:<40} {:>8} {:>8} {:>8} {:>8} {:>7.1}%",
            "TOTAL frame time",
            format_duration(total_stats.min),
            format_duration(total_stats.avg),
            format_duration(total_stats.max),
            format_duration(total_stats.p95),
            total_stats.avg.as_micros() as f64 / budget_us * 100.0,
        );
        log::info!(
            "Target budget: {:.2}ms (60 FPS) | Frames over budget: {} / {} ({:.1}%)",
            TARGET_FRAME_TIME.as_secs_f64() * 1000.0,
            frames_over,
            n,
            frames_over as f64 / n as f64 * 100.0,
        );
        log::info!("=== End Performance Profile ===");

        let mut lines = vec![
            format!(
                "Performance Profile: {} frames in {:.1}s ({:.0} FPS)",
                n,
                elapsed_secs,
                n as f64 / elapsed_secs.max(f64::EPSILON)
            ),
            format!(
                "Frame time: avg={} p95={} max={} | over budget: {}/{} ({:.1}%)",
                format_duration(total_stats.avg),
                format_duration(total_stats.p95),
                format_duration(total_stats.max),
                frames_over,
                n,
                frames_over as f64 / n as f64 * 100.0,
            ),
        ];
        if let Some((label, avg)) = slowest {
            lines.push(format!(
                "Slowest: {} avg={}. Full details in the client log.",
                label.as_str(),
                format_duration(avg)
            ));
        }
        lines
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

struct Stats {
    min: Duration,
    avg: Duration,
    max: Duration,
    p95: Duration,
}

fn compute_stats(durations: &mut [Duration]) -> Stats {
    durations.sort_unstable();
    let n = durations.len();
    let sum: Duration = durations.iter().sum();
    let avg = sum / n as u32;
    let p95_idx = ((n as f64) * 0.95).ceil() as usize;
    let p95 = durations[p95_idx.min(n - 1)];
    Stats {
        min: durations[0],
        avg,
        max: durations[n - 1],
        p95,
    }
}

fn format_duration(d: Duration) -> String {
    let us = d.as_micros();
    if us >= 1_000 {
        format!("{:.1}ms", us as f64 / 1000.0)
    } else {
        format!("{}µs", us)
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── format_duration ──────────────────────────────────────────────────

    #[test]
    fn format_duration_sub_millisecond() {
        assert_eq!(format_duration(Duration::from_micros(0)), "0µs");
        assert_eq!(format_duration(Duration::from_micros(1)), "1µs");
        assert_eq!(format_duration(Duration::from_micros(999)), "999µs");
    }

    #[test]
    fn format_duration_millisecond_boundary() {
        // Exactly 1000 µs should switch to ms representation.
        assert_eq!(format_duration(Duration::from_micros(1_000)), "1.0ms");
    }

    #[test]
    fn format_duration_milliseconds() {
        assert_eq!(format_duration(Duration::from_micros(1_500)), "1.5ms");
        assert_eq!(format_duration(Duration::from_micros(16_667)), "16.7ms");
        assert_eq!(format_duration(Duration::from_millis(100)), "100.0ms");
    }

    // ── compute_stats ────────────────────────────────────────────────────

    #[test]
    fn compute_stats_single_element() {
        let mut v = vec![Duration::from_micros(42)];
        let s = compute_stats(&mut v);
        assert_eq!(s.min, Duration::from_micros(42));
        assert_eq!(s.avg, Duration::from_micros(42));
        assert_eq!(s.max, Duration::from_micros(42));
        assert_eq!(s.p95, Duration::from_micros(42));
    }

    #[test]
    fn compute_stats_min_avg_max() {
        // [1, 2, 3, 4, 5] µs --> min=1, avg=3, max=5
        let mut v: Vec<Duration> = (1u64..=5).map(Duration::from_micros).collect();
        let s = compute_stats(&mut v);
        assert_eq!(s.min, Duration::from_micros(1));
        assert_eq!(s.avg, Duration::from_micros(3));
        assert_eq!(s.max, Duration::from_micros(5));
    }

    #[test]
    fn compute_stats_sorted_by_function() {
        // Input out of order — function must sort before computing.
        let mut v = vec![
            Duration::from_micros(5),
            Duration::from_micros(1),
            Duration::from_micros(3),
        ];
        let s = compute_stats(&mut v);
        assert_eq!(s.min, Duration::from_micros(1));
        assert_eq!(s.max, Duration::from_micros(5));
    }

    #[test]
    fn compute_stats_p95_small_slice() {
        // n=10: p95_idx = ceil(10 * 0.95) = ceil(9.5) = 10, clamped to 9 --> last element.
        let mut v: Vec<Duration> = (1u64..=10).map(Duration::from_micros).collect();
        let s = compute_stats(&mut v);
        assert_eq!(s.p95, Duration::from_micros(10));
    }

    #[test]
    fn compute_stats_p95_larger_slice() {
        // n=100: p95_idx = ceil(100 * 0.95) = 95 --> durations[95] (0-based) = 96µs.
        let mut v: Vec<Duration> = (1u64..=100).map(Duration::from_micros).collect();
        let s = compute_stats(&mut v);
        assert_eq!(s.p95, Duration::from_micros(96));
    }

    #[test]
    fn compute_stats_average_truncates_not_rounds() {
        // [1ns, 2ns] --> sum=3ns, 3/2=1ns (truncated at nanosecond level, not 1.5ns).
        let mut v = vec![Duration::from_nanos(1), Duration::from_nanos(2)];
        let s = compute_stats(&mut v);
        assert_eq!(s.avg, Duration::from_nanos(1));
    }

    // ── PerfLabel ────────────────────────────────────────────────────────

    #[test]
    fn perf_label_as_str_all_variants() {
        let cases = [
            (PerfLabel::DrawWorld, "draw_world"),
            (PerfLabel::DrawChat, "draw_chat"),
            (PerfLabel::SyncAndDrawStatus, "sync_and_draw_status"),
            (PerfLabel::DrawHudPanels, "draw_hud_panels"),
            (PerfLabel::DrawLookPanel, "draw_look_panel"),
            (PerfLabel::DrawShopPanel, "draw_shop_panel"),
            (PerfLabel::DrawCarriedItem, "draw_carried_item"),
            (PerfLabel::DrawHelperText, "draw_helper_text"),
            (PerfLabel::RenderUi, "render_ui"),
        ];
        for (label, expected) in cases {
            assert_eq!(label.as_str(), expected, "as_str mismatch for {:?}", label);
        }
    }

    #[test]
    fn perf_label_all_covers_every_variant() {
        // Every variant must appear exactly once in ALL.
        let all_variants = [
            PerfLabel::DrawWorld,
            PerfLabel::DrawChat,
            PerfLabel::SyncAndDrawStatus,
            PerfLabel::DrawHudPanels,
            PerfLabel::DrawLookPanel,
            PerfLabel::DrawShopPanel,
            PerfLabel::DrawCarriedItem,
            PerfLabel::DrawHelperText,
            PerfLabel::RenderUi,
            PerfLabel::DrawWeather,
            PerfLabel::DrawLighting,
        ];
        assert_eq!(PerfLabel::ALL.len(), all_variants.len());
        for v in all_variants {
            assert!(
                PerfLabel::ALL.contains(&v),
                "{:?} missing from PerfLabel::ALL",
                v
            );
        }
    }

    // ── PerfProfiler — initial state ─────────────────────────────────────

    #[test]
    fn new_profiler_is_inactive() {
        let p = PerfProfiler::new();
        assert!(!p.is_active());
    }

    #[test]
    fn default_profiler_is_inactive() {
        let p = PerfProfiler::default();
        assert!(!p.is_active());
    }

    #[test]
    fn remaining_secs_without_session_is_zero() {
        let p = PerfProfiler::new();
        assert_eq!(p.remaining_secs(), 0);
    }

    // ── PerfProfiler — start / is_active / remaining_secs ────────────────

    #[test]
    fn start_makes_profiler_active() {
        let mut p = PerfProfiler::new();
        p.start();
        assert!(p.is_active());
    }

    #[test]
    fn remaining_secs_immediately_after_start_is_nonzero() {
        let mut p = PerfProfiler::new();
        p.start();
        // Should report close to PROFILE_DURATION since we just started.
        assert!(p.remaining_secs() > 0);
        assert!(p.remaining_secs() <= PROFILE_DURATION.as_secs());
    }

    #[test]
    fn start_twice_resets_frame_samples() {
        let mut p = PerfProfiler::new();
        p.start();
        // Capture one frame.
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawWorld);
        p.end_sample(PerfLabel::DrawWorld);
        p.end_frame();
        assert_eq!(p.frame_samples.len(), 1);

        // Restarting should clear the accumulated samples.
        p.start();
        assert_eq!(p.frame_samples.len(), 0);
    }

    // ── PerfProfiler — no-op when inactive ──────────────────────────────

    #[test]
    fn begin_frame_noop_when_inactive() {
        let mut p = PerfProfiler::new();
        p.begin_frame();
        assert!(p.frame_start.is_none());
    }

    #[test]
    fn begin_sample_noop_when_inactive() {
        let mut p = PerfProfiler::new();
        p.begin_sample(PerfLabel::DrawWorld);
        assert!(p.pending_sample.is_none());
    }

    #[test]
    fn end_sample_noop_when_inactive() {
        let mut p = PerfProfiler::new();
        // Calling end_sample without a paired begin_sample should not panic.
        p.end_sample(PerfLabel::DrawWorld);
        assert!(p.current_times.is_empty());
    }

    #[test]
    fn end_frame_noop_when_inactive() {
        let mut p = PerfProfiler::new();
        p.end_frame();
        assert_eq!(p.frame_samples.len(), 0);
    }

    #[test]
    fn check_expired_noop_when_inactive() {
        let mut p = PerfProfiler::new();
        assert!(p.check_expired().is_none());
        assert!(!p.is_active());
    }

    #[test]
    fn check_expired_returns_player_summary_when_window_elapses() {
        let mut p = PerfProfiler::new();
        p.start_with_duration(Duration::ZERO);
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawWorld);
        p.end_sample(PerfLabel::DrawWorld);
        p.end_frame();
        let lines = p.check_expired().expect("summary expected");
        assert!(!p.is_active());
        assert_eq!(lines.len(), 3);
        assert!(lines[2].contains("draw_world"));
    }

    // ── PerfProfiler — frame / sample lifecycle ──────────────────────────

    #[test]
    fn end_sample_without_begin_sample_is_noop() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        p.end_sample(PerfLabel::DrawChat); // no matching begin_sample
        assert!(p.current_times.is_empty());
    }

    #[test]
    fn end_frame_without_begin_frame_produces_no_sample() {
        let mut p = PerfProfiler::new();
        p.start();
        p.end_frame(); // no matching begin_frame
        assert_eq!(p.frame_samples.len(), 0);
    }

    #[test]
    fn single_frame_single_sample_is_recorded() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawWorld);
        p.end_sample(PerfLabel::DrawWorld);
        p.end_frame();

        assert_eq!(p.frame_samples.len(), 1);
        let frame = &p.frame_samples[0];
        assert_eq!(frame.function_times.len(), 1);
        assert_eq!(frame.function_times[0].0, PerfLabel::DrawWorld);
    }

    #[test]
    fn single_frame_multiple_samples_are_all_recorded() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        for label in PerfLabel::ALL {
            p.begin_sample(label);
            p.end_sample(label);
        }
        p.end_frame();

        assert_eq!(p.frame_samples.len(), 1);
        assert_eq!(
            p.frame_samples[0].function_times.len(),
            PerfLabel::ALL.len()
        );
    }

    #[test]
    fn samples_are_recorded_with_correct_labels() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawChat);
        p.end_sample(PerfLabel::DrawChat);
        p.begin_sample(PerfLabel::DrawShopPanel);
        p.end_sample(PerfLabel::DrawShopPanel);
        p.end_frame();

        let times = &p.frame_samples[0].function_times;
        assert_eq!(times[0].0, PerfLabel::DrawChat);
        assert_eq!(times[1].0, PerfLabel::DrawShopPanel);
    }

    #[test]
    fn multiple_frames_accumulate() {
        let mut p = PerfProfiler::new();
        p.start();
        for _ in 0..5 {
            p.begin_frame();
            p.begin_sample(PerfLabel::DrawWorld);
            p.end_sample(PerfLabel::DrawWorld);
            p.end_frame();
        }
        assert_eq!(p.frame_samples.len(), 5);
    }

    #[test]
    fn each_frame_sample_has_nonzero_total_frame_time() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawHudPanels);
        p.end_sample(PerfLabel::DrawHudPanels);
        p.end_frame();

        // total_frame_time is measured from begin_frame to end_frame, so it
        // must be ≥ the single sample inside it.
        let frame = &p.frame_samples[0];
        let sample_dur = frame.function_times[0].1;
        assert!(frame.total_frame_time >= sample_dur);
    }

    #[test]
    fn current_times_cleared_on_begin_frame() {
        let mut p = PerfProfiler::new();
        p.start();
        // First frame — leave current_times dirty by not calling end_frame.
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawWorld);
        p.end_sample(PerfLabel::DrawWorld);
        // Start a new frame — current_times should be cleared.
        p.begin_frame();
        assert!(p.current_times.is_empty());
    }

    // ── PerfProfiler — finish / log_summary ─────────────────────────────

    #[test]
    fn finish_deactivates_profiler() {
        let mut p = PerfProfiler::new();
        p.start();
        assert!(p.is_active());
        p.finish();
        assert!(!p.is_active());
    }

    #[test]
    fn finish_with_no_frames_does_not_panic() {
        let mut p = PerfProfiler::new();
        p.start();
        p.finish(); // log_summary handles n == 0 gracefully
    }

    #[test]
    fn finish_with_frames_does_not_panic() {
        let mut p = PerfProfiler::new();
        p.start();
        for _ in 0..3 {
            p.begin_frame();
            for label in PerfLabel::ALL {
                p.begin_sample(label);
                p.end_sample(label);
            }
            p.end_frame();
        }
        p.finish(); // log_summary must not panic with real frame data
    }

    #[test]
    fn finish_clears_in_flight_state() {
        let mut p = PerfProfiler::new();
        p.start();
        p.begin_frame();
        p.begin_sample(PerfLabel::DrawWorld);
        // Do not call end_sample / end_frame — simulate abrupt finish.
        p.finish();
        assert!(p.frame_start.is_none());
        assert!(p.pending_sample.is_none());
        assert!(p.current_times.is_empty());
    }
}
