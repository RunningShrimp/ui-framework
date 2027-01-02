//! `forma bench`: benchmark virtualized list via public `forma_rust_dsl::CollectionView`.
//!
//! Runs at least 3 full iterations, emits ALL per-run results alongside aggregate
//! `p50`/`p95`/`p99`, real RSS on Linux (`null` elsewhere), and CLI binary bytes.
//! Never cherry-picks the fastest run (`SPEC-01-R3.5`, `SPEC-01-AC8`).

use std::time::Instant;

use forma_design::{VirtualWindow, VirtualWindowState};
use forma_kernel::{FormaError, ReactiveGraph, Role};
use forma_runtime::{FrameEngine, Size};
use forma_rust_dsl::{
    CollectionView, Direction, Element, Text, View, mount, sync_semantics, update,
};
use serde::Serialize;

const VIEWPORT_W: f32 = 800.0;
const VIEWPORT_H: f32 = 600.0;
const ROW_HEIGHT: f32 = 40.0;
const VAR_ROW_TALL_HEIGHT: f32 = 104.0;
const VAR_ROW_SHORT_HEIGHT: f32 = 24.0;
const VAR_OVERSCAN: usize = 2;
const SCROLL_STEP_PX: f32 = 40.0;
/// Minimum full iterations enforced by `SPEC-01-AC8`.
pub const MIN_RUNS: usize = 3;

/// Conservative default p95 regression ceiling for `forma bench --check` (ms).
pub const DEFAULT_MAX_P95_MS: f64 = 250.0;
/// Default cold-start TTFF ceiling aligned with `PHASE-3-HARNESS-H4-BENCH-GATE.md` (ms).
pub const DEFAULT_MAX_TTFF_MS: f64 = 150.0;
/// Default steady-state RSS ceiling (20 MiB, `SPEC-V6-05-R1`/`AC4`).
pub const DEFAULT_MAX_RSS_BYTES: u64 = 20 * 1024 * 1024;
/// Default peak RSS ceiling (48 MiB, `SPEC-V6-05-R1`/`AC4`).
pub const DEFAULT_MAX_PEAK_RSS_BYTES: u64 = 48 * 1024 * 1024;

/// `forma bench` configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchConfig {
    /// Number of full iterations (`>= 3`).
    pub runs: usize,
    /// Total rows in the virtualized `CollectionView`.
    pub items: usize,
    /// Number of scroll frames per iteration.
    pub frames: usize,
    /// Opt in to GPU backend when available (`ADR-011`).
    pub gpu: bool,
    /// Emit structured JSON output.
    pub json: bool,
    /// Fail with `EXIT_GATE` if latency, TTFF, RSS, or virtualization window regresses.
    pub check: bool,
    /// Optional p95 latency ceiling in ms used when `check` is enabled.
    pub max_p95_ms: Option<f64>,
    /// Optional maximum TTFF ceiling in ms across all runs when `check` is enabled.
    pub max_ttff_ms: Option<f64>,
    /// Optional maximum peak RSS ceiling in bytes when `check` is enabled (Linux `VmHWM`).
    pub max_peak_rss_bytes: Option<u64>,
    /// Benchmark headless variable-height `VirtualWindowState` (`SPEC-V4-05-R3`).
    pub variable_height: bool,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            runs: MIN_RUNS,
            items: 1000,
            frames: 24,
            gpu: false,
            json: false,
            check: false,
            max_p95_ms: None,
            max_ttff_ms: None,
            max_peak_rss_bytes: None,
            variable_height: false,
        }
    }
}

/// Metrics captured for a single complete iteration.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BenchRun {
    /// 0-based iteration index.
    pub run_index: usize,
    /// Time to first frame (ms).
    pub ttff_ms: f64,
    /// Frame p50 latency (ms).
    pub p50_ms: f64,
    /// Frame p95 latency (ms).
    pub p95_ms: f64,
    /// Frame p99 latency (ms).
    pub p99_ms: f64,
    /// Total iteration wall duration (ms).
    pub duration_ms: f64,
    /// Active materialized window size observed at end of run.
    pub window_rows: usize,
}

/// Complete benchmark report across ALL iterations.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BenchReport {
    /// Workload identifier.
    pub workload: &'static str,
    /// Renderer backend selected (`cpu` or `gpu`).
    pub backend: &'static str,
    /// Total rows in `CollectionView`.
    pub items: usize,
    /// Scroll frames executed per run.
    pub frames_per_run: usize,
    /// All per-run measurements (never cherry-picked).
    pub runs: Vec<BenchRun>,
    /// First-run (cold) time to first frame (ms).
    pub cold_ttff_ms: f64,
    /// Worst-case time to first frame across all runs (ms).
    pub max_ttff_ms: f64,
    /// Aggregate p50 across all frame samples (ms).
    pub p50_ms: f64,
    /// Aggregate p95 across all frame samples (ms).
    pub p95_ms: f64,
    /// Aggregate p99 across all frame samples (ms).
    pub p99_ms: f64,
    /// Process resident set size in bytes (Linux `/proc/self/smaps_rollup`, macOS `mach task_info`, Windows `K32GetProcessMemoryInfo`; `null` elsewhere).
    pub rss_bytes: Option<u64>,
    /// Process peak resident set size high-water mark in bytes (Linux `VmHWM`, macOS `mach task_info`/`getrusage`, Windows `PeakWorkingSetSize`; `null` elsewhere).
    pub peak_rss_bytes: Option<u64>,
    /// Current CLI executable size in bytes.
    pub artifact_bytes: Option<u64>,
}

/// Validate `bench` configuration.
pub fn validate(config: &BenchConfig) -> Result<(), String> {
    if config.runs < MIN_RUNS {
        return Err(format!("--runs must be >= {MIN_RUNS}"));
    }
    if config.items == 0 {
        return Err("--items must be >= 1".into());
    }
    if config.frames == 0 {
        return Err("--frames must be >= 1".into());
    }
    if let Some(ms) = config.max_p95_ms
        && !(ms.is_finite() && ms > 0.0)
    {
        return Err("--max-p95-ms must be finite and > 0".into());
    }
    if let Some(ms) = config.max_ttff_ms
        && !(ms.is_finite() && ms > 0.0)
    {
        return Err("--max-ttff-ms must be finite and > 0".into());
    }
    if config.max_peak_rss_bytes == Some(0) {
        return Err("--max-peak-rss-bytes must be > 0".into());
    }
    Ok(())
}

/// Enforce regression ceilings when `config.check` is enabled (`SPEC-V4-03-R5`, `SPEC-V5-06-R3`).
pub fn check_thresholds(config: &BenchConfig, report: &BenchReport) -> Result<(), String> {
    if !config.check {
        return Ok(());
    }
    let ceiling = config.max_p95_ms.unwrap_or(DEFAULT_MAX_P95_MS);
    if !report.p95_ms.is_finite() || report.p95_ms > ceiling {
        return Err(format!(
            "bench gate failed: p95_ms={:.3} exceeds max_p95_ms={ceiling:.3}",
            report.p95_ms
        ));
    }
    let ttff_ceiling = config.max_ttff_ms.unwrap_or(DEFAULT_MAX_TTFF_MS);
    if !report.max_ttff_ms.is_finite() || report.max_ttff_ms > ttff_ceiling {
        return Err(format!(
            "bench gate failed: max_ttff_ms={:.3} exceeds max_ttff_ms={ttff_ceiling:.3}",
            report.max_ttff_ms
        ));
    }
    if report.backend == "headless-state-machine" {
        return Err("bench gate failed: backend must not be headless-state-machine".into());
    }
    let has_desktop_rss = cfg!(any(target_os = "linux", target_os = "macos", windows));
    match report.rss_bytes {
        Some(rss) if rss > DEFAULT_MAX_RSS_BYTES => {
            return Err(format!(
                "bench gate failed: rss_bytes={rss} exceeds max_rss_bytes={DEFAULT_MAX_RSS_BYTES}"
            ));
        }
        None if has_desktop_rss => {
            return Err("bench gate failed: rss_bytes unavailable on desktop OS".into());
        }
        _ => {}
    }
    let rss_ceiling = config
        .max_peak_rss_bytes
        .unwrap_or(DEFAULT_MAX_PEAK_RSS_BYTES);
    match report.peak_rss_bytes {
        Some(peak) if peak > rss_ceiling => {
            return Err(format!(
                "bench gate failed: peak_rss_bytes={peak} exceeds max_peak_rss_bytes={rss_ceiling}"
            ));
        }
        None if has_desktop_rss => {
            return Err("bench gate failed: peak_rss_bytes unavailable on desktop OS".into());
        }
        _ => {}
    }
    let max_window = max_window_rows_for_workload(report.workload).min(report.items);
    if report
        .runs
        .iter()
        .any(|run| run.window_rows == 0 || run.window_rows > max_window)
    {
        return Err(format!(
            "bench gate failed: virtualization window_rows exceeds bound (max={max_window}, items={})",
            report.items
        ));
    }
    Ok(())
}

/// Maximum materialized row count allowed for `workload` given viewport height,
/// minimum row height, and overscan (`+ 1` for fractional-offset boundary straddle).
#[must_use]
pub fn max_window_rows_for_workload(workload: &str) -> usize {
    if workload == "virtual-window-variable" {
        // `VirtualWindowState::window()` applies symmetric `overscan` on both sides.
        (VIEWPORT_H / VAR_ROW_SHORT_HEIGHT).ceil() as usize + 2 * VAR_OVERSCAN + 1
    } else {
        // `CollectionView::window()` applies trailing `DEFAULT_OVERSCAN`.
        (VIEWPORT_H / ROW_HEIGHT).ceil() as usize + CollectionView::DEFAULT_OVERSCAN + 1
    }
}

/// Nearest-rank percentile (`ceil(p * n)`) for `p` in `[0.0, 1.0]`.
#[must_use]
pub fn percentile(samples: &[f64], p: f64) -> Option<f64> {
    if samples.is_empty() || !(0.0..=1.0).contains(&p) {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (p * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted.get(rank - 1).copied()
}

/// Read resident set size on Linux (`/proc/self/smaps_rollup`), macOS (`mach task_info`),
/// and Windows (`K32GetProcessMemoryInfo`); returns `None` safely elsewhere (`SPEC-V6-05-R2`).
#[must_use]
pub fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
        let rss_line = text.lines().find(|line| line.starts_with("Rss:"))?;
        let kib: u64 = rss_line.split_whitespace().nth(1)?.parse().ok()?;
        kib.checked_mul(1024)
    }
    #[cfg(target_os = "macos")]
    {
        forma_platform::macos::resident_bytes()
    }
    #[cfg(windows)]
    {
        forma_platform::win32::resident_bytes()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_proc_status_vmhwm_bytes(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("VmHWM:"))?;
    let mut parts = line.split_whitespace();
    if parts.next() != Some("VmHWM:") {
        return None;
    }
    let kib: u64 = parts.next()?.parse().ok()?;
    if parts.next() != Some("kB") {
        return None;
    }
    kib.checked_mul(1024)
}

/// Read peak resident set size on Linux (`VmHWM`), macOS (`mach task_info` / `getrusage`),
/// and Windows (`PeakWorkingSetSize`); returns `None` safely elsewhere (`SPEC-V6-05-R2`).
#[must_use]
pub fn peak_resident_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        parse_proc_status_vmhwm_bytes(&text)
    }
    #[cfg(target_os = "macos")]
    {
        forma_platform::macos::peak_resident_bytes()
    }
    #[cfg(windows)]
    {
        forma_platform::win32::peak_resident_bytes()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

/// Read current CLI binary size in bytes.
#[must_use]
pub fn artifact_bytes() -> Option<u64> {
    std::env::current_exe()
        .ok()?
        .metadata()
        .ok()
        .map(|meta| meta.len())
}

fn collection_view(items: usize, scroll_offset: f32) -> (View, usize) {
    let collection = CollectionView::new("bench-list", items, |index| {
        View::from(Text::new(format!("Row {}", index + 1)))
    })
    .height(VIEWPORT_H)
    .row_height(ROW_HEIGHT)
    .scroll_offset(scroll_offset);
    let (first, end) = collection.window();
    (View::from(collection), end.saturating_sub(first))
}

fn measure_run(
    run_index: usize,
    config: &BenchConfig,
    all_samples: &mut Vec<f64>,
) -> Result<(BenchRun, &'static str), FormaError> {
    let run_start = Instant::now();
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let (backend, backend_name) =
        forma_render::make_backend_named(VIEWPORT_W as u16, VIEWPORT_H as u16, config.gpu);
    engine.set_backend(backend);

    let (initial_view, mut window_rows) = collection_view(config.items, 0.0);
    let mut mounted = mount(&mut engine, None, &initial_view)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;
    let ttff_ms = run_start.elapsed().as_secs_f64() * 1000.0;

    let mut samples = Vec::with_capacity(config.frames);
    let max_offset = (config.items as f32 * ROW_HEIGHT - VIEWPORT_H).max(0.0);
    for frame in 1..=config.frames {
        let offset = (frame as f32 * SCROLL_STEP_PX) % (max_offset + ROW_HEIGHT);
        let frame_start = Instant::now();
        let (view, rows) = collection_view(config.items, offset);
        window_rows = window_rows.max(rows);
        update(&mut engine, &mut mounted, &view)?;
        sync_semantics(&mut engine, &mounted.semantics)?;
        engine.tick(&graph, mounted.root)?;
        let ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        samples.push(ms);
        all_samples.push(ms);
    }

    Ok((
        BenchRun {
            run_index,
            ttff_ms,
            p50_ms: percentile(&samples, 0.50).unwrap_or(0.0),
            p95_ms: percentile(&samples, 0.95).unwrap_or(0.0),
            p99_ms: percentile(&samples, 0.99).unwrap_or(0.0),
            duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
            window_rows,
        },
        backend_name,
    ))
}

fn variable_window_view(vw: &VirtualWindowState, win: VirtualWindow) -> View {
    let mut list = Element::new(Role::List, "bench-variable-list")
        .key("bench-variable-list")
        .direction(Direction::Column)
        .height(VIEWPORT_H)
        .scroll_offset(vw.scroll_offset().max(0.0))
        .clip();
    if win.top_spacer > 0.0 {
        list = list.push(
            Element::new(Role::Generic, "")
                .key("__spacer_top")
                .height(win.top_spacer)
                .no_shrink(),
        );
    }
    for index in win.start..win.end {
        let row_h = vw.item_height(index);
        list = list.push(
            Element::new(Role::ListItem, format!("Row {}", index + 1))
                .key(format!("row-{index}"))
                .height(row_h)
                .no_shrink()
                .push(View::from(Text::new(format!("Row {}", index + 1)))),
        );
    }
    if win.bottom_spacer > 0.0 {
        list = list.push(
            Element::new(Role::Generic, "")
                .key("__spacer_bottom")
                .height(win.bottom_spacer)
                .no_shrink(),
        );
    }
    View::Element(list)
}

fn measure_variable_window_run(
    run_index: usize,
    config: &BenchConfig,
    all_samples: &mut Vec<f64>,
) -> Result<(BenchRun, &'static str), FormaError> {
    let run_start = Instant::now();
    let mut vw =
        VirtualWindowState::new(config.items, ROW_HEIGHT, VIEWPORT_H).with_overscan(VAR_OVERSCAN);
    for idx in 0..config.items {
        if idx % 7 == 0 {
            vw.record_height(idx, VAR_ROW_TALL_HEIGHT);
        } else if idx % 5 == 0 {
            vw.record_height(idx, VAR_ROW_SHORT_HEIGHT);
        }
    }
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let (backend, backend_name) =
        forma_render::make_backend_named(VIEWPORT_W as u16, VIEWPORT_H as u16, config.gpu);
    engine.set_backend(backend);

    let initial_win = vw.window();
    let _warm = vw.reconcile_slots();
    let initial_view = variable_window_view(&vw, initial_win);
    let mut mounted = mount(&mut engine, None, &initial_view)?;
    sync_semantics(&mut engine, &mounted.semantics)?;
    engine.tick(&graph, mounted.root)?;
    let ttff_ms = run_start.elapsed().as_secs_f64() * 1000.0;

    let max_scroll = vw.max_scroll();
    let next_section = Some(config.items.min(50));
    let mut samples = Vec::with_capacity(config.frames);
    let mut window_rows = vw.active_slot_count();
    for frame in 1..=config.frames {
        let offset = if max_scroll > 0.0 {
            ((frame as f64) / (config.frames as f64) * f64::from(max_scroll)) as f32
        } else {
            0.0
        };
        let frame_start = Instant::now();
        vw.set_scroll_offset(offset);
        let win = vw.window();
        let _slots = vw.reconcile_slots();
        let _sticky = vw.sticky_header_y(0, next_section, 32.0);
        window_rows = window_rows.max(vw.active_slot_count());
        let view = variable_window_view(&vw, win);
        update(&mut engine, &mut mounted, &view)?;
        sync_semantics(&mut engine, &mounted.semantics)?;
        engine.tick(&graph, mounted.root)?;
        let ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        samples.push(ms);
        all_samples.push(ms);
    }

    Ok((
        BenchRun {
            run_index,
            ttff_ms,
            p50_ms: percentile(&samples, 0.50).unwrap_or(0.0),
            p95_ms: percentile(&samples, 0.95).unwrap_or(0.0),
            p99_ms: percentile(&samples, 0.99).unwrap_or(0.0),
            duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
            window_rows,
        },
        backend_name,
    ))
}

/// Execute all benchmark iterations and aggregate honestly across every sample.
pub fn run_bench(config: &BenchConfig) -> Result<BenchReport, FormaError> {
    if let Err(msg) = validate(config) {
        return Err(FormaError::InvalidOperation { reason: msg });
    }
    let mut runs = Vec::with_capacity(config.runs);
    let mut all_samples = Vec::with_capacity(config.runs.saturating_mul(config.frames));
    let mut backend_name = "cpu";
    let workload = if config.variable_height {
        "virtual-window-variable"
    } else {
        "collection-view"
    };
    for i in 0..config.runs {
        let (run, name) = if config.variable_height {
            measure_variable_window_run(i, config, &mut all_samples)?
        } else {
            measure_run(i, config, &mut all_samples)?
        };
        backend_name = name;
        runs.push(run);
    }
    let cold_ttff_ms = runs.first().map_or(0.0, |r| r.ttff_ms);
    let max_ttff_ms = runs.iter().map(|r| r.ttff_ms).fold(0.0_f64, f64::max);
    Ok(BenchReport {
        workload,
        backend: backend_name,
        items: config.items,
        frames_per_run: config.frames,
        runs,
        cold_ttff_ms,
        max_ttff_ms,
        p50_ms: percentile(&all_samples, 0.50).unwrap_or(0.0),
        p95_ms: percentile(&all_samples, 0.95).unwrap_or(0.0),
        p99_ms: percentile(&all_samples, 0.99).unwrap_or(0.0),
        rss_bytes: resident_bytes(),
        peak_rss_bytes: peak_resident_bytes(),
        artifact_bytes: artifact_bytes(),
    })
}

/// Render human-readable benchmark summary.
#[must_use]
pub fn render_text(report: &BenchReport) -> String {
    let mut out = format!(
        "bench: workload={} backend={} items={} runs={} frames_per_run={}\n",
        report.workload,
        report.backend,
        report.items,
        report.runs.len(),
        report.frames_per_run
    );
    for run in &report.runs {
        out.push_str(&format!(
            "  run {}: ttff={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms duration={:.2}ms window={}\n",
            run.run_index,
            run.ttff_ms,
            run.p50_ms,
            run.p95_ms,
            run.p99_ms,
            run.duration_ms,
            run.window_rows
        ));
    }
    out.push_str(&format!(
        "  aggregate: cold_ttff={:.2}ms max_ttff={:.2}ms p50={:.2}ms p95={:.2}ms p99={:.2}ms rss_bytes={:?} peak_rss_bytes={:?} artifact_bytes={:?}\n",
        report.cold_ttff_ms,
        report.max_ttff_ms,
        report.p50_ms,
        report.p95_ms,
        report.p99_ms,
        report.rss_bytes,
        report.peak_rss_bytes,
        report.artifact_bytes
    ));
    out
}

/// Render JSON benchmark report.
pub fn render_json(report: &BenchReport) -> Result<String, FormaError> {
    serde_json::to_string_pretty(report).map_err(|e| FormaError::InvalidOperation {
        reason: format!("bench json serialize failed: {e}"),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn bench_reports_all_runs_without_cherry_picking() {
        let config = BenchConfig {
            runs: 3,
            items: 200,
            frames: 4,
            gpu: false,
            json: true,
            check: false,
            max_p95_ms: None,
            max_ttff_ms: None,
            max_peak_rss_bytes: None,
            variable_height: false,
        };
        let report = run_bench(&config).unwrap();
        assert_eq!(report.runs.len(), 3);
        let max_run_p99 = report.runs.iter().map(|r| r.p99_ms).fold(0.0_f64, f64::max);
        assert!(
            report.p99_ms <= max_run_p99 + 1e-6,
            "aggregate p99 {} must come from combined samples (max run p99 {max_run_p99})",
            report.p99_ms
        );
        let json: serde_json::Value = serde_json::from_str(&render_json(&report).unwrap()).unwrap();
        assert_eq!(json["runs"].as_array().unwrap().len(), 3);
        assert!(json.get("cold_ttff_ms").is_some());
        assert!(json.get("max_ttff_ms").is_some());
        assert!(json.get("p50_ms").is_some());
        assert!(json.get("p95_ms").is_some());
        assert!(json.get("p99_ms").is_some());
        assert!(json.get("rss_bytes").is_some());
        assert!(json.get("peak_rss_bytes").is_some());
        if cfg!(target_os = "linux") {
            assert!(!json["rss_bytes"].is_null(), "Linux must report real RSS");
            assert!(
                !json["peak_rss_bytes"].is_null(),
                "Linux must report real peak RSS (VmHWM)"
            );
        }
        assert!(json["artifact_bytes"].as_u64().unwrap() > 0);
    }

    #[test]
    fn validate_rejects_fewer_than_three_runs() {
        assert!(
            validate(&BenchConfig {
                runs: 2,
                ..BenchConfig::default()
            })
            .is_err()
        );
    }

    #[test]
    fn bench_check_enforces_p95_threshold() {
        let report = BenchReport {
            workload: "collection-view",
            backend: "cpu",
            items: 100,
            frames_per_run: 4,
            runs: vec![BenchRun {
                run_index: 0,
                ttff_ms: 12.0,
                p50_ms: 2.0,
                p95_ms: 5.0,
                p99_ms: 6.0,
                duration_ms: 10.0,
                window_rows: 16,
            }],
            cold_ttff_ms: 12.0,
            max_ttff_ms: 12.0,
            p50_ms: 2.0,
            p95_ms: 5.0,
            p99_ms: 6.0,
            rss_bytes: Some(8 * 1024 * 1024),
            peak_rss_bytes: Some(12 * 1024 * 1024),
            artifact_bytes: Some(1),
        };
        let ok_cfg = BenchConfig {
            check: true,
            max_p95_ms: Some(10.0),
            max_ttff_ms: Some(150.0),
            max_peak_rss_bytes: Some(20 * 1024 * 1024),
            ..BenchConfig::default()
        };
        assert!(check_thresholds(&ok_cfg, &report).is_ok());

        let fail_cfg = BenchConfig {
            check: true,
            max_p95_ms: Some(1.0),
            ..BenchConfig::default()
        };
        assert!(check_thresholds(&fail_cfg, &report).is_err());

        let ttff_fail = check_thresholds(
            &BenchConfig {
                check: true,
                max_ttff_ms: Some(5.0),
                ..BenchConfig::default()
            },
            &report,
        )
        .unwrap_err();
        assert!(ttff_fail.contains("ttff_ms"), "{ttff_fail}");

        let rss_fail = check_thresholds(
            &BenchConfig {
                check: true,
                max_peak_rss_bytes: Some(10 * 1024 * 1024),
                ..BenchConfig::default()
            },
            &report,
        )
        .unwrap_err();
        assert!(rss_fail.contains("peak_rss_bytes"), "{rss_fail}");

        assert!(
            validate(&BenchConfig {
                max_p95_ms: Some(f64::NAN),
                ..BenchConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&BenchConfig {
                max_p95_ms: Some(0.0),
                ..BenchConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&BenchConfig {
                max_ttff_ms: Some(f64::NAN),
                ..BenchConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&BenchConfig {
                max_ttff_ms: Some(0.0),
                ..BenchConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&BenchConfig {
                max_ttff_ms: Some(-1.0),
                ..BenchConfig::default()
            })
            .is_err()
        );
        assert!(
            validate(&BenchConfig {
                max_peak_rss_bytes: Some(0),
                ..BenchConfig::default()
            })
            .is_err()
        );

        let no_rss = BenchReport {
            peak_rss_bytes: None,
            ..report.clone()
        };
        let no_rss_res = check_thresholds(&ok_cfg, &no_rss);
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            let err = no_rss_res.unwrap_err();
            assert!(err.contains("peak_rss_bytes"), "{err}");
        } else {
            assert!(no_rss_res.is_ok());
        }
    }

    #[test]
    fn bench_check_rejects_oversized_window_rows() {
        let base_run = BenchRun {
            run_index: 0,
            ttff_ms: 10.0,
            p50_ms: 1.0,
            p95_ms: 2.0,
            p99_ms: 3.0,
            duration_ms: 50.0,
            window_rows: 17,
        };
        let check_cfg = BenchConfig {
            check: true,
            ..BenchConfig::default()
        };
        let col_ok = BenchReport {
            workload: "collection-view",
            backend: "vello_cpu_headless",
            items: 100_000,
            frames_per_run: 500,
            runs: vec![BenchRun {
                window_rows: 18,
                ..base_run.clone()
            }],
            cold_ttff_ms: 10.0,
            max_ttff_ms: 10.0,
            p50_ms: 1.0,
            p95_ms: 2.0,
            p99_ms: 3.0,
            rss_bytes: Some(12 * 1024 * 1024),
            peak_rss_bytes: Some(16 * 1024 * 1024),
            artifact_bytes: Some(1),
        };
        assert!(check_thresholds(&check_cfg, &col_ok).is_ok());

        let col_over = BenchReport {
            runs: vec![BenchRun {
                window_rows: 19,
                ..base_run.clone()
            }],
            ..col_ok.clone()
        };
        let col_err = check_thresholds(&check_cfg, &col_over).unwrap_err();
        assert!(col_err.contains("window_rows"), "{col_err}");

        let var_ok = BenchReport {
            workload: "virtual-window-variable",
            runs: vec![BenchRun {
                window_rows: 30,
                ..base_run.clone()
            }],
            ..col_ok.clone()
        };
        assert!(check_thresholds(&check_cfg, &var_ok).is_ok());

        let var_over = BenchReport {
            workload: "virtual-window-variable",
            runs: vec![BenchRun {
                window_rows: 31,
                ..base_run
            }],
            ..col_ok
        };
        let var_err = check_thresholds(&check_cfg, &var_over).unwrap_err();
        assert!(var_err.contains("window_rows"), "{var_err}");
    }

    #[test]
    fn parse_proc_status_vmhwm_bytes_handles_valid_missing_and_overflow() {
        assert_eq!(
            parse_proc_status_vmhwm_bytes(
                "Name:\tforma\nVmHWM:\t   10240 kB\nVmRSS:\t   9000 kB\n"
            ),
            Some(10_485_760)
        );
        // Unit must strictly be `kB`.
        assert_eq!(parse_proc_status_vmhwm_bytes("VmHWM:\t   10240 MB\n"), None);
        assert_eq!(parse_proc_status_vmhwm_bytes("VmHWM:\t   10240\n"), None);
        assert_eq!(parse_proc_status_vmhwm_bytes("Name:\tforma\n"), None);
        assert_eq!(
            parse_proc_status_vmhwm_bytes("VmHWM:\tnotanumber kB\n"),
            None
        );
        assert_eq!(
            parse_proc_status_vmhwm_bytes(&format!("VmHWM:\t{} kB\n", u64::MAX)),
            None
        );
    }

    #[test]
    fn bench_variable_height_reports_virtual_window_workload() {
        let config = BenchConfig {
            runs: 3,
            items: 1000,
            frames: 8,
            variable_height: true,
            ..BenchConfig::default()
        };
        let report = run_bench(&config).unwrap();
        assert_eq!(report.workload, "virtual-window-variable");
        assert_ne!(report.backend, "headless-state-machine");
        assert_eq!(report.runs.len(), 3);
        let max_window_rows = max_window_rows_for_workload(report.workload);
        for run in &report.runs {
            assert!(
                run.window_rows > 0 && run.window_rows <= max_window_rows,
                "window_rows={} must be within 1..={max_window_rows}",
                run.window_rows
            );
        }
    }

    #[test]
    fn peak_resident_bytes_returns_nonzero_on_desktop_os() {
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            let rss = resident_bytes().expect("resident_bytes() must be Some on desktop OS");
            let peak =
                peak_resident_bytes().expect("peak_resident_bytes() must be Some on desktop OS");
            assert!(rss > 0, "resident_bytes must be > 0");
            assert!(peak > 0, "peak_resident_bytes must be > 0");
            assert!(
                (1024 * 1024..16 * 1024 * 1024 * 1024).contains(&peak),
                "peak_resident_bytes={peak} out of sane byte range"
            );
        }
    }

    #[test]
    fn default_max_peak_rss_ceiling_is_48_mib() {
        assert_eq!(DEFAULT_MAX_PEAK_RSS_BYTES, 48 * 1024 * 1024);
        let report = BenchReport {
            workload: "collection-view",
            backend: "vello_cpu_headless",
            items: 100_000,
            frames_per_run: 500,
            runs: vec![BenchRun {
                run_index: 0,
                ttff_ms: 10.0,
                p50_ms: 1.0,
                p95_ms: 2.0,
                p99_ms: 3.0,
                duration_ms: 50.0,
                window_rows: 17,
            }],
            cold_ttff_ms: 10.0,
            max_ttff_ms: 10.0,
            p50_ms: 1.0,
            p95_ms: 2.0,
            p99_ms: 3.0,
            rss_bytes: Some(15 * 1024 * 1024),
            peak_rss_bytes: Some(48 * 1024 * 1024 + 1),
            artifact_bytes: Some(1),
        };
        let err = check_thresholds(
            &BenchConfig {
                check: true,
                ..BenchConfig::default()
            },
            &report,
        )
        .unwrap_err();
        assert!(err.contains("peak_rss_bytes"), "{err}");
    }
}
