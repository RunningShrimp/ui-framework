//! `forma capture`: deterministic offscreen capture, overlays, and cross-backend golden matrix.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use forma_ax::journal::sha256_hex;
use forma_ax::{AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, TOOL_CAPTURE_FRAME};
use forma_kernel::{
    Affine2D, ColorSpace, FormaError, GlyphRunData, ImageBuffer, ImageFit, Paint, PixelBuffer,
    PositionedGlyph, ReactiveGraph, RecordedSceneFrame, Rect, RenderBackend, RoundedClip,
    SceneItem, Stroke, WideColor,
};
use forma_render::{CpuBackend, decode_png, encode_png};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::attach::{AttachTarget, send_tool_call};
use crate::inspect::{DEFAULT_STORY, VIEWPORT_H, VIEWPORT_W, build_story_with_backend};
use crate::{CliError, EXIT_GATE, EXIT_IO, EXIT_OK};

const SSIM_C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
const SSIM_C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
const SSIM_WINDOW: usize = 8;
const MAX_PNG_WIRE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PNG_DIM: u32 = 4096;
const MAX_PNG_DECODED_BYTES: usize = 16 * 1024 * 1024;
const WEB_STAGE_W: u32 = 1120;
const WEB_STAGE_H: u32 = 700;
const GOLDEN_FONT_ID: u64 = 42;
const NOTO_SANS_TTF: &[u8] = include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");

/// Maximum allowed per-channel absolute difference for golden pixel verification (`SPEC-V4-06-R3`).
pub const MAX_CHANNEL_DIFF_LIMIT: u8 = 2;
/// Minimum required windowed luminance SSIM for golden pixel verification (`SPEC-V4-06-R3`).
pub const MIN_SSIM_THRESHOLD: f64 = 0.995;

/// All supported non-mutating diagnostic overlay layers (`forma-ax` `capture_frame`).
pub const ALL_OVERLAYS: &[&str] = &["hit_rects", "voronoi", "apca", "focus_order", "ax_tags"];
/// All supported `--backends` tokens.
pub const ALL_BACKENDS: &[&str] = &["cpu", "gpu", "web", "sim"];
/// Deterministic CPU/GPU golden scene names (`320×240` @ DPR=1; `dpr_2x` is `640×480` @ DPR=2).
pub const CPU_GPU_SCENES: &[&str] = &[
    "default",
    "primitives",
    "glyph-atlas",
    "backdrop_blur",
    "wide_color",
    "dpr_2x",
];
/// Real headless Chrome CDP Web golden scene name (`1120×700`, `DPR=1`).
pub const WEB_SCENES: &[&str] = &["workbench-default"];
/// Current golden manifest schema version (`SPEC-V5-06-R3`).
pub const GOLDEN_MANIFEST_SCHEMA_VERSION: u64 = 2;
/// Canonical OS/target matrix entries declared in `tests/goldens/manifest.json` (`>= 5` runnable OS targets plus simulator slots).
pub const KNOWN_PLATFORMS: &[&str] = &[
    "macos-aarch64",
    "linux-wayland",
    "linux-x11",
    "windows-x64",
    "web-chromium",
    "ios-sim",
    "android-emu",
    "harmonyos-pc",
    "harmonyos-mobile",
];
const WIDE_COLOR_PRECISION_NOTE: &str = "PNG stores 8-bit sRGB tone-mapped/gamut-mapped projection; unclamped FP16 headroom verified by Task 2 GPU test";

/// Static dimensions, DPR, and working color space metadata for a golden scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneMeta {
    /// Physical pixel width.
    pub width: u32,
    /// Physical pixel height.
    pub height: u32,
    /// Device pixel ratio baked into geometry.
    pub dpr: f32,
    /// Color space identifier written into `manifest.json`.
    pub color_space: &'static str,
}

/// Return dimensions, DPR, and color space metadata for a named golden scene.
#[must_use]
pub fn scene_metadata(scene: &str) -> SceneMeta {
    match scene {
        "wide_color" => SceneMeta {
            width: VIEWPORT_W as u32,
            height: VIEWPORT_H as u32,
            dpr: 1.0,
            color_space: "display-p3-extended-linear",
        },
        "dpr_2x" => SceneMeta {
            width: (VIEWPORT_W as u32) * 2,
            height: (VIEWPORT_H as u32) * 2,
            dpr: 2.0,
            color_space: "srgb",
        },
        "workbench-default" => SceneMeta {
            width: WEB_STAGE_W,
            height: WEB_STAGE_H,
            dpr: 1.0,
            color_space: "srgb",
        },
        _ => SceneMeta {
            width: VIEWPORT_W as u32,
            height: VIEWPORT_H as u32,
            dpr: 1.0,
            color_space: "srgb",
        },
    }
}

/// Validate a `--platform` identifier (`[a-z0-9-]+`, non-empty) to prevent path traversal.
pub fn validate_platform_id(raw: &str) -> Result<String, CliError> {
    if raw.is_empty()
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(CliError::usage(format!(
            "invalid --platform `{raw}` (expected non-empty lowercase ASCII [a-z0-9-]+)"
        )));
    }
    Ok(raw.to_owned())
}

/// Detect the canonical golden matrix platform ID for the current host.
#[must_use]
pub fn default_platform_id() -> String {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-aarch64".to_owned(),
        ("windows", "x86_64") => "windows-x64".to_owned(),
        ("linux", arch) => {
            if std::env::var("WAYLAND_DISPLAY")
                .ok()
                .is_some_and(|v| !v.is_empty())
            {
                "linux-wayland".to_owned()
            } else if std::env::var("DISPLAY").ok().is_some_and(|v| !v.is_empty()) {
                "linux-x11".to_owned()
            } else {
                format!("linux-{arch}")
            }
        }
        (os, arch) => format!("{os}-{arch}"),
    }
}

fn host_platform_id() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn entry_platform_for(backend: CaptureBackend, active_platform: &str) -> String {
    if backend == CaptureBackend::Web {
        "web-chromium".to_owned()
    } else {
        active_platform.to_owned()
    }
}

fn validate_relative_golden_path(rel: &str) -> Result<PathBuf, CliError> {
    if rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.contains('%')
        || rel.starts_with('/')
    {
        return Err(CliError::new(
            EXIT_IO,
            format!("invalid relative golden path `{rel}`"),
        ));
    }
    let path = Path::new(rel);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(CliError::new(
            EXIT_IO,
            format!("non-normal relative golden path `{rel}`"),
        ));
    }
    Ok(path.to_path_buf())
}

/// Supported backend matrix targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureBackend {
    /// Deterministic `vello_cpu` offscreen backend.
    Cpu,
    /// Real headless `wgpu` + `vello` GPU backend (never substituted with CPU).
    Gpu,
    /// Real headless Chrome CDP capture of `forma-shell-web-demo`.
    Web,
    /// Simulator target (reports honest `runner-pending` when no simulator runner is attached).
    Sim,
}

impl CaptureBackend {
    /// Canonical lowercase backend token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Web => "web",
            Self::Sim => "sim",
        }
    }

    fn scenes(self) -> &'static [&'static str] {
        match self {
            Self::Cpu | Self::Gpu => CPU_GPU_SCENES,
            Self::Web => WEB_SCENES,
            Self::Sim => &["default"],
        }
    }
}

/// Per-frame comparison metrics between expected and actual straight RGBA8 buffers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PixelMetrics {
    /// Maximum absolute difference across all channels (`0..=255`).
    pub max_channel_diff: u8,
    /// Mean absolute difference across all bytes (`0.0..=255.0`).
    pub mean_abs_err: f64,
    /// Windowed luminance SSIM (`0.0..=1.0` for matching non-empty inputs).
    pub ssim: f64,
}

/// Legacy single-backend `forma capture --baseline <DIR>` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureConfig {
    /// Target app or in-process story to capture.
    pub target: AttachTarget,
    /// Directory containing baseline `forma-capture.{png,rgba}` and `meta.json`.
    pub baseline_dir: PathBuf,
    /// Verify against existing baseline instead of writing a new one.
    pub check: bool,
    /// Optional non-mutating diagnostic overlay layers.
    pub overlays: Vec<String>,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.to_owned(),
                driver: None,
            },
            baseline_dir: PathBuf::from("."),
            check: false,
            overlays: Vec::new(),
        }
    }
}

/// Cross-backend golden matrix `forma capture --backends <CSV>` configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendCaptureConfig {
    /// Requested backends (validated, de-duplicated, order-preserving).
    pub backends: Vec<CaptureBackend>,
    /// Optional scene filter (empty = all scenes for each backend).
    pub scenes: Vec<String>,
    /// Golden root directory (defaults to `tests/goldens`).
    pub goldens_dir: PathBuf,
    /// Write/update goldens instead of verifying.
    pub update: bool,
    /// Optional prebuilt wasm-bindgen pkg directory for `web` capture.
    pub web_pkg: Option<PathBuf>,
    /// Target platform ID (e.g. `macos-aarch64`, `linux-wayland`, `windows-x64`); `None` auto-detects host.
    pub platform: Option<String>,
}

/// Parse and validate a comma-separated `--overlay` flag value.
pub fn parse_overlay_csv(raw: &str) -> Result<Vec<String>, CliError> {
    let mut out = Vec::new();
    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !ALL_OVERLAYS.contains(&item) {
            return Err(CliError::usage(format!(
                "unknown overlay `{item}` (expected {})",
                ALL_OVERLAYS.join(",")
            )));
        }
        if !out.iter().any(|existing: &String| existing == item) {
            out.push(item.to_owned());
        }
    }
    Ok(out)
}

/// Parse and validate a comma-separated `--backends` flag value.
pub fn parse_backends_csv(raw: &str) -> Result<Vec<CaptureBackend>, CliError> {
    let mut out = Vec::new();
    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let backend = match item {
            "cpu" => CaptureBackend::Cpu,
            "gpu" => CaptureBackend::Gpu,
            "web" => CaptureBackend::Web,
            "sim" => CaptureBackend::Sim,
            other => {
                return Err(CliError::usage(format!(
                    "unknown backend `{other}` (expected {})",
                    ALL_BACKENDS.join(",")
                )));
            }
        };
        if !out.contains(&backend) {
            out.push(backend);
        }
    }
    if out.is_empty() {
        return Err(CliError::usage(format!(
            "--backends must not be empty (expected {})",
            ALL_BACKENDS.join(",")
        )));
    }
    Ok(out)
}

/// Parse and validate a comma-separated `--scenes` flag value.
pub fn parse_scenes_csv(raw: &str) -> Result<Vec<String>, CliError> {
    let mut out = Vec::new();
    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !CPU_GPU_SCENES.contains(&item) && !WEB_SCENES.contains(&item) {
            return Err(CliError::usage(format!(
                "unknown scene `{item}` (expected {},{})",
                CPU_GPU_SCENES.join(","),
                WEB_SCENES.join(",")
            )));
        }
        if !out.iter().any(|existing: &String| existing == item) {
            out.push(item.to_owned());
        }
    }
    if out.is_empty() {
        return Err(CliError::usage("--scenes must not be empty"));
    }
    Ok(out)
}

/// Compare two straight RGBA8 buffers of identical non-empty `(width, height)`.
///
/// Zero dimensions, dimension mismatch, overflow, or `w * h * 4 != buf.len()` returns
/// `PixelMetrics { max_channel_diff: 255, mean_abs_err: 255.0, ssim: 0.0 }`.
#[must_use]
pub fn compute_pixel_metrics(
    expected: &[u8],
    actual: &[u8],
    exp_size: (u32, u32),
    act_size: (u32, u32),
) -> PixelMetrics {
    let worst = PixelMetrics {
        max_channel_diff: 255,
        mean_abs_err: 255.0,
        ssim: 0.0,
    };
    if exp_size.0 == 0 || exp_size.1 == 0 || exp_size != act_size {
        return worst;
    }
    let expected_len = (exp_size.0 as usize)
        .checked_mul(exp_size.1 as usize)
        .and_then(|px| px.checked_mul(4));
    if expected_len != Some(expected.len()) || expected_len != Some(actual.len()) {
        return worst;
    }
    let mut max_diff = 0u8;
    let mut sum_diff = 0u64;
    for (&e, &a) in expected.iter().zip(actual.iter()) {
        let d = e.abs_diff(a);
        if d > max_diff {
            max_diff = d;
        }
        sum_diff = sum_diff.saturating_add(u64::from(d));
    }
    let mean_abs_err = sum_diff as f64 / expected.len() as f64;
    let ssim_val = ssim(expected, actual, exp_size.0, exp_size.1);
    PixelMetrics {
        max_channel_diff: max_diff,
        mean_abs_err,
        ssim: ssim_val,
    }
}

fn metrics_pass(metrics: &PixelMetrics) -> bool {
    metrics.max_channel_diff <= MAX_CHANNEL_DIFF_LIMIT
        && metrics.ssim.is_finite()
        && metrics.ssim >= MIN_SSIM_THRESHOLD
}

/// Rendered frame plus deterministic hashes.
pub struct CapturedFrame {
    /// PNG bytes.
    pub png: Vec<u8>,
    /// Raw RGBA bytes (empty if remote protocol returned PNG only).
    pub rgba: Vec<u8>,
    /// JSON metadata.
    pub meta: String,
    /// Width in px.
    pub width: u32,
    /// Height in px.
    pub height: u32,
    /// SHA-256 of raw RGBA bytes (empty if remote protocol returned PNG only).
    pub rgba_sha256: String,
    /// SHA-256 of PNG bytes.
    pub png_sha256: String,
}

#[derive(Clone)]
struct BackendCapturedFrame {
    backend: CaptureBackend,
    renderer: String,
    scene: String,
    buffer: PixelBuffer,
    png: Vec<u8>,
    #[cfg_attr(not(test), allow(dead_code))]
    encoded_blurs: Option<u32>,
    hdr_target_format: Option<String>,
}

#[derive(Serialize)]
struct CaptureThresholds {
    max_channel_diff: u8,
    min_ssim: f64,
}

#[derive(Serialize)]
struct BackendResultEntry {
    platform: String,
    backend: String,
    renderer: String,
    scene: String,
    width: u32,
    height: u32,
    max_channel_diff: u8,
    mean_abs_err: f64,
    ssim: f64,
    status: String,
    pass: bool,
    error: Option<String>,
}

#[derive(Serialize)]
struct BackendMatrixReport {
    schema_version: u32,
    mode: String,
    platform: String,
    thresholds: CaptureThresholds,
    overall_pass: bool,
    results: Vec<BackendResultEntry>,
}

struct NoopActions;

impl AgentActionDispatcher for NoopActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::InvalidOperation {
            reason: "capture is read-only".into(),
        })
    }
}

/// Render a ticked engine via `CpuBackend` and encode PNG + hashes.
pub fn render(engine: &mut FrameEngine, story_id: &str) -> Result<CapturedFrame, FormaError> {
    let buffer = engine.capture_rgba()?;
    let png = encode_png(&buffer)?;
    let rgba_sha256 = sha256_hex(&buffer.rgba);
    let png_sha256 = sha256_hex(&png);
    let mut meta = Map::new();
    meta.insert("height".into(), Value::from(buffer.height));
    meta.insert("node_count".into(), Value::from(engine.ax().len()));
    meta.insert("png_sha256".into(), Value::String(png_sha256.clone()));
    meta.insert("renderer".into(), Value::String("vello_cpu".into()));
    meta.insert("rgba_sha256".into(), Value::String(rgba_sha256.clone()));
    meta.insert("story".into(), Value::String(story_id.to_owned()));
    meta.insert("width".into(), Value::from(buffer.width));
    Ok(CapturedFrame {
        width: buffer.width,
        height: buffer.height,
        rgba_sha256,
        png_sha256,
        png,
        rgba: buffer.rgba,
        meta: Value::Object(meta).to_string(),
    })
}

fn capture_story(story_id: &str, overlays: &[String]) -> Result<CapturedFrame, CliError> {
    let mut cpu = CpuBackend::new(VIEWPORT_W as u16, VIEWPORT_H as u16);
    cpu.set_deterministic_atlas(true);
    let (mut engine, root) = build_story_with_backend(story_id, 4, Box::new(cpu))
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    if overlays.is_empty() {
        return render(&mut engine, story_id).map_err(|e| CliError::new(EXIT_IO, e.to_string()));
    }

    let raw_buffer = engine
        .capture_rgba()
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let overlay_csv = overlays.join(",");
    let graph = ReactiveGraph::new();
    let mut hitl = HitlLedger::new();
    let mut actions = NoopActions;
    let node_count = engine.ax().len();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let payload = PayloadValue::Map(BTreeMap::from([
        ("overlay".to_owned(), PayloadValue::Str(overlay_csv.clone())),
        ("format".to_owned(), PayloadValue::Str("png".to_owned())),
    ]));
    let out = AxServer::default()
        .call(&mut ctx, TOOL_CAPTURE_FRAME, &payload)
        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let PayloadValue::Map(map) = out else {
        return Err(CliError::new(EXIT_IO, "unexpected capture_frame response"));
    };
    let Some(PayloadValue::Str(b64)) = map.get("data") else {
        return Err(CliError::new(EXIT_IO, "capture_frame missing PNG data"));
    };
    let png = base64_decode(b64)?;
    let rgba_sha256 = sha256_hex(&raw_buffer.rgba);
    let png_sha256 = sha256_hex(&png);
    let mut meta = Map::new();
    meta.insert("height".into(), Value::from(raw_buffer.height));
    meta.insert("node_count".into(), Value::from(node_count));
    meta.insert("overlay".into(), Value::String(overlay_csv));
    meta.insert("png_sha256".into(), Value::String(png_sha256.clone()));
    meta.insert("renderer".into(), Value::String("vello_cpu".into()));
    meta.insert("rgba_sha256".into(), Value::String(rgba_sha256.clone()));
    meta.insert("story".into(), Value::String(story_id.to_owned()));
    meta.insert("width".into(), Value::from(raw_buffer.width));
    Ok(CapturedFrame {
        width: raw_buffer.width,
        height: raw_buffer.height,
        rgba_sha256,
        png_sha256,
        png,
        rgba: raw_buffer.rgba,
        meta: Value::Object(meta).to_string(),
    })
}

fn capture_attached(target: &AttachTarget, overlays: &[String]) -> Result<CapturedFrame, CliError> {
    let overlay_csv = overlays.join(",");
    let mut params = json!({ "format": "png" });
    if !overlay_csv.is_empty() {
        params["overlay"] = Value::String(overlay_csv.clone());
    }
    let result = send_tool_call(target, TOOL_CAPTURE_FRAME, params)?;
    let b64 = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("data"))
        .or_else(|| result.get("data"))
        .or_else(|| result.get("png_base64"))
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::new(EXIT_IO, "attach capture reply missing PNG base64"))?;
    let png = base64_decode(b64)?;
    let width = result.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    let height = result.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
    let png_sha256 = sha256_hex(&png);
    let mut meta = Map::new();
    meta.insert("width".into(), Value::from(width));
    meta.insert("height".into(), Value::from(height));
    meta.insert("png_sha256".into(), Value::String(png_sha256.clone()));
    meta.insert("renderer".into(), Value::String("attach".into()));
    if !overlay_csv.is_empty() {
        meta.insert("overlay".into(), Value::String(overlay_csv));
    }
    Ok(CapturedFrame {
        width,
        height,
        rgba_sha256: String::new(),
        png_sha256,
        png,
        rgba: Vec::new(),
        meta: Value::Object(meta).to_string(),
    })
}

/// Capture the configured target and either write baseline artifacts or verify against them.
///
/// With `check = true`, fails explicitly with `EXIT_IO` (`3`) and `missing baseline`
/// when required baseline files do not exist.
pub fn run_capture(config: &CaptureConfig) -> Result<(String, i32), CliError> {
    for overlay in &config.overlays {
        if !ALL_OVERLAYS.contains(&overlay.as_str()) {
            return Err(CliError::usage(format!(
                "unknown overlay `{overlay}` (expected {})",
                ALL_OVERLAYS.join(",")
            )));
        }
    }
    let frame = match &config.target {
        AttachTarget::Story { id, driver: None } => capture_story(id, &config.overlays)?,
        external => capture_attached(external, &config.overlays)?,
    };
    let dir = &config.baseline_dir;
    if !config.check {
        std::fs::create_dir_all(dir)
            .map_err(|e| CliError::new(EXIT_IO, format!("cannot create {}: {e}", dir.display())))?;
        std::fs::write(dir.join("forma-capture.png"), &frame.png)
            .map_err(|e| CliError::new(EXIT_IO, format!("cannot write forma-capture.png: {e}")))?;
        if !frame.rgba.is_empty() {
            std::fs::write(dir.join("forma-capture.rgba"), &frame.rgba).map_err(|e| {
                CliError::new(EXIT_IO, format!("cannot write forma-capture.rgba: {e}"))
            })?;
        }
        std::fs::write(dir.join("meta.json"), frame.meta.as_bytes())
            .map_err(|e| CliError::new(EXIT_IO, format!("cannot write meta.json: {e}")))?;
        return Ok((
            format!(
                "capture: {}x{} png_sha256={} rgba_sha256={}\nwritten: {}\n",
                frame.width,
                frame.height,
                frame.png_sha256,
                frame.rgba_sha256,
                dir.display()
            ),
            EXIT_OK,
        ));
    }
    check_baseline(dir, &frame)
}

fn check_baseline(dir: &Path, frame: &CapturedFrame) -> Result<(String, i32), CliError> {
    let meta_path = dir.join("meta.json");
    if !meta_path.is_file() {
        return Err(CliError::new(
            EXIT_IO,
            format!("missing baseline in {}", dir.display()),
        ));
    }
    let meta_text = std::fs::read_to_string(&meta_path).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("missing baseline {}: {e}", meta_path.display()),
        )
    })?;
    let meta: Value = serde_json::from_str(&meta_text).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("malformed baseline {}: {e}", meta_path.display()),
        )
    })?;

    if !frame.rgba.is_empty() {
        let raw_path = dir.join("forma-capture.rgba");
        if !raw_path.is_file() {
            return Err(CliError::new(
                EXIT_IO,
                format!("missing baseline in {}", dir.display()),
            ));
        }
        let expected = meta
            .get("rgba_sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                CliError::new(
                    EXIT_IO,
                    format!("baseline missing rgba_sha256: {}", meta_path.display()),
                )
            })?;
        let stored = std::fs::read(&raw_path).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("missing baseline {}: {e}", raw_path.display()),
            )
        })?;
        let stored_sha = sha256_hex(&stored);
        let png_ok = meta
            .get("png_sha256")
            .and_then(Value::as_str)
            .is_none_or(|expected_png| expected_png == frame.png_sha256);
        if frame.rgba_sha256 == expected && frame.rgba_sha256 == stored_sha && png_ok {
            return Ok((
                format!(
                    "capture --check: rgba_sha256={}\ncheck: match\n",
                    frame.rgba_sha256
                ),
                EXIT_OK,
            ));
        }
        let diag = if stored.len() == frame.rgba.len() {
            format!(
                "{:.4}",
                ssim(&stored, &frame.rgba, frame.width, frame.height)
            )
        } else {
            "n/a".into()
        };
        return Ok((
            format!(
                "capture --check: DRIFT\nmeta={expected} stored={stored_sha} got={}\nssim_diagnostic: {diag}\n",
                frame.rgba_sha256
            ),
            EXIT_GATE,
        ));
    }

    let png_path = dir.join("forma-capture.png");
    if !png_path.is_file() {
        return Err(CliError::new(
            EXIT_IO,
            format!("missing baseline in {}", dir.display()),
        ));
    }
    let expected = meta
        .get("png_sha256")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CliError::new(
                EXIT_IO,
                format!("baseline missing png_sha256: {}", meta_path.display()),
            )
        })?;
    let stored = std::fs::read(&png_path).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("missing baseline {}: {e}", png_path.display()),
        )
    })?;
    let stored_sha = sha256_hex(&stored);
    if frame.png_sha256 == expected && frame.png_sha256 == stored_sha {
        Ok((
            format!(
                "capture --check: png_sha256={}\ncheck: match\n",
                frame.png_sha256
            ),
            EXIT_OK,
        ))
    } else {
        Ok((
            format!(
                "capture --check: DRIFT\nmeta={expected} stored={stored_sha} got={}\n",
                frame.png_sha256
            ),
            EXIT_GATE,
        ))
    }
}

/// Build the deterministic `primitives` scene frame (`320×240`, opaque alpha invariant).
fn build_primitives_scene() -> RecordedSceneFrame {
    let checker_rgba: Arc<[u8]> = Arc::from([
        239, 68, 68, 255, 250, 204, 21, 255, 34, 197, 94, 255, 59, 130, 246, 255,
    ]);
    let img = ImageBuffer::with_id(2, 2, checker_rgba, 1);

    RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: VIEWPORT_W,
                    height: VIEWPORT_H,
                },
                rgba: [241, 245, 249, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 16.0,
                    y: 16.0,
                    width: 96.0,
                    height: 64.0,
                },
                rgba: [37, 99, 235, 255],
                clip: None,
            },
            SceneItem::BoxShadow {
                rect: Rect {
                    x: 136.0,
                    y: 24.0,
                    width: 156.0,
                    height: 76.0,
                },
                radii: [12.0; 4],
                color: [15, 23, 42, 72],
                blur: 10.0,
                spread: 2.0,
                offset: (0.0, 4.0),
                clip: None,
            },
            SceneItem::RoundedRect {
                rect: Rect {
                    x: 136.0,
                    y: 24.0,
                    width: 156.0,
                    height: 76.0,
                },
                radii: [12.0; 4],
                fill: Paint::LinearGradient {
                    start: (136.0, 24.0),
                    end: (292.0, 100.0),
                    stops: vec![(0.0, [14, 165, 233, 255]), (1.0, [99, 102, 241, 255])],
                },
                border: Some(Stroke {
                    width: 2.0,
                    color: [15, 23, 42, 200],
                }),
                clip: None,
            },
            SceneItem::Image {
                rect: Rect {
                    x: 20.0,
                    y: 112.0,
                    width: 88.0,
                    height: 88.0,
                },
                image: img,
                fit: ImageFit::Fill,
                radii: [8.0; 4],
                clip: None,
            },
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: 132.0,
                    y: 124.0,
                    width: 164.0,
                    height: 76.0,
                },
                radii: [10.0; 4],
                sigma: 6.0,
                tint: [255, 255, 255, 160],
                clip: None,
            },
            SceneItem::PushLayer {
                clip: Some(RoundedClip {
                    rect: Rect {
                        x: 68.0,
                        y: 62.0,
                        width: 110.0,
                        height: 82.0,
                    },
                    radii: [10.0; 4],
                }),
                opacity: 0.72,
                transform: Affine2D::IDENTITY,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 68.0,
                    y: 62.0,
                    width: 110.0,
                    height: 82.0,
                },
                rgba: [244, 63, 94, 255],
                clip: None,
            },
            SceneItem::PopLayer,
        ],
    }
}

/// Build the deterministic `glyph-atlas` scene frame (`320×240`, opaque alpha invariant).
fn build_glyph_atlas_scene() -> RecordedSceneFrame {
    // Glyph IDs verified against `crates/forma-text/assets/NotoSans-Regular.ttf`:
    // H=43, e=72, l=79, o=82, A=36, B=37, C=38, Z=61, a=68, b=69, c=70.
    let make_run =
        |font_size: f32, rgba: [u8; 4], glyphs: Vec<PositionedGlyph>| SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: GOLDEN_FONT_ID,
                font_index: 0,
                font_size,
                rgba,
                is_color: false,
                variations: Vec::new(),
                glyphs,
            },
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: VIEWPORT_W,
                height: VIEWPORT_H,
            },
            clip: None,
        };

    RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: VIEWPORT_W,
                    height: VIEWPORT_H,
                },
                rgba: [248, 250, 252, 255],
                clip: None,
            },
            make_run(
                14.0,
                [15, 23, 42, 255],
                vec![
                    PositionedGlyph {
                        glyph_id: 43,
                        x: 20.0,
                        y: 44.0,
                    },
                    PositionedGlyph {
                        glyph_id: 72,
                        x: 31.25,
                        y: 44.0,
                    },
                    PositionedGlyph {
                        glyph_id: 79,
                        x: 40.5,
                        y: 44.0,
                    },
                    PositionedGlyph {
                        glyph_id: 79,
                        x: 45.75,
                        y: 44.0,
                    },
                    PositionedGlyph {
                        glyph_id: 82,
                        x: 51.0,
                        y: 44.0,
                    },
                ],
            ),
            make_run(
                20.0,
                [30, 64, 175, 255],
                vec![
                    PositionedGlyph {
                        glyph_id: 36,
                        x: 20.25,
                        y: 96.0,
                    },
                    PositionedGlyph {
                        glyph_id: 37,
                        x: 38.5,
                        y: 96.0,
                    },
                    PositionedGlyph {
                        glyph_id: 38,
                        x: 56.75,
                        y: 96.0,
                    },
                    PositionedGlyph {
                        glyph_id: 61,
                        x: 76.0,
                        y: 96.0,
                    },
                ],
            ),
            make_run(
                28.0,
                [15, 118, 110, 255],
                vec![
                    PositionedGlyph {
                        glyph_id: 68,
                        x: 20.0,
                        y: 164.0,
                    },
                    PositionedGlyph {
                        glyph_id: 69,
                        x: 44.25,
                        y: 164.0,
                    },
                    PositionedGlyph {
                        glyph_id: 70,
                        x: 68.5,
                        y: 164.0,
                    },
                    PositionedGlyph {
                        glyph_id: 36,
                        x: 96.75,
                        y: 164.0,
                    },
                    PositionedGlyph {
                        glyph_id: 61,
                        x: 124.0,
                        y: 164.0,
                    },
                ],
            ),
        ],
    }
}

/// Build the deterministic `backdrop_blur` scene frame (`320×240`, opaque alpha, 2 nested blurs).
fn build_backdrop_blur_scene() -> RecordedSceneFrame {
    let checker_rgba: Arc<[u8]> = Arc::from([
        248, 250, 252, 255, 15, 23, 42, 255, 15, 23, 42, 255, 248, 250, 252, 255,
    ]);
    let checker = ImageBuffer::with_id(2, 2, checker_rgba, 2);

    RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: VIEWPORT_W,
                    height: VIEWPORT_H,
                },
                rgba: [15, 23, 42, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 84.0,
                    height: VIEWPORT_H,
                },
                rgba: [14, 165, 233, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 84.0,
                    y: 0.0,
                    width: 84.0,
                    height: VIEWPORT_H,
                },
                rgba: [244, 63, 94, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 168.0,
                    y: 0.0,
                    width: 84.0,
                    height: VIEWPORT_H,
                },
                rgba: [250, 204, 21, 255],
                clip: None,
            },
            SceneItem::Image {
                rect: Rect {
                    x: 96.0,
                    y: 72.0,
                    width: 128.0,
                    height: 128.0,
                },
                image: checker,
                fit: ImageFit::Fill,
                radii: [0.0; 4],
                clip: None,
            },
            // depth == 0 Dual-Kawase blur.
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: 20.0,
                    y: 24.0,
                    width: 132.0,
                    height: 120.0,
                },
                radii: [14.0; 4],
                sigma: 8.0,
                tint: [255, 255, 255, 110],
                clip: None,
            },
            // depth == 1 nested blur: opacity=1.0, pure identity, and 10px inset inside rounded clip
            // so `classify_blur_op` keeps it on Dual-Kawase instead of falling back to flat tint.
            SceneItem::PushLayer {
                clip: Some(RoundedClip {
                    rect: Rect {
                        x: 156.0,
                        y: 92.0,
                        width: 144.0,
                        height: 124.0,
                    },
                    radii: [10.0; 4],
                }),
                opacity: 1.0,
                transform: Affine2D::IDENTITY,
            },
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: 166.0,
                    y: 102.0,
                    width: 124.0,
                    height: 104.0,
                },
                radii: [8.0; 4],
                sigma: 14.0,
                tint: [15, 23, 42, 96],
                clip: None,
            },
            SceneItem::PopLayer,
        ],
    }
}

/// Build the deterministic `wide_color` scene frame (`320×240`, opaque alpha, Display P3 + HDR).
fn build_wide_color_scene() -> Result<RecordedSceneFrame, FormaError> {
    let p3_swatches = [
        WideColor {
            space: ColorSpace::DisplayP3,
            r: 1.0,
            g: 0.0,
            b: 0.0,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::DisplayP3,
            r: 0.0,
            g: 1.0,
            b: 0.0,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::DisplayP3,
            r: 0.0,
            g: 0.0,
            b: 1.0,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::DisplayP3,
            r: 0.0,
            g: 0.95,
            b: 0.85,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::DisplayP3,
            r: 1.0,
            g: 0.35,
            b: 0.0,
            alpha: 1.0,
        },
    ];
    let hdr_ramp = [
        WideColor {
            space: ColorSpace::ExtendedLinear,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::ExtendedLinear,
            r: 1.25,
            g: 1.25,
            b: 1.25,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::ExtendedLinear,
            r: 1.5,
            g: 1.5,
            b: 1.5,
            alpha: 1.0,
        },
        WideColor {
            space: ColorSpace::ExtendedLinear,
            r: 2.0,
            g: 1.6,
            b: 1.2,
            alpha: 1.0,
        },
    ];

    let mut items = Vec::with_capacity(15);
    items.push(SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: VIEWPORT_W,
            height: VIEWPORT_H,
        },
        rgba: [15, 23, 42, 255],
        clip: None,
    });
    for (idx, color) in p3_swatches.into_iter().enumerate() {
        items.push(SceneItem::WideRect {
            rect: Rect {
                x: 16.0 + (idx as f32) * 59.0,
                y: 20.0,
                width: 52.0,
                height: 64.0,
            },
            radii: [6.0; 4],
            color,
            clip: None,
        });
    }
    for (idx, color) in hdr_ramp.into_iter().enumerate() {
        items.push(SceneItem::WideRect {
            rect: Rect {
                x: 16.0 + (idx as f32) * 74.0,
                y: 98.0,
                width: 66.0,
                height: 64.0,
            },
            radii: [6.0; 4],
            color,
            clip: None,
        });
    }
    for (idx, color) in p3_swatches.into_iter().enumerate() {
        let srgb = color.to_srgb_rgba8()?;
        items.push(SceneItem::RoundedRect {
            rect: Rect {
                x: 16.0 + (idx as f32) * 59.0,
                y: 176.0,
                width: 52.0,
                height: 44.0,
            },
            radii: [6.0; 4],
            fill: Paint::Solid(srgb),
            border: None,
            clip: None,
        });
    }
    Ok(RecordedSceneFrame {
        frame_index: 0,
        items,
    })
}

/// Build the deterministic `dpr_2x` scene frame (`640×480` physical = `320×240` logical @ DPR=2).
fn build_dpr_2x_scene() -> RecordedSceneFrame {
    const DPR: f32 = 2.0;
    let sc = |v: f32| v * DPR;
    RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: sc(VIEWPORT_W),
                    height: sc(VIEWPORT_H),
                },
                rgba: [248, 250, 252, 255],
                clip: None,
            },
            // 0.5px and 1.0px logical hairlines (1px and 2px physical).
            SceneItem::Rect {
                rect: Rect {
                    x: sc(16.0),
                    y: sc(18.0),
                    width: sc(288.0),
                    height: sc(0.5),
                },
                rgba: [15, 23, 42, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: sc(16.0),
                    y: sc(28.0),
                    width: sc(288.0),
                    height: sc(1.0),
                },
                rgba: [37, 99, 235, 255],
                clip: None,
            },
            SceneItem::BoxShadow {
                rect: Rect {
                    x: sc(16.0),
                    y: sc(46.0),
                    width: sc(168.0),
                    height: sc(104.0),
                },
                radii: [sc(12.0); 4],
                color: [15, 23, 42, 68],
                blur: sc(8.0),
                spread: sc(1.5),
                offset: (0.0, sc(3.0)),
                clip: None,
            },
            SceneItem::RoundedRect {
                rect: Rect {
                    x: sc(16.0),
                    y: sc(46.0),
                    width: sc(168.0),
                    height: sc(104.0),
                },
                radii: [sc(12.0); 4],
                fill: Paint::LinearGradient {
                    start: (sc(16.0), sc(46.0)),
                    end: (sc(184.0), sc(150.0)),
                    stops: vec![(0.0, [14, 165, 233, 255]), (1.0, [79, 70, 229, 255])],
                },
                border: Some(Stroke {
                    width: sc(1.0),
                    color: [15, 23, 42, 200],
                }),
                clip: None,
            },
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: sc(124.0),
                    y: sc(110.0),
                    width: sc(176.0),
                    height: sc(96.0),
                },
                radii: [sc(10.0); 4],
                sigma: sc(6.0),
                tint: [255, 255, 255, 136],
                clip: None,
            },
            SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id: GOLDEN_FONT_ID,
                    font_index: 0,
                    font_size: sc(14.0),
                    rgba: [15, 23, 42, 255],
                    is_color: false,
                    variations: Vec::new(),
                    glyphs: vec![
                        PositionedGlyph {
                            glyph_id: 43,
                            x: sc(140.0),
                            y: sc(166.0),
                        },
                        PositionedGlyph {
                            glyph_id: 72,
                            x: sc(151.25),
                            y: sc(166.0),
                        },
                        PositionedGlyph {
                            glyph_id: 79,
                            x: sc(160.5),
                            y: sc(166.0),
                        },
                        PositionedGlyph {
                            glyph_id: 79,
                            x: sc(165.75),
                            y: sc(166.0),
                        },
                        PositionedGlyph {
                            glyph_id: 82,
                            x: sc(171.0),
                            y: sc(166.0),
                        },
                    ],
                },
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: sc(VIEWPORT_W),
                    height: sc(VIEWPORT_H),
                },
                clip: None,
            },
        ],
    }
}

fn ensure_opaque_canvas(buffer: &mut PixelBuffer, fill_rgb: [u8; 3]) {
    // Keep alpha opaque where the scene relies on the backend background color
    // so CPU (transparent clear) and GPU (opaque black clear) match identically.
    for px in buffer.rgba.as_chunks_mut::<4>().0 {
        if px[3] < 255 {
            let a = f32::from(px[3]) / 255.0;
            let inv = 1.0 - a;
            px[0] = (f32::from(px[0]) * a + f32::from(fill_rgb[0]) * inv).round() as u8;
            px[1] = (f32::from(px[1]) * a + f32::from(fill_rgb[1]) * inv).round() as u8;
            px[2] = (f32::from(px[2]) * a + f32::from(fill_rgb[2]) * inv).round() as u8;
            px[3] = 255;
        }
    }
}

fn render_cpu_scene(scene: &str) -> Result<BackendCapturedFrame, FormaError> {
    let meta = scene_metadata(scene);
    let mut cpu = CpuBackend::new(meta.width as u16, meta.height as u16);
    cpu.set_deterministic_atlas(true);
    let mut buffer = match scene {
        "default" => {
            let (mut engine, _root) = build_story_with_backend("default", 4, Box::new(cpu))?;
            engine.capture_rgba()?
        }
        "primitives" => {
            let frame = build_primitives_scene();
            cpu.submit_frame(&frame)?;
            cpu.readback_rgba(None)?
        }
        "glyph-atlas" => {
            cpu.register_font_bytes(GOLDEN_FONT_ID, Arc::from(NOTO_SANS_TTF))?;
            let frame = build_glyph_atlas_scene();
            cpu.submit_frame(&frame)?;
            cpu.readback_rgba(None)?
        }
        "backdrop_blur" => {
            let frame = build_backdrop_blur_scene();
            cpu.submit_frame(&frame)?;
            cpu.readback_rgba(None)?
        }
        "wide_color" => {
            let frame = build_wide_color_scene()?;
            cpu.submit_frame(&frame)?;
            cpu.readback_rgba(None)?
        }
        "dpr_2x" => {
            cpu.register_font_bytes(GOLDEN_FONT_ID, Arc::from(NOTO_SANS_TTF))?;
            let frame = build_dpr_2x_scene();
            cpu.submit_frame(&frame)?;
            cpu.readback_rgba(None)?
        }
        other => {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown cpu scene `{other}`"),
            });
        }
    };
    if scene == "default" {
        ensure_opaque_canvas(&mut buffer, [0, 0, 0]);
    }
    let png = encode_png(&buffer)?;
    Ok(BackendCapturedFrame {
        backend: CaptureBackend::Cpu,
        renderer: "vello_cpu".to_owned(),
        scene: scene.to_owned(),
        buffer,
        png,
        encoded_blurs: None,
        hdr_target_format: None,
    })
}

#[cfg(feature = "gpu")]
fn render_gpu_scenes(scenes: &[String]) -> Result<Vec<BackendCapturedFrame>, (String, String)> {
    let mut out = Vec::with_capacity(scenes.len());
    // Key GPU backends by (width, height, wants_hdr) so `dpr_2x` (640x480) and `wide_color` (HDR)
    // never reuse a mismatched SDR 320x240 target.
    let mut shared_gpus: BTreeMap<(u16, u16, bool), forma_render::gpu::GpuBackend> =
        BTreeMap::new();
    let mut font_loaded: std::collections::BTreeSet<(u16, u16, bool)> =
        std::collections::BTreeSet::new();

    for scene in scenes {
        let meta = scene_metadata(scene);
        let w = meta.width as u16;
        let h = meta.height as u16;
        let mut encoded_blurs = None;
        let mut hdr_target_format = None;

        let mut buffer = match scene.as_str() {
            "default" => {
                let mut gpu = forma_render::gpu::GpuBackend::new(w, h).map_err(|e| {
                    (
                        "unavailable".to_owned(),
                        format!("GpuBackend unavailable: {e}"),
                    )
                })?;
                gpu.set_deterministic_atlas(true);
                let (mut engine, _root) = build_story_with_backend("default", 4, Box::new(gpu))
                    .map_err(|e| {
                        (
                            "unavailable".to_owned(),
                            format!("GpuBackend default scene failed: {e}"),
                        )
                    })?;
                engine.capture_rgba().map_err(|e| {
                    (
                        "unavailable".to_owned(),
                        format!("GpuBackend readback failed: {e}"),
                    )
                })?
            }
            "primitives" | "glyph-atlas" | "backdrop_blur" | "wide_color" | "dpr_2x" => {
                let wants_hdr = scene == "wide_color";
                let key = (w, h, wants_hdr);
                if let std::collections::btree_map::Entry::Vacant(slot) = shared_gpus.entry(key) {
                    let mut created = if wants_hdr {
                        forma_render::gpu::GpuBackend::new_with_config(
                            w,
                            h,
                            forma_render::gpu::GpuBackendConfig {
                                color_space:
                                    forma_render::gpu_window::ColorSpacePreference::HdrExtendedLinear,
                            },
                        )
                    } else {
                        forma_render::gpu::GpuBackend::new(w, h)
                    }
                    .map_err(|e| {
                        (
                            "unavailable".to_owned(),
                            format!("GpuBackend unavailable: {e}"),
                        )
                    })?;
                    created.set_deterministic_atlas(true);
                    slot.insert(created);
                }
                let Some(gpu) = shared_gpus.get_mut(&key) else {
                    return Err((
                        "unavailable".to_owned(),
                        "GpuBackend cache insertion failed".to_owned(),
                    ));
                };
                if (scene == "glyph-atlas" || scene == "dpr_2x") && font_loaded.insert(key) {
                    gpu.register_font_bytes(GOLDEN_FONT_ID, Arc::from(NOTO_SANS_TTF))
                        .map_err(|e| {
                            (
                                "unavailable".to_owned(),
                                format!("GpuBackend font register failed: {e}"),
                            )
                        })?;
                }
                let frame = match scene.as_str() {
                    "primitives" => build_primitives_scene(),
                    "glyph-atlas" => build_glyph_atlas_scene(),
                    "backdrop_blur" => build_backdrop_blur_scene(),
                    "wide_color" => build_wide_color_scene().map_err(|e| {
                        (
                            "unavailable".to_owned(),
                            format!("build_wide_color_scene failed: {e}"),
                        )
                    })?,
                    "dpr_2x" => build_dpr_2x_scene(),
                    _ => unreachable!(),
                };
                gpu.submit_frame(&frame).map_err(|e| {
                    (
                        "unavailable".to_owned(),
                        format!("GpuBackend {scene} failed: {e}"),
                    )
                })?;
                if scene == "backdrop_blur" {
                    encoded_blurs = Some(gpu.last_frame_counters().encoded_blurs_per_frame);
                }
                if wants_hdr {
                    hdr_target_format = gpu.hdr_target_format().map(|f| format!("{f:?}"));
                }
                gpu.readback_rgba(None).map_err(|e| {
                    (
                        "unavailable".to_owned(),
                        format!("GpuBackend readback failed: {e}"),
                    )
                })?
            }
            other => {
                return Err((
                    "unavailable".to_owned(),
                    format!("unknown gpu scene `{other}`"),
                ));
            }
        };
        if scene == "default" {
            ensure_opaque_canvas(&mut buffer, [0, 0, 0]);
        }
        let png = encode_png(&buffer)
            .map_err(|e| ("unavailable".to_owned(), format!("encode_png failed: {e}")))?;
        out.push(BackendCapturedFrame {
            backend: CaptureBackend::Gpu,
            renderer: "vello_gpu".to_owned(),
            scene: scene.clone(),
            buffer,
            png,
            encoded_blurs,
            hdr_target_format,
        });
    }
    Ok(out)
}

#[cfg(not(feature = "gpu"))]
fn render_gpu_scenes(_scenes: &[String]) -> Result<Vec<BackendCapturedFrame>, (String, String)> {
    Err((
        "unavailable".to_owned(),
        "forma-cli built without gpu feature".to_owned(),
    ))
}

fn selected_scenes_for(backend: CaptureBackend, filter: &[String]) -> Vec<String> {
    backend
        .scenes()
        .iter()
        .filter(|name| filter.is_empty() || filter.iter().any(|f| f == **name))
        .map(|s| (*s).to_owned())
        .collect()
}

fn unavailable_entry(
    platform: &str,
    backend: CaptureBackend,
    scene: &str,
    status: &str,
    error: String,
) -> BackendResultEntry {
    BackendResultEntry {
        platform: platform.to_owned(),
        backend: backend.as_str().to_owned(),
        renderer: "none".to_owned(),
        scene: scene.to_owned(),
        width: 0,
        height: 0,
        max_channel_diff: 255,
        mean_abs_err: 255.0,
        ssim: 0.0,
        status: status.to_owned(),
        pass: false,
        error: Some(error),
    }
}

fn exit_code_for_results(results: &[BackendResultEntry]) -> i32 {
    if results.iter().all(|r| r.pass) {
        return EXIT_OK;
    }
    if results.iter().any(|r| {
        matches!(
            r.status.as_str(),
            "drift"
                | "runner-pending"
                | "pending-ci-remote"
                | "missing-baseline"
                | "manifest-sha-mismatch"
        )
    }) {
        EXIT_GATE
    } else {
        EXIT_IO
    }
}

fn render_report_json(report: &BackendMatrixReport) -> Result<String, CliError> {
    let mut text = serde_json::to_string_pretty(report)
        .map_err(|e| CliError::new(EXIT_IO, format!("json encode failed: {e}")))?;
    text.push('\n');
    Ok(text)
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let parent = path.parent().ok_or_else(|| {
        CliError::new(EXIT_IO, format!("path missing parent: {}", path.display()))
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|e| CliError::new(EXIT_IO, format!("cannot create {}: {e}", parent.display())))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CliError::new(EXIT_IO, format!("invalid path: {}", path.display())))?;
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp_path, bytes)
        .map_err(|e| CliError::new(EXIT_IO, format!("cannot write {}: {e}", tmp_path.display())))?;
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        CliError::new(
            EXIT_IO,
            format!(
                "cannot rename {} -> {}: {e}",
                tmp_path.display(),
                path.display()
            ),
        )
    })
}

fn is_valid_sha256_hex(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn entry_is_verified_record(entry: &Value) -> bool {
    entry.get("status").and_then(Value::as_str) == Some("verified")
        && entry
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| validate_relative_golden_path(p).is_ok())
        && entry
            .get("sha256")
            .and_then(Value::as_str)
            .is_some_and(is_valid_sha256_hex)
}

fn expected_entry_keys_for_platform(entry_platform: &str) -> Vec<String> {
    if entry_platform == "web-chromium" {
        WEB_SCENES
            .iter()
            .map(|scene| format!("web-chromium/web/{scene}"))
            .collect()
    } else if matches!(entry_platform, "ios-sim" | "android-emu") {
        vec![format!("{entry_platform}/sim/default")]
    } else {
        let mut keys = Vec::with_capacity(CPU_GPU_SCENES.len() * 2);
        for backend in ["cpu", "gpu"] {
            for scene in CPU_GPU_SCENES {
                keys.push(format!("{entry_platform}/{backend}/{scene}"));
            }
        }
        keys
    }
}

fn derive_platform_status(entry_platform: &str, entries: &Map<String, Value>) -> &'static str {
    let prefix = format!("{entry_platform}/");
    let platform_entries: Vec<&Value> = entries
        .iter()
        .filter(|(k, v)| {
            k.starts_with(&prefix)
                || v.get("platform").and_then(Value::as_str) == Some(entry_platform)
        })
        .map(|(_, v)| v)
        .collect();
    let verified_count = platform_entries
        .iter()
        .filter(|v| entry_is_verified_record(v))
        .count();
    if verified_count == 0 {
        return "PENDING-CI-REMOTE";
    }
    let all_present_verified = verified_count == platform_entries.len();
    let all_expected_verified = expected_entry_keys_for_platform(entry_platform)
        .iter()
        .all(|key| entries.get(key).is_some_and(entry_is_verified_record));
    if all_present_verified && all_expected_verified {
        "verified"
    } else {
        "partial"
    }
}

fn commit_goldens(
    goldens_dir: &Path,
    captured: &[BackendCapturedFrame],
    active_platform: &str,
) -> Result<(), CliError> {
    let manifest_path = goldens_dir.join("manifest.json");
    let mut platforms = Map::new();
    let mut entries = Map::new();
    if manifest_path.is_file() {
        let raw = std::fs::read_to_string(&manifest_path).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("cannot read {}: {e}", manifest_path.display()),
            )
        })?;
        let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("malformed manifest {}: {e}", manifest_path.display()),
            )
        })?;
        if parsed.get("schema_version").and_then(Value::as_u64)
            != Some(GOLDEN_MANIFEST_SCHEMA_VERSION)
        {
            return Err(CliError::new(
                EXIT_IO,
                format!(
                    "unsupported manifest schema_version in {} (expected {GOLDEN_MANIFEST_SCHEMA_VERSION})",
                    manifest_path.display()
                ),
            ));
        }
        if let Some(existing_platforms) = parsed.get("platforms").and_then(Value::as_object) {
            platforms = existing_platforms.clone();
        }
        if let Some(existing_entries) = parsed.get("entries").and_then(Value::as_object) {
            entries = existing_entries.clone();
        }
    }

    let capture_host = host_platform_id();
    for frame in captured {
        let entry_platform = entry_platform_for(frame.backend, active_platform);
        let rel = format!(
            "{entry_platform}/{}/{}.png",
            frame.backend.as_str(),
            frame.scene
        );
        let rel_path = validate_relative_golden_path(&rel)?;
        let png_path = goldens_dir.join(&rel_path);
        write_file_atomic(&png_path, &frame.png)?;

        let meta = scene_metadata(&frame.scene);
        let sha256 = sha256_hex(&frame.png);
        let mut entry = Map::new();
        entry.insert("platform".into(), Value::String(entry_platform.clone()));
        entry.insert("capture_host".into(), Value::String(capture_host.clone()));
        entry.insert(
            "backend".into(),
            Value::String(frame.backend.as_str().to_owned()),
        );
        entry.insert("renderer".into(), Value::String(frame.renderer.clone()));
        entry.insert("scene".into(), Value::String(frame.scene.clone()));
        entry.insert("width".into(), Value::from(frame.buffer.width));
        entry.insert("height".into(), Value::from(frame.buffer.height));
        entry.insert("dpr".into(), Value::from(f64::from(meta.dpr)));
        entry.insert("color_space".into(), Value::String(meta.color_space.into()));
        if let Some(ref hdr_fmt) = frame.hdr_target_format {
            entry.insert("hdr_target_format".into(), Value::String(hdr_fmt.clone()));
        }
        if frame.scene == "wide_color" {
            entry.insert(
                "precision_note".into(),
                Value::String(WIDE_COLOR_PRECISION_NOTE.into()),
            );
        }
        entry.insert("status".into(), Value::String("verified".into()));
        entry.insert("path".into(), Value::String(rel));
        entry.insert("sha256".into(), Value::String(sha256));

        let key = format!(
            "{entry_platform}/{}/{}",
            frame.backend.as_str(),
            frame.scene
        );
        entries.insert(key, Value::Object(entry));

        let mut plat_obj = platforms
            .remove(&entry_platform)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let derived_status = derive_platform_status(&entry_platform, &entries);
        plat_obj.insert("status".into(), Value::String(derived_status.to_owned()));
        if entry_platform == "web-chromium" {
            // Web goldens may be captured on macOS or Linux CDP runners; keep host metadata honest.
            plat_obj.insert("os".into(), Value::String(std::env::consts::OS.to_owned()));
            plat_obj.insert(
                "arch".into(),
                Value::String(std::env::consts::ARCH.to_owned()),
            );
            plat_obj.insert("capture_host".into(), Value::String(capture_host.clone()));
            plat_obj
                .entry("gpu_driver".to_owned())
                .or_insert_with(|| Value::String("webgpu-chromium".to_owned()));
            plat_obj.insert(
                "runner".into(),
                Value::String("multi-host (see entry capture_host)".into()),
            );
        } else {
            plat_obj
                .entry("os".to_owned())
                .or_insert_with(|| Value::String(std::env::consts::OS.to_owned()));
            plat_obj
                .entry("arch".to_owned())
                .or_insert_with(|| Value::String(std::env::consts::ARCH.to_owned()));
        }
        platforms.insert(entry_platform, Value::Object(plat_obj));
    }

    let manifest = json!({
        "schema_version": GOLDEN_MANIFEST_SCHEMA_VERSION,
        "thresholds": {
            "max_channel_diff": MAX_CHANNEL_DIFF_LIMIT,
            "min_ssim": MIN_SSIM_THRESHOLD,
        },
        "platforms": platforms,
        "entries": entries,
    });
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| CliError::new(EXIT_IO, format!("manifest encode failed: {e}")))?;
    manifest_bytes.push(b'\n');
    write_file_atomic(&manifest_path, &manifest_bytes)
}

fn load_manifest_for_check(goldens_dir: &Path) -> Result<(u64, Value), CliError> {
    let manifest_path = goldens_dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Err(CliError::new(
            EXIT_IO,
            format!("missing manifest: {}", manifest_path.display()),
        ));
    }
    let raw = std::fs::read_to_string(&manifest_path).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("cannot read {}: {e}", manifest_path.display()),
        )
    })?;
    let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("malformed manifest {}: {e}", manifest_path.display()),
        )
    })?;
    let version = parsed
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            CliError::new(
                EXIT_IO,
                format!(
                    "manifest missing schema_version: {}",
                    manifest_path.display()
                ),
            )
        })?;
    if version != GOLDEN_MANIFEST_SCHEMA_VERSION {
        return Err(CliError::new(
            EXIT_IO,
            format!(
                "unsupported manifest schema_version {version} in {} (expected {GOLDEN_MANIFEST_SCHEMA_VERSION})",
                manifest_path.display()
            ),
        ));
    }
    Ok((version, parsed))
}

fn default_sim_renderer(active_platform: &str) -> &'static str {
    match active_platform {
        "android-emu" => "vello_cpu-composited",
        "ios-sim" => "vello_cpu-sim",
        _ => "sim",
    }
}

fn capture_sim_scene(
    active_platform: &str,
    scene: &str,
    png_path: &Path,
    renderer_override: Option<&str>,
) -> Result<BackendCapturedFrame, String> {
    let raw = std::fs::read(png_path).map_err(|e| {
        format!(
            "failed to read FORMA_SIM_CAPTURE_PNG {}: {e}",
            png_path.display()
        )
    })?;
    let buffer =
        decode_png(&raw, MAX_PNG_WIRE_BYTES, MAX_PNG_DIM, MAX_PNG_DECODED_BYTES).map_err(|e| {
            format!(
                "failed to decode FORMA_SIM_CAPTURE_PNG {}: {e}",
                png_path.display()
            )
        })?;
    if buffer.width == 0 || buffer.height == 0 {
        return Err(format!(
            "FORMA_SIM_CAPTURE_PNG {} has zero dimensions ({}x{})",
            png_path.display(),
            buffer.width,
            buffer.height
        ));
    }
    let expected_len = (buffer.width as usize)
        .checked_mul(buffer.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "sim capture RGBA byte count overflow".to_owned())?;
    if buffer.rgba.len() != expected_len {
        return Err(format!(
            "FORMA_SIM_CAPTURE_PNG {} RGBA length mismatch ({} != {expected_len})",
            png_path.display(),
            buffer.rgba.len()
        ));
    }
    let first_px = [
        buffer.rgba[0],
        buffer.rgba[1],
        buffer.rgba[2],
        buffer.rgba[3],
    ];
    let has_variation = buffer
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| *px != first_px);
    if !has_variation {
        return Err(format!(
            "FORMA_SIM_CAPTURE_PNG {} is blank/uniform (all pixels RGBA {:?})",
            png_path.display(),
            first_px
        ));
    }
    let renderer = renderer_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || default_sim_renderer(active_platform).to_owned(),
            str::to_owned,
        );
    let png = encode_png(&buffer).map_err(|e| format!("encode_png failed for sim capture: {e}"))?;
    Ok(BackendCapturedFrame {
        backend: CaptureBackend::Sim,
        renderer,
        scene: scene.to_owned(),
        buffer,
        png,
        encoded_blurs: None,
        hdr_target_format: None,
    })
}

fn verify_frame_against_png(
    entry_platform: &str,
    frame: &BackendCapturedFrame,
    golden_path: &Path,
    expected_sha256: Option<&str>,
) -> BackendResultEntry {
    if !golden_path.is_file() {
        return BackendResultEntry {
            platform: entry_platform.to_owned(),
            backend: frame.backend.as_str().to_owned(),
            renderer: frame.renderer.clone(),
            scene: frame.scene.clone(),
            width: frame.buffer.width,
            height: frame.buffer.height,
            max_channel_diff: 255,
            mean_abs_err: 255.0,
            ssim: 0.0,
            status: "missing-baseline".to_owned(),
            pass: false,
            error: Some(format!(
                "missing golden baseline: {}",
                golden_path.display()
            )),
        };
    }
    let golden_bytes = match std::fs::read(golden_path) {
        Ok(b) => b,
        Err(e) => {
            return unavailable_entry(
                entry_platform,
                frame.backend,
                &frame.scene,
                "missing-baseline",
                format!("cannot read {}: {e}", golden_path.display()),
            );
        }
    };
    let golden_buf = match decode_png(
        &golden_bytes,
        MAX_PNG_WIRE_BYTES,
        MAX_PNG_DIM,
        MAX_PNG_DECODED_BYTES,
    ) {
        Ok(b) => b,
        Err(e) => {
            return unavailable_entry(
                entry_platform,
                frame.backend,
                &frame.scene,
                "drift",
                format!("invalid golden PNG {}: {e}", golden_path.display()),
            );
        }
    };
    let metrics = compute_pixel_metrics(
        &golden_buf.rgba,
        &frame.buffer.rgba,
        (golden_buf.width, golden_buf.height),
        (frame.buffer.width, frame.buffer.height),
    );
    let px_pass = metrics_pass(&metrics);
    if !px_pass {
        return BackendResultEntry {
            platform: entry_platform.to_owned(),
            backend: frame.backend.as_str().to_owned(),
            renderer: frame.renderer.clone(),
            scene: frame.scene.clone(),
            width: frame.buffer.width,
            height: frame.buffer.height,
            max_channel_diff: metrics.max_channel_diff,
            mean_abs_err: metrics.mean_abs_err,
            ssim: metrics.ssim,
            status: "drift".to_owned(),
            pass: false,
            error: Some(format!(
                "threshold exceeded (max_channel_diff={} > {MAX_CHANNEL_DIFF_LIMIT} or ssim={:.6} < {MIN_SSIM_THRESHOLD})",
                metrics.max_channel_diff, metrics.ssim
            )),
        };
    }
    if let Some(expected_sha) = expected_sha256 {
        let actual_sha = sha256_hex(&golden_bytes);
        if actual_sha != expected_sha {
            return BackendResultEntry {
                platform: entry_platform.to_owned(),
                backend: frame.backend.as_str().to_owned(),
                renderer: frame.renderer.clone(),
                scene: frame.scene.clone(),
                width: frame.buffer.width,
                height: frame.buffer.height,
                max_channel_diff: metrics.max_channel_diff,
                mean_abs_err: metrics.mean_abs_err,
                ssim: metrics.ssim,
                status: "manifest-sha-mismatch".to_owned(),
                pass: false,
                error: Some(format!(
                    "manifest sha256 mismatch for {} (manifest={expected_sha}, disk={actual_sha})",
                    golden_path.display()
                )),
            };
        }
    }
    BackendResultEntry {
        platform: entry_platform.to_owned(),
        backend: frame.backend.as_str().to_owned(),
        renderer: frame.renderer.clone(),
        scene: frame.scene.clone(),
        width: frame.buffer.width,
        height: frame.buffer.height,
        max_channel_diff: metrics.max_channel_diff,
        mean_abs_err: metrics.mean_abs_err,
        ssim: metrics.ssim,
        status: "pass".to_owned(),
        pass: true,
        error: None,
    }
}

/// Run cross-backend golden verification (`--check`) or baseline generation (`--update`).
pub fn run_capture_backends(config: &BackendCaptureConfig) -> Result<(String, i32), CliError> {
    let sim_png = std::env::var_os("FORMA_SIM_CAPTURE_PNG")
        .filter(|v| !v.is_empty() && v.to_str().is_none_or(|s| !s.trim().is_empty()))
        .map(PathBuf::from);
    let sim_renderer = std::env::var("FORMA_SIM_CAPTURE_RENDERER")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    run_capture_backends_with_sim_env(config, sim_png.as_deref(), sim_renderer.as_deref())
}

fn run_capture_backends_with_sim_env(
    config: &BackendCaptureConfig,
    sim_png: Option<&Path>,
    sim_renderer: Option<&str>,
) -> Result<(String, i32), CliError> {
    let active_platform = match config.platform.as_deref() {
        Some(raw) => validate_platform_id(raw)?,
        None => default_platform_id(),
    };
    let mut planned_total = 0usize;
    for &backend in &config.backends {
        planned_total += selected_scenes_for(backend, &config.scenes).len();
    }
    if planned_total == 0 {
        return Err(CliError::usage(
            "no scenes matched the requested --backends and --scenes filter",
        ));
    }

    let mut captured: Vec<BackendCapturedFrame> = Vec::new();
    let mut failures: Vec<BackendResultEntry> = Vec::new();

    for &backend in &config.backends {
        let scenes = selected_scenes_for(backend, &config.scenes);
        if scenes.is_empty() {
            continue;
        }
        let entry_platform = entry_platform_for(backend, &active_platform);
        match backend {
            CaptureBackend::Cpu => {
                for scene in scenes {
                    match render_cpu_scene(&scene) {
                        Ok(frame) => captured.push(frame),
                        Err(e) => failures.push(unavailable_entry(
                            &entry_platform,
                            backend,
                            &scene,
                            "unavailable",
                            format!("CpuBackend {scene} failed: {e}"),
                        )),
                    }
                }
            }
            CaptureBackend::Gpu => match render_gpu_scenes(&scenes) {
                Ok(frames) => captured.extend(frames),
                Err((status, error)) => {
                    for scene in scenes {
                        failures.push(unavailable_entry(
                            &entry_platform,
                            backend,
                            &scene,
                            &status,
                            error.clone(),
                        ));
                    }
                }
            },
            CaptureBackend::Web => match capture_web_scenes(&scenes, config.web_pkg.as_deref()) {
                Ok(frames) => captured.extend(frames),
                Err(error) => {
                    for scene in scenes {
                        failures.push(unavailable_entry(
                            &entry_platform,
                            backend,
                            &scene,
                            "unavailable",
                            error.clone(),
                        ));
                    }
                }
            },
            CaptureBackend::Sim => {
                for scene in scenes {
                    if let Some(png_path) = sim_png {
                        match capture_sim_scene(&active_platform, &scene, png_path, sim_renderer) {
                            Ok(frame) => captured.push(frame),
                            Err(error) => failures.push(unavailable_entry(
                                &entry_platform,
                                backend,
                                &scene,
                                "unavailable",
                                error,
                            )),
                        }
                    } else {
                        failures.push(unavailable_entry(
                            &entry_platform,
                            backend,
                            &scene,
                            "runner-pending",
                            "sim runner not attached (runner-pending)".to_owned(),
                        ));
                    }
                }
            }
        }
    }

    if config.update {
        let mut results = Vec::with_capacity(captured.len() + failures.len());
        if !failures.is_empty() {
            // Refuse partial or fake goldens when any requested backend is unavailable/pending.
            for frame in &captured {
                results.push(BackendResultEntry {
                    platform: entry_platform_for(frame.backend, &active_platform),
                    backend: frame.backend.as_str().to_owned(),
                    renderer: frame.renderer.clone(),
                    scene: frame.scene.clone(),
                    width: frame.buffer.width,
                    height: frame.buffer.height,
                    max_channel_diff: 255,
                    mean_abs_err: 255.0,
                    ssim: 0.0,
                    status: "uncommitted".to_owned(),
                    pass: false,
                    error: Some(
                        "golden update aborted because another requested backend failed".to_owned(),
                    ),
                });
            }
            results.extend(failures);
            let code = exit_code_for_results(&results);
            let report = BackendMatrixReport {
                schema_version: 1,
                mode: "update".to_owned(),
                platform: active_platform,
                thresholds: CaptureThresholds {
                    max_channel_diff: MAX_CHANNEL_DIFF_LIMIT,
                    min_ssim: MIN_SSIM_THRESHOLD,
                },
                overall_pass: false,
                results,
            };
            return Ok((render_report_json(&report)?, code));
        }

        commit_goldens(&config.goldens_dir, &captured, &active_platform)?;
        for frame in &captured {
            results.push(BackendResultEntry {
                platform: entry_platform_for(frame.backend, &active_platform),
                backend: frame.backend.as_str().to_owned(),
                renderer: frame.renderer.clone(),
                scene: frame.scene.clone(),
                width: frame.buffer.width,
                height: frame.buffer.height,
                max_channel_diff: 0,
                mean_abs_err: 0.0,
                ssim: 1.0,
                status: "pass".to_owned(),
                pass: true,
                error: None,
            });
        }
        let report = BackendMatrixReport {
            schema_version: 1,
            mode: "update".to_owned(),
            platform: active_platform,
            thresholds: CaptureThresholds {
                max_channel_diff: MAX_CHANNEL_DIFF_LIMIT,
                min_ssim: MIN_SSIM_THRESHOLD,
            },
            overall_pass: true,
            results,
        };
        return Ok((render_report_json(&report)?, EXIT_OK));
    }

    let mut results = Vec::with_capacity(captured.len() + failures.len());
    if !captured.is_empty() {
        let (_version, manifest) = load_manifest_for_check(&config.goldens_dir)?;
        for frame in &captured {
            let entry_platform = entry_platform_for(frame.backend, &active_platform);
            let key = format!(
                "{entry_platform}/{}/{}",
                frame.backend.as_str(),
                frame.scene
            );
            let Some(entry) = manifest.get("entries").and_then(|e| e.get(&key)) else {
                results.push(unavailable_entry(
                    &entry_platform,
                    frame.backend,
                    &frame.scene,
                    "pending-ci-remote",
                    format!("manifest missing v2 entry `{key}`"),
                ));
                continue;
            };
            let status_val = entry.get("status");
            match status_val {
                None => {
                    results.push(unavailable_entry(
                        &entry_platform,
                        frame.backend,
                        &frame.scene,
                        "pending-ci-remote",
                        format!("manifest entry `{key}` missing status"),
                    ));
                    continue;
                }
                Some(v) => match v.as_str() {
                    Some("PENDING-CI-REMOTE") => {
                        results.push(unavailable_entry(
                            &entry_platform,
                            frame.backend,
                            &frame.scene,
                            "pending-ci-remote",
                            format!("baseline `{key}` is PENDING-CI-REMOTE"),
                        ));
                        continue;
                    }
                    Some("verified") => {}
                    Some(other) => {
                        results.push(unavailable_entry(
                            &entry_platform,
                            frame.backend,
                            &frame.scene,
                            "manifest-sha-mismatch",
                            format!("manifest entry `{key}` has non-verified status `{other}`"),
                        ));
                        continue;
                    }
                    None => {
                        results.push(unavailable_entry(
                            &entry_platform,
                            frame.backend,
                            &frame.scene,
                            "manifest-sha-mismatch",
                            format!("manifest entry `{key}` has non-string status"),
                        ));
                        continue;
                    }
                },
            }
            let Some(rel_str) = entry.get("path").and_then(Value::as_str) else {
                results.push(unavailable_entry(
                    &entry_platform,
                    frame.backend,
                    &frame.scene,
                    "manifest-sha-mismatch",
                    format!("verified manifest entry `{key}` missing string path"),
                ));
                continue;
            };
            let Some(expected_sha) = entry
                .get("sha256")
                .and_then(Value::as_str)
                .filter(|s| is_valid_sha256_hex(s))
            else {
                results.push(unavailable_entry(
                    &entry_platform,
                    frame.backend,
                    &frame.scene,
                    "manifest-sha-mismatch",
                    format!(
                        "verified manifest entry `{key}` missing valid 64-char lowercase hex sha256"
                    ),
                ));
                continue;
            };
            let rel_path = match validate_relative_golden_path(rel_str) {
                Ok(p) => p,
                Err(err) => {
                    results.push(unavailable_entry(
                        &entry_platform,
                        frame.backend,
                        &frame.scene,
                        "manifest-sha-mismatch",
                        err.message,
                    ));
                    continue;
                }
            };
            let golden_path = config.goldens_dir.join(rel_path);
            results.push(verify_frame_against_png(
                &entry_platform,
                frame,
                &golden_path,
                Some(expected_sha),
            ));
        }
    }
    results.extend(failures);

    let overall_pass = results.iter().all(|r| r.pass);
    let code = exit_code_for_results(&results);
    let report = BackendMatrixReport {
        schema_version: 1,
        mode: "check".to_owned(),
        platform: active_platform,
        thresholds: CaptureThresholds {
            max_channel_diff: MAX_CHANNEL_DIFF_LIMIT,
            min_ssim: MIN_SSIM_THRESHOLD,
        },
        overall_pass,
        results,
    };
    Ok((render_report_json(&report)?, code))
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("cannot create temp dir {}: {e}", path.display()))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct StaticServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl StaticServer {
    fn start(root: PathBuf) -> Result<Self, String> {
        let canonical_root = std::fs::canonicalize(&root)
            .map_err(|e| format!("canonicalize static root {}: {e}", root.display()))?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("bind loopback HTTP server failed: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking failed: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?
            .port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_http_request(stream, &canonical_root);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            port,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        "png" => "image/png",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn write_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn handle_http_request(mut stream: TcpStream, canonical_root: &Path) -> Result<(), ()> {
    // Accepted sockets on macOS/BSD inherit non-blocking mode from the listener.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).map_err(|_| ())?;
    if n == 0 {
        return Ok(());
    }
    let req = std::str::from_utf8(&buf[..n]).map_err(|_| ())?;
    let line = req.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");
    if method != "GET" && method != "HEAD" {
        write_http_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"method not allowed",
        );
        return Ok(());
    }
    // Strip ?query and #fragment before filesystem lookup.
    let path_only = raw_target
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");
    let rel = if path_only.is_empty() || path_only == "/" {
        "index.html"
    } else if let Some(stripped) = path_only.strip_prefix('/') {
        stripped
    } else {
        write_http_response(&mut stream, "403 Forbidden", "text/plain", b"forbidden");
        return Ok(());
    };
    if rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.contains('%')
        || Path::new(rel)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        write_http_response(&mut stream, "403 Forbidden", "text/plain", b"forbidden");
        return Ok(());
    }
    let candidate = canonical_root.join(rel);
    let Ok(resolved) = std::fs::canonicalize(&candidate) else {
        write_http_response(&mut stream, "404 Not Found", "text/plain", b"not found");
        return Ok(());
    };
    if !resolved.starts_with(canonical_root) {
        write_http_response(&mut stream, "403 Forbidden", "text/plain", b"forbidden");
        return Ok(());
    }
    if !resolved.is_file() {
        write_http_response(&mut stream, "404 Not Found", "text/plain", b"not found");
        return Ok(());
    }
    let body = match std::fs::read(&resolved) {
        Ok(b) => b,
        Err(_) => {
            write_http_response(&mut stream, "404 Not Found", "text/plain", b"not found");
            return Ok(());
        }
    };
    let ctype = content_type_for(&resolved);
    if method == "HEAD" {
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.flush();
    } else {
        write_http_response(&mut stream, "200 OK", ctype, &body);
    }
    Ok(())
}

fn find_repo_root() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent().and_then(Path::parent) {
        candidates.push(root.to_path_buf());
    }
    for start in candidates {
        for anc in start.ancestors() {
            if anc.join("Cargo.lock").is_file()
                && anc
                    .join("examples/forma-shell-web-demo/index.html")
                    .is_file()
            {
                return Ok(anc.to_path_buf());
            }
        }
    }
    Err("cannot locate repository root containing examples/forma-shell-web-demo".to_owned())
}

fn command_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(name);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn find_chrome_binary() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("CHROME_BIN") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Ok(p);
            }
            if let Some(found) = command_in_path(trimmed) {
                return Ok(found);
            }
            return Err(format!("CHROME_BIN not found: {trimmed}"));
        }
    }
    let candidates = [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    for candidate in candidates {
        let p = PathBuf::from(candidate);
        if p.is_absolute() && p.is_file() {
            return Ok(p);
        }
        if !p.is_absolute()
            && let Some(found) = command_in_path(candidate)
        {
            return Ok(found);
        }
    }
    Err("Chrome/Chromium not found (set CHROME_BIN)".to_owned())
}

fn check_node_v22() -> Result<PathBuf, String> {
    let node =
        command_in_path("node").ok_or_else(|| "node (>= 22) not found in PATH".to_owned())?;
    let output = Command::new(&node)
        .arg("-v")
        .output()
        .map_err(|e| format!("failed to run node -v: {e}"))?;
    if !output.status.success() {
        return Err("node -v exited non-zero".to_owned());
    }
    let ver = String::from_utf8_lossy(&output.stdout);
    let major = ver
        .trim()
        .trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    if major < 22 {
        return Err(format!(
            "node >= 22 required for global WebSocket, found {}",
            ver.trim()
        ));
    }
    Ok(node)
}

fn newest_mtime(path: &Path) -> SystemTime {
    let Ok(meta) = std::fs::metadata(path) else {
        return SystemTime::UNIX_EPOCH;
    };
    if meta.is_file() {
        return meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    }
    if !meta.is_dir() {
        return SystemTime::UNIX_EPOCH;
    }
    let mut newest = SystemTime::UNIX_EPOCH;
    let Ok(entries) = std::fs::read_dir(path) else {
        return newest;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == "target" || name == "pkg" || name == "node_modules" {
            continue;
        }
        let child_time = newest_mtime(&entry.path());
        if child_time > newest {
            newest = child_time;
        }
    }
    newest
}

fn resolve_wasm_target_dir(
    repo_root: &Path,
    cargo_target_dir: Option<&std::ffi::OsStr>,
) -> PathBuf {
    match cargo_target_dir.filter(|v| !v.is_empty()) {
        Some(dir) => {
            let p = PathBuf::from(dir);
            if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            }
        }
        None => repo_root.join("target"),
    }
}

fn prepare_web_pkg(
    repo_root: &Path,
    pkg_dst: &Path,
    explicit_pkg: Option<&Path>,
) -> Result<(), String> {
    std::fs::create_dir_all(pkg_dst)
        .map_err(|e| format!("cannot create {}: {e}", pkg_dst.display()))?;

    let env_pkg = std::env::var_os("FORMA_WEB_PKG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = explicit_pkg.map(Path::to_path_buf).or(env_pkg) {
        let js_src = dir.join("forma_shell_web_demo.js");
        let wasm_src = dir.join("forma_shell_web_demo_bg.wasm");
        if !js_src.is_file() || !wasm_src.is_file() {
            return Err(format!(
                "web pkg dir {} missing forma_shell_web_demo.js or forma_shell_web_demo_bg.wasm",
                dir.display()
            ));
        }
        std::fs::copy(&js_src, pkg_dst.join("forma_shell_web_demo.js"))
            .map_err(|e| format!("copy js failed: {e}"))?;
        std::fs::copy(&wasm_src, pkg_dst.join("forma_shell_web_demo_bg.wasm"))
            .map_err(|e| format!("copy wasm failed: {e}"))?;
        return Ok(());
    }

    let target_dir =
        resolve_wasm_target_dir(repo_root, std::env::var_os("CARGO_TARGET_DIR").as_deref());
    let wasm_target =
        target_dir.join("wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm");
    let source_roots = [
        repo_root.join("Cargo.lock"),
        repo_root.join("examples/forma-shell-web-demo/Cargo.toml"),
        repo_root.join("examples/forma-shell-web-demo/index.html"),
        repo_root.join("examples/forma-shell-web-demo/src"),
        repo_root.join("examples/forma-workbench"),
        repo_root.join("crates"),
    ];
    let newest_src = source_roots
        .iter()
        .map(|p| newest_mtime(p))
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let needs_build = match std::fs::metadata(&wasm_target).and_then(|m| m.modified()) {
        Ok(wasm_mtime) => wasm_mtime < newest_src,
        Err(_) => true,
    };

    if needs_build {
        let status = Command::new("cargo")
            .current_dir(repo_root)
            .args([
                "build",
                "-p",
                "forma-shell-web-demo",
                "--lib",
                "--profile",
                "release-small",
                "--target",
                "wasm32-unknown-unknown",
            ])
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("failed to invoke cargo build for web wasm: {e}"))?;
        if !status.success() {
            return Err(
                "cargo build -p forma-shell-web-demo --lib --profile release-small --target wasm32-unknown-unknown failed"
                    .to_owned(),
            );
        }
    }

    if !wasm_target.is_file() {
        return Err(format!(
            "freshly built wasm missing: {}",
            wasm_target.display()
        ));
    }
    let wasm_bindgen = command_in_path("wasm-bindgen")
        .ok_or_else(|| "wasm-bindgen not found in PATH (required for web capture)".to_owned())?;
    let status = Command::new(wasm_bindgen)
        .args(["--target", "web", "--out-dir"])
        .arg(pkg_dst)
        .arg(&wasm_target)
        .stdout(Stdio::null())
        .status()
        .map_err(|e| format!("failed to invoke wasm-bindgen: {e}"))?;
    if !status.success() {
        return Err("wasm-bindgen failed generating temp web pkg".to_owned());
    }
    Ok(())
}

fn alloc_ephemeral_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("allocate ephemeral port failed: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("local_addr failed: {e}"))
}

fn wait_for_cdp_ready(port: u16, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let addr = format!("127.0.0.1:{port}");
    while Instant::now() < deadline {
        if let Ok(mut stream) = TcpStream::connect(&addr) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let req = format!(
                "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut buf = [0u8; 256];
                if let Ok(n) = stream.read(&mut buf)
                    && String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200")
                {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!(
        "timed out waiting for Chrome CDP on 127.0.0.1:{port}"
    ))
}

const CDP_CAPTURE_SCRIPT: &str = r#"
import fs from "node:fs";

const httpPort = Number(process.env.FORMA_HTTP_PORT);
const cdpPort = Number(process.env.FORMA_CDP_PORT);
const outPng = process.env.FORMA_OUT_PNG;
const timeoutMs = 30000;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const assert = (cond, msg) => { if (!cond) throw new Error(msg); };

const listRes = await fetch(`http://127.0.0.1:${cdpPort}/json/list`);
assert(listRes.ok, `CDP /json/list failed: ${listRes.status}`);
const targets = await listRes.json();
let page = targets.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
if (!page) {
  const newRes = await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: "PUT" });
  assert(newRes.ok, `CDP /json/new failed: ${newRes.status}`);
  page = await newRes.json();
}
assert(page && page.webSocketDebuggerUrl, "no CDP page target");

const ws = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 1;
const pending = new Map();
const errors = [];

const rejectAllPending = (err) => {
  for (const [, p] of pending) {
    clearTimeout(p.timer);
    p.reject(err);
  }
  pending.clear();
};

ws.addEventListener("message", (ev) => {
  const msg = JSON.parse(String(ev.data));
  if (msg.id && pending.has(msg.id)) {
    const p = pending.get(msg.id);
    pending.delete(msg.id);
    clearTimeout(p.timer);
    if (msg.error) p.reject(new Error(JSON.stringify(msg.error)));
    else p.resolve(msg.result);
    return;
  }
  if (msg.method === "Runtime.exceptionThrown") {
    errors.push(`exception: ${JSON.stringify(msg.params.exceptionDetails?.text || msg.params)}`);
  } else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") {
    const text = (msg.params.args || []).map((a) => a.value ?? a.description ?? "").join(" ");
    errors.push(`console.error: ${text}`);
  } else if (msg.method === "Network.responseReceived" && msg.params.response?.status >= 400) {
    errors.push(`http ${msg.params.response.status}: ${msg.params.response.url}`);
  }
});

ws.addEventListener("close", () => {
  rejectAllPending(new Error("CDP WebSocket closed"));
});
ws.addEventListener("error", (e) => {
  rejectAllPending(new Error(`CDP WebSocket error: ${e.message || e}`));
});

await new Promise((resolve, reject) => {
  ws.addEventListener("open", resolve, { once: true });
  ws.addEventListener("error", (e) => reject(new Error(`WebSocket error: ${e.message || e}`)), { once: true });
});

const send = (method, params = {}) => new Promise((resolve, reject) => {
  const id = nextId++;
  const timer = setTimeout(() => {
    if (pending.has(id)) {
      pending.delete(id);
      reject(new Error(`CDP ${method} timed out`));
    }
  }, timeoutMs);
  pending.set(id, { resolve, reject, timer });
  ws.send(JSON.stringify({ id, method, params }));
});

const evalJson = async (expression) => {
  const res = await send("Runtime.evaluate", {
    expression,
    awaitPromise: true,
    returnByValue: true,
  });
  if (res.exceptionDetails) {
    throw new Error(`eval exception: ${res.exceptionDetails.text || JSON.stringify(res.exceptionDetails)}`);
  }
  return res.result?.value;
};

await send("Page.enable");
await send("Runtime.enable");
await send("Network.enable");
await send("Emulation.setDeviceMetricsOverride", {
  width: 1280,
  height: 900,
  deviceScaleFactor: 1,
  mobile: false,
});

await send("Page.navigate", { url: `http://127.0.0.1:${httpPort}/#case=buttons` });

const bootDeadline = Date.now() + timeoutMs;
while (true) {
  const state = await evalJson(`({ boot: window.__forma_boot, hasApi: typeof window.__forma !== "undefined" })`);
  if (state && state.boot === "error") {
    const pre = await evalJson(`document.querySelector("pre")?.textContent || ""`);
    throw new Error(`FormaUI wasm boot failed: ${pre} ${errors.join("; ")}`);
  }
  if (state && state.boot === "ready" && state.hasApi) break;
  if (Date.now() > bootDeadline) throw new Error("timed out waiting for window.__forma_boot === ready");
  await sleep(50);
}

const prevFull = await evalJson(`JSON.parse(window.__forma.debug_present_stats()).full`);
const fontOk = await evalJson(`window.formaLoadFont('./fonts/NotoSans-Regular.ttf')`);
assert(fontOk === true, `formaLoadFont failed: ${fontOk}`);

const frameDeadline = Date.now() + timeoutMs;
while (true) {
  const curFull = await evalJson(`JSON.parse(window.__forma.debug_present_stats()).full`);
  if (curFull > prevFull) break;
  if (Date.now() > frameDeadline) throw new Error(`timed out waiting for full > ${prevFull} (got ${curFull})`);
  await sleep(25);
}

const info = await evalJson(`(async () => {
  await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
  document.body.style.margin = '0';
  document.body.style.display = 'block';
  window.scrollTo(0, 0);
  const stage = document.getElementById('stage');
  if (!stage) throw new Error('#stage missing');
  stage.style.borderRadius = '0';
  stage.style.boxShadow = 'none';
  const r = stage.getBoundingClientRect();
  const stats = JSON.parse(window.__forma.debug_stats());
  return { x: r.x, y: r.y, width: r.width, height: r.height, backend: stats.backend };
})()`);

assert(
  Math.abs(info.width - 1120) < 0.5 && Math.abs(info.height - 700) < 0.5,
  `unexpected #stage rect: ${info.width}x${info.height}`,
);

const shot = await send("Page.captureScreenshot", {
  format: "png",
  clip: { x: info.x, y: info.y, width: 1120, height: 700, scale: 1 },
});
assert(shot && typeof shot.data === "string" && shot.data.length > 0, "empty screenshot");
assert(errors.length === 0, errors.join("; "));

fs.writeFileSync(outPng, Buffer.from(shot.data, "base64"));
console.log(JSON.stringify({ renderer: info.backend }));
ws.close();
"#;

fn capture_web_scenes(
    scenes: &[String],
    explicit_pkg: Option<&Path>,
) -> Result<Vec<BackendCapturedFrame>, String> {
    let chrome = find_chrome_binary()?;
    let node = check_node_v22()?;
    let repo_root = find_repo_root()?;
    let temp = TempDirGuard::create("forma-capture-web")?;
    let pkg_dir = temp.path().join("pkg");
    let fonts_dir = temp.path().join("fonts");
    let profile_dir = temp.path().join("chrome-profile");
    let out_png = temp.path().join("web-stage.png");
    std::fs::create_dir_all(&fonts_dir).map_err(|e| format!("create fonts dir: {e}"))?;
    std::fs::create_dir_all(&profile_dir).map_err(|e| format!("create profile dir: {e}"))?;

    prepare_web_pkg(&repo_root, &pkg_dir, explicit_pkg)?;
    std::fs::copy(
        repo_root.join("examples/forma-shell-web-demo/index.html"),
        temp.path().join("index.html"),
    )
    .map_err(|e| format!("copy index.html: {e}"))?;
    std::fs::copy(
        repo_root.join("crates/forma-text/assets/NotoSans-Regular.ttf"),
        fonts_dir.join("NotoSans-Regular.ttf"),
    )
    .map_err(|e| format!("copy NotoSans-Regular.ttf: {e}"))?;

    let server = StaticServer::start(temp.path().to_path_buf())?;
    let cdp_port = alloc_ephemeral_port()?;
    let mut chrome_cmd = Command::new(&chrome);
    chrome_cmd
        .args([
            "--headless=new",
            "--no-sandbox",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg(format!("--remote-debugging-port={cdp_port}"));
    if cfg!(target_os = "linux") {
        chrome_cmd.args([
            "--disable-gpu",
            "--enable-unsafe-swiftshader",
            "--use-gl=angle",
            "--use-angle=swiftshader-webgl",
        ]);
    }
    chrome_cmd
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _chrome_guard = ChildGuard(
        chrome_cmd
            .spawn()
            .map_err(|e| format!("failed to launch Chrome {}: {e}", chrome.display()))?,
    );
    wait_for_cdp_ready(cdp_port, Duration::from_secs(20))?;

    let output = Command::new(&node)
        .args(["--input-type=module", "-e", CDP_CAPTURE_SCRIPT])
        .env("FORMA_HTTP_PORT", server.port.to_string())
        .env("FORMA_CDP_PORT", cdp_port.to_string())
        .env("FORMA_OUT_PNG", &out_png)
        .output()
        .map_err(|e| format!("failed to run node CDP capture: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "web CDP capture failed: {} {}",
            stderr.trim(),
            stdout.trim()
        ));
    }
    let meta: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid web CDP metadata JSON: {e}"))?;
    let renderer = meta
        .get("renderer")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "web CDP capture missing negotiated renderer".to_owned())?
        .to_owned();
    let png_bytes = std::fs::read(&out_png).map_err(|e| format!("read web screenshot: {e}"))?;
    let decoded = decode_png(
        &png_bytes,
        MAX_PNG_WIRE_BYTES,
        MAX_PNG_DIM,
        MAX_PNG_DECODED_BYTES,
    )
    .map_err(|e| format!("decode web screenshot failed: {e}"))?;
    if decoded.width != WEB_STAGE_W || decoded.height != WEB_STAGE_H {
        return Err(format!(
            "unexpected web screenshot size {}x{} (expected {WEB_STAGE_W}x{WEB_STAGE_H})",
            decoded.width, decoded.height
        ));
    }
    let mut frames = Vec::with_capacity(scenes.len());
    for scene in scenes {
        frames.push(BackendCapturedFrame {
            backend: CaptureBackend::Web,
            renderer: renderer.clone(),
            scene: scene.clone(),
            buffer: decoded.clone(),
            png: png_bytes.clone(),
            encoded_blurs: None,
            hdr_target_format: None,
        });
    }
    Ok(frames)
}

fn base64_decode(input: &str) -> Result<Vec<u8>, CliError> {
    let cleaned: String = input.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    BASE64_STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|err| CliError::new(EXIT_IO, format!("invalid base64: {err}")))
}

fn luma(rgba: &[u8], pixel: usize) -> f64 {
    let base = pixel * 4;
    0.299 * f64::from(rgba[base])
        + 0.587 * f64::from(rgba[base + 1])
        + 0.114 * f64::from(rgba[base + 2])
}

fn ssim(a: &[u8], b: &[u8], width: u32, height: u32) -> f64 {
    let stride = width as usize;
    let mut total = 0.0_f64;
    let mut windows = 0_usize;
    let mut y0 = 0_usize;
    while y0 + SSIM_WINDOW <= height as usize {
        let mut x0 = 0_usize;
        while x0 + SSIM_WINDOW <= stride {
            let (mut ma, mut mb) = (0.0, 0.0);
            for y in y0..y0 + SSIM_WINDOW {
                for x in x0..x0 + SSIM_WINDOW {
                    ma += luma(a, y * stride + x);
                    mb += luma(b, y * stride + x);
                }
            }
            let n = f64::from((SSIM_WINDOW * SSIM_WINDOW) as u32);
            ma /= n;
            mb /= n;
            let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
            for y in y0..y0 + SSIM_WINDOW {
                for x in x0..x0 + SSIM_WINDOW {
                    let da = luma(a, y * stride + x) - ma;
                    let db = luma(b, y * stride + x) - mb;
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            // Population variance/covariance over the 8x8 window (Wang et al. 2004).
            va /= n;
            vb /= n;
            cov /= n;
            let num = (2.0 * ma * mb + SSIM_C1) * (2.0 * cov + SSIM_C2);
            let den = (ma * ma + mb * mb + SSIM_C1) * (va + vb + SSIM_C2);
            total += num / den;
            windows += 1;
            x0 += SSIM_WINDOW;
        }
        y0 += SSIM_WINDOW;
    }
    if windows == 0 {
        if a == b { 1.0 } else { 0.0 }
    } else {
        total / f64::from(windows as u32)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn capture_check_fails_when_baseline_missing() {
        let dir =
            std::env::temp_dir().join(format!("forma-capture-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = run_capture(&CaptureConfig {
            baseline_dir: dir,
            check: true,
            ..CaptureConfig::default()
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_IO);
        assert!(err.message.contains("missing baseline"), "{}", err.message);
    }

    #[test]
    fn capture_write_check_and_drift_detection() {
        let dir = std::env::temp_dir().join(format!("forma-capture-rw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (_out, code) = run_capture(&CaptureConfig {
            baseline_dir: dir.clone(),
            check: false,
            ..CaptureConfig::default()
        })
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let (out, code) = run_capture(&CaptureConfig {
            baseline_dir: dir.clone(),
            check: true,
            ..CaptureConfig::default()
        })
        .unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("check: match"), "{out}");

        let raw_path = dir.join("forma-capture.rgba");
        let mut raw = std::fs::read(&raw_path).unwrap();
        raw[0] = raw[0].wrapping_add(50);
        std::fs::write(&raw_path, &raw).unwrap();
        let (out, code) = run_capture(&CaptureConfig {
            baseline_dir: dir.clone(),
            check: true,
            ..CaptureConfig::default()
        })
        .unwrap();
        assert_eq!(code, EXIT_GATE);
        assert!(out.contains("DRIFT"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_passes_all_five_overlays_and_detects_missing_baseline() {
        let dir =
            std::env::temp_dir().join(format!("forma-capture-overlays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let overlays = parse_overlay_csv("hit_rects,voronoi,apca,focus_order,ax_tags").unwrap();
        assert_eq!(overlays.len(), 5);

        let missing = run_capture(&CaptureConfig {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.into(),
                driver: None,
            },
            baseline_dir: dir.clone(),
            check: true,
            overlays: overlays.clone(),
        })
        .unwrap_err();
        assert_eq!(missing.code, EXIT_IO);

        let (_out, code) = run_capture(&CaptureConfig {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.into(),
                driver: None,
            },
            baseline_dir: dir.clone(),
            check: false,
            overlays: overlays.clone(),
        })
        .unwrap();
        assert_eq!(code, EXIT_OK);
        let png = std::fs::read(dir.join("forma-capture.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let meta: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
        assert_eq!(
            meta["overlay"].as_str(),
            Some("hit_rects,voronoi,apca,focus_order,ax_tags")
        );
        assert!(meta["png_sha256"].as_str().is_some());

        let raw_path = dir.join("forma-capture.rgba");
        let mut raw = std::fs::read(&raw_path).unwrap();
        raw[0] = raw[0].wrapping_add(17);
        std::fs::write(&raw_path, &raw).unwrap();
        let (drift_out, drift_code) = run_capture(&CaptureConfig {
            target: AttachTarget::Story {
                id: DEFAULT_STORY.into(),
                driver: None,
            },
            baseline_dir: dir.clone(),
            check: true,
            overlays,
        })
        .unwrap();
        assert_eq!(drift_code, EXIT_GATE);
        assert!(drift_out.contains("DRIFT"), "{drift_out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("{prefix}-{}-{n}", std::process::id()))
    }

    fn run_cli(args: &[&str]) -> Result<(String, i32), CliError> {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        crate::run_with_status(&owned)
    }

    #[test]
    fn capture_legacy_baseline_flag_still_works() {
        let dir = unique_temp_dir("forma-capture-legacy");
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_str().unwrap();

        let (_out, code) = run_cli(&["capture", "--baseline", dir_s]).unwrap();
        assert_eq!(code, EXIT_OK);

        // Captured `default` story frame must be non-blank (>= 2 distinct RGBA colors).
        let raw = std::fs::read(dir.join("forma-capture.rgba")).unwrap();
        let distinct: std::collections::BTreeSet<[u8; 4]> =
            raw.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct.len() >= 2,
            "legacy capture produced blank frame with only {} distinct color(s)",
            distinct.len()
        );

        let (check_out, check_code) =
            run_cli(&["capture", "--check", "--baseline", dir_s]).unwrap();
        assert_eq!(check_code, EXIT_OK);
        assert!(check_out.contains("check: match"), "{check_out}");

        let raw_path = dir.join("forma-capture.rgba");
        let mut drifted = raw;
        drifted[0] = drifted[0].wrapping_add(25);
        std::fs::write(&raw_path, &drifted).unwrap();
        let (drift_out, drift_code) =
            run_cli(&["capture", "--check", "--baseline", dir_s]).unwrap();
        assert_eq!(drift_code, EXIT_GATE);
        assert!(drift_out.contains("DRIFT"), "{drift_out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_backends_json_and_thresholds() {
        // 1. Metric threshold & guard unit assertions.
        let mut a = vec![120u8; 8 * 8 * 4];
        for px in a.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let mut b_diff2 = a.clone();
        for px in b_diff2.as_chunks_mut::<4>().0 {
            px[0] = px[0].saturating_add(2);
        }
        let m2 = compute_pixel_metrics(&a, &b_diff2, (8, 8), (8, 8));
        assert_eq!(m2.max_channel_diff, 2);
        assert!(m2.ssim >= MIN_SSIM_THRESHOLD);

        let mut b_diff3 = a.clone();
        b_diff3[0] = b_diff3[0].saturating_add(3);
        let m3 = compute_pixel_metrics(&a, &b_diff3, (8, 8), (8, 8));
        assert_eq!(m3.max_channel_diff, 3);
        assert!(!metrics_pass(&m3));

        // Known 8x8 population-variance SSIM check.
        let mut w_a = vec![0u8; 8 * 8 * 4];
        let mut w_b = vec![0u8; 8 * 8 * 4];
        for idx in 0..64 {
            let va = if idx % 2 == 0 { 100u8 } else { 140u8 };
            let vb = if idx % 2 == 0 { 105u8 } else { 145u8 };
            w_a[idx * 4..idx * 4 + 4].copy_from_slice(&[va, va, va, 255]);
            w_b[idx * 4..idx * 4 + 4].copy_from_slice(&[vb, vb, vb, 255]);
        }
        let ma = 120.0_f64;
        let mb = 125.0_f64;
        let var = 400.0_f64;
        let expected_ssim = ((2.0 * ma * mb + SSIM_C1) * (2.0 * var + SSIM_C2))
            / ((ma * ma + mb * mb + SSIM_C1) * (var + var + SSIM_C2));
        let mw = compute_pixel_metrics(&w_a, &w_b, (8, 8), (8, 8));
        assert!(
            (mw.ssim - expected_ssim).abs() < 1e-6,
            "expected population-variance SSIM {expected_ssim}, got {}",
            mw.ssim
        );

        // Checkerboard noise must fail SSIM < 0.995.
        let mut checker_a = vec![0u8; 16 * 16 * 4];
        let mut checker_b = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                let va = if (x + y) % 2 == 0 { 0u8 } else { 255u8 };
                let vb = 255 - va;
                checker_a[i..i + 4].copy_from_slice(&[va, va, va, 255]);
                checker_b[i..i + 4].copy_from_slice(&[vb, vb, vb, 255]);
            }
        }
        let mc = compute_pixel_metrics(&checker_a, &checker_b, (16, 16), (16, 16));
        assert!(
            mc.ssim < MIN_SSIM_THRESHOLD,
            "checkerboard ssim={}",
            mc.ssim
        );

        // Guards: zero dims, mismatched dims, truncated slice, differing <8x8.
        let bad = PixelMetrics {
            max_channel_diff: 255,
            mean_abs_err: 255.0,
            ssim: 0.0,
        };
        assert_eq!(compute_pixel_metrics(&[], &[], (0, 0), (0, 0)), bad);
        assert_eq!(compute_pixel_metrics(&a, &a, (8, 8), (4, 16)), bad);
        assert_eq!(compute_pixel_metrics(&a[..12], &a, (8, 8), (8, 8)), bad);
        let small_a = [10u8; 4 * 4 * 4];
        let small_b = [20u8; 4 * 4 * 4];
        assert_eq!(
            compute_pixel_metrics(&small_a, &small_b, (4, 4), (4, 4)).ssim,
            0.0
        );

        // 2. CLI usage conflicts.
        let dir = unique_temp_dir("forma-capture-backends");
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_str().unwrap();
        assert_eq!(
            run_cli(&["capture", "--baseline", dir_s, "--backends", "cpu"])
                .unwrap_err()
                .code,
            crate::EXIT_USAGE
        );
        assert_eq!(
            run_cli(&[
                "capture",
                "--backends",
                "cpu",
                "--update",
                "--check",
                "--goldens-dir",
                dir_s
            ])
            .unwrap_err()
            .code,
            crate::EXIT_USAGE
        );

        // 3. Atomic --update refusal when any backend is runner-pending (`cpu,sim`).
        let (pending_out, pending_code) = run_cli(&[
            "capture",
            "--update",
            "--backends",
            "cpu,sim",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(pending_code, EXIT_GATE);
        let pending_json: Value = serde_json::from_str(&pending_out).unwrap();
        assert_eq!(pending_json["overall_pass"], Value::Bool(false));
        let pending_results = pending_json["results"].as_array().unwrap();
        assert!(!pending_results.is_empty());
        assert!(
            pending_results
                .iter()
                .all(|r| r["pass"] == Value::Bool(false) && r["status"] != "pass"),
            "aborted partial --update must never report pass: true or status: \"pass\": {pending_out}"
        );
        assert!(
            pending_results
                .iter()
                .filter(|r| r["backend"] == "cpu")
                .all(|r| r["status"] == "uncommitted"
                    && r["pass"] == Value::Bool(false)
                    && r["error"].as_str().is_some_and(|s| !s.is_empty())),
            "captured cpu entries on aborted partial --update must report status: \"uncommitted\": {pending_out}"
        );
        assert!(
            pending_results
                .iter()
                .any(|r| r["backend"] == "cpu" && r["status"] == "uncommitted"),
            "expected at least one uncommitted cpu entry: {pending_out}"
        );
        assert!(!dir.join("manifest.json").exists());
        assert!(!dir.join("cpu").exists());

        // 4. CPU --update -> --check round-trip + opaque alpha invariant + manifest fields.
        let (upd_out, upd_code) = run_cli(&[
            "capture",
            "--update",
            "--backends",
            "cpu",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(upd_code, EXIT_OK, "{upd_out}");
        let manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["schema_version"], Value::from(2));
        for scene in CPU_GPU_SCENES {
            let meta = scene_metadata(scene);
            let png_path = dir
                .join(default_platform_id())
                .join("cpu")
                .join(format!("{scene}.png"));
            let png_bytes = std::fs::read(&png_path).unwrap();
            let decoded = decode_png(
                &png_bytes,
                MAX_PNG_WIRE_BYTES,
                MAX_PNG_DIM,
                MAX_PNG_DECODED_BYTES,
            )
            .unwrap();
            assert_eq!(
                (decoded.width, decoded.height),
                (meta.width, meta.height),
                "scene {scene} dimensions mismatch"
            );
            assert!(
                decoded
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[3] == 255),
                "scene {scene} must have opaque alpha on every pixel"
            );
            let key = format!("{}/cpu/{scene}", default_platform_id());
            let entry = &manifest["entries"][&key];
            assert_eq!(entry["renderer"], Value::String("vello_cpu".into()));
            assert_eq!(entry["platform"], Value::String(default_platform_id()));
            assert_eq!(entry["status"], Value::String("verified".into()));
            assert_eq!(
                entry["path"],
                Value::String(format!("{}/cpu/{scene}.png", default_platform_id()))
            );
            assert!(entry["sha256"].as_str().is_some_and(|s| s.len() == 64));
            assert_eq!(entry["width"], Value::from(meta.width));
            assert_eq!(entry["height"], Value::from(meta.height));
            assert_eq!(entry["dpr"], Value::from(f64::from(meta.dpr)));
            assert_eq!(entry["color_space"], Value::String(meta.color_space.into()));
        }

        let (chk_out, chk_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(chk_code, EXIT_OK, "{chk_out}");
        let chk_json: Value = serde_json::from_str(&chk_out).unwrap();
        assert_eq!(chk_json["schema_version"], Value::from(1));
        assert_eq!(chk_json["overall_pass"], Value::Bool(true));
        for item in chk_json["results"].as_array().unwrap() {
            assert_eq!(item["backend"], Value::String("cpu".into()));
            assert_eq!(item["max_channel_diff"], Value::from(0));
            assert_eq!(item["mean_abs_err"], Value::from(0.0));
            assert_eq!(item["ssim"], Value::from(1.0));
            assert_eq!(item["status"], Value::String("pass".into()));
            assert_eq!(item["pass"], Value::Bool(true));
        }

        // 5. Corrupt a stored golden by +5 -> EXIT_GATE drift.
        let default_png = dir
            .join(default_platform_id())
            .join("cpu")
            .join("default.png");
        let mut decoded = decode_png(
            &std::fs::read(&default_png).unwrap(),
            MAX_PNG_WIRE_BYTES,
            MAX_PNG_DIM,
            MAX_PNG_DECODED_BYTES,
        )
        .unwrap();
        decoded.rgba[0] = decoded.rgba[0].saturating_add(5);
        std::fs::write(&default_png, encode_png(&decoded).unwrap()).unwrap();
        let (drift_out, drift_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(drift_code, EXIT_GATE, "{drift_out}");
        let drift_json: Value = serde_json::from_str(&drift_out).unwrap();
        assert_eq!(drift_json["overall_pass"], Value::Bool(false));
        let default_entry = drift_json["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["scene"] == "default")
            .unwrap();
        assert_eq!(default_entry["status"], Value::String("drift".into()));
        assert_eq!(default_entry["pass"], Value::Bool(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_sim_without_runner_reports_runner_pending_and_fails() {
        let dir = unique_temp_dir("forma-capture-sim");
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_str().unwrap();

        let (out, code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "sim",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(code, EXIT_GATE, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["overall_pass"], Value::Bool(false));
        assert_eq!(
            parsed["results"][0]["status"],
            Value::String("runner-pending".into())
        );
        assert_eq!(parsed["results"][0]["pass"], Value::Bool(false));
    }

    #[test]
    fn resolve_wasm_target_dir_respects_cargo_target_dir() {
        let repo = Path::new("/tmp/forma-repo");
        assert_eq!(
            resolve_wasm_target_dir(repo, None),
            PathBuf::from("/tmp/forma-repo/target")
        );
        assert_eq!(
            resolve_wasm_target_dir(repo, Some(std::ffi::OsStr::new(""))),
            PathBuf::from("/tmp/forma-repo/target")
        );
        assert_eq!(
            resolve_wasm_target_dir(repo, Some(std::ffi::OsStr::new("/custom/target"))),
            PathBuf::from("/custom/target")
        );
        assert_eq!(
            resolve_wasm_target_dir(repo, Some(std::ffi::OsStr::new("out/wasm-target"))),
            PathBuf::from("/tmp/forma-repo/out/wasm-target")
        );
    }

    #[test]
    fn exit_code_for_results_returns_exit_gate_for_gate_statuses() {
        let make = |status: &str| BackendResultEntry {
            platform: "linux-wayland".to_owned(),
            backend: "gpu".to_owned(),
            renderer: "none".to_owned(),
            scene: "backdrop_blur".to_owned(),
            width: 0,
            height: 0,
            max_channel_diff: 255,
            mean_abs_err: 255.0,
            ssim: 0.0,
            status: status.to_owned(),
            pass: false,
            error: Some("err".to_owned()),
        };
        for status in [
            "drift",
            "runner-pending",
            "pending-ci-remote",
            "missing-baseline",
            "manifest-sha-mismatch",
        ] {
            assert_eq!(
                exit_code_for_results(&[make(status)]),
                EXIT_GATE,
                "status `{status}` must map to EXIT_GATE"
            );
        }
        assert_eq!(exit_code_for_results(&[make("unavailable")]), EXIT_IO);
    }

    #[test]
    fn capture_check_fails_closed_on_pending_ci_remote_and_sha_mismatch() {
        let dir = unique_temp_dir("forma-capture-v2-failclosed");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_str().unwrap();

        let pending_manifest = json!({
            "schema_version": 2,
            "thresholds": {
                "max_channel_diff": MAX_CHANNEL_DIFF_LIMIT,
                "min_ssim": MIN_SSIM_THRESHOLD
            },
            "platforms": {
                "linux-wayland": { "status": "PENDING-CI-REMOTE" }
            },
            "entries": {
                "linux-wayland/cpu/backdrop_blur": {
                    "platform": "linux-wayland",
                    "capture_host": null,
                    "backend": "cpu",
                    "renderer": "vello_cpu",
                    "scene": "backdrop_blur",
                    "width": 320,
                    "height": 240,
                    "dpr": 1.0,
                    "color_space": "srgb",
                    "status": "PENDING-CI-REMOTE",
                    "path": null,
                    "sha256": null
                }
            }
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&pending_manifest).unwrap(),
        )
        .unwrap();

        let (out, code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--scenes",
            "backdrop_blur",
            "--platform",
            "linux-wayland",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(code, EXIT_GATE, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["overall_pass"], Value::Bool(false));
        assert_eq!(parsed["results"][0]["status"], "pending-ci-remote");

        // Verified PNG with valid pixels but mismatched sha256 -> manifest-sha-mismatch (EXIT_GATE).
        let (upd_out, upd_code) = run_cli(&[
            "capture",
            "--update",
            "--backends",
            "cpu",
            "--scenes",
            "default",
            "--platform",
            "macos-aarch64",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(upd_code, EXIT_OK, "{upd_out}");
        let mut manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        manifest["entries"]["macos-aarch64/cpu/default"]["sha256"] = Value::String("0".repeat(64));
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let (sha_out, sha_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--scenes",
            "default",
            "--platform",
            "macos-aarch64",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(sha_code, EXIT_GATE, "{sha_out}");
        let sha_json: Value = serde_json::from_str(&sha_out).unwrap();
        assert_eq!(sha_json["results"][0]["status"], "manifest-sha-mismatch");
        assert_eq!(sha_json["results"][0]["pass"], Value::Bool(false));

        // Verified entry with sha256: null must fail closed (never silently skip SHA verification).
        manifest["entries"]["macos-aarch64/cpu/default"]["sha256"] = Value::Null;
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let (null_sha_out, null_sha_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--scenes",
            "default",
            "--platform",
            "macos-aarch64",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(null_sha_code, EXIT_GATE, "{null_sha_out}");
        let null_sha_json: Value = serde_json::from_str(&null_sha_out).unwrap();
        assert_eq!(
            null_sha_json["results"][0]["status"],
            "manifest-sha-mismatch"
        );
        assert_eq!(null_sha_json["results"][0]["pass"], Value::Bool(false));

        // Verified entry with malformed/short sha256 must fail closed.
        manifest["entries"]["macos-aarch64/cpu/default"]["sha256"] =
            Value::String("deadbeef".into());
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let (bad_sha_out, bad_sha_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--scenes",
            "default",
            "--platform",
            "macos-aarch64",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(bad_sha_code, EXIT_GATE, "{bad_sha_out}");
        let bad_sha_json: Value = serde_json::from_str(&bad_sha_out).unwrap();
        assert_eq!(
            bad_sha_json["results"][0]["status"],
            "manifest-sha-mismatch"
        );
        assert_eq!(bad_sha_json["results"][0]["pass"], Value::Bool(false));

        // Restore valid disk sha256, then set unknown status with non-null path -> must fail closed!
        let disk_png = std::fs::read(dir.join("macos-aarch64/cpu/default.png")).unwrap();
        let valid_sha = sha256_hex(&disk_png);
        manifest["entries"]["macos-aarch64/cpu/default"]["sha256"] = Value::String(valid_sha);
        for bad_status in ["runner-pending", "pending", "verifed"] {
            manifest["entries"]["macos-aarch64/cpu/default"]["status"] =
                Value::String(bad_status.into());
            std::fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec_pretty(&manifest).unwrap(),
            )
            .unwrap();
            let (unk_out, unk_code) = run_cli(&[
                "capture",
                "--check",
                "--backends",
                "cpu",
                "--scenes",
                "default",
                "--platform",
                "macos-aarch64",
                "--goldens-dir",
                dir_s,
            ])
            .unwrap();
            assert_eq!(unk_code, EXIT_GATE, "status={bad_status}: {unk_out}");
            let unk_json: Value = serde_json::from_str(&unk_out).unwrap();
            assert_eq!(unk_json["overall_pass"], Value::Bool(false));
            assert_eq!(unk_json["results"][0]["pass"], Value::Bool(false));
            assert!(
                matches!(
                    unk_json["results"][0]["status"].as_str(),
                    Some("pending-ci-remote" | "manifest-sha-mismatch")
                ),
                "unexpected status for `{bad_status}`: {unk_out}"
            );
        }

        // Verified entry with path: null must fail closed.
        manifest["entries"]["macos-aarch64/cpu/default"]["status"] =
            Value::String("verified".into());
        manifest["entries"]["macos-aarch64/cpu/default"]["path"] = Value::Null;
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let (np_out, np_code) = run_cli(&[
            "capture",
            "--check",
            "--backends",
            "cpu",
            "--scenes",
            "default",
            "--platform",
            "macos-aarch64",
            "--goldens-dir",
            dir_s,
        ])
        .unwrap();
        assert_eq!(np_code, EXIT_GATE, "{np_out}");
        let np_json: Value = serde_json::from_str(&np_out).unwrap();
        assert_eq!(np_json["results"][0]["status"], "manifest-sha-mismatch");
        assert_eq!(np_json["results"][0]["pass"], Value::Bool(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_platform_id_and_manifest_path_reject_traversal() {
        for bad in [
            "../etc",
            "a/b",
            "a\\b",
            "",
            "MacOS",
            "linux wayland",
            "a\0b",
        ] {
            assert_eq!(
                validate_platform_id(bad).unwrap_err().code,
                crate::EXIT_USAGE,
                "expected EXIT_USAGE for platform `{bad}`"
            );
        }
        assert_eq!(
            validate_platform_id("macos-aarch64").unwrap(),
            "macos-aarch64"
        );
        for bad_rel in ["/abs.png", "../escape.png", "a\\b.png", "a%2fb.png", ""] {
            assert!(
                validate_relative_golden_path(bad_rel).is_err(),
                "expected reject for `{bad_rel}`"
            );
        }
        assert!(validate_relative_golden_path("macos-aarch64/cpu/default.png").is_ok());

        // commit_goldens preserves sibling OS entries intact.
        let dir = unique_temp_dir("forma-capture-merge-v2");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let initial = json!({
            "schema_version": 2,
            "thresholds": {
                "max_channel_diff": MAX_CHANNEL_DIFF_LIMIT,
                "min_ssim": MIN_SSIM_THRESHOLD
            },
            "platforms": {
                "linux-wayland": { "status": "PENDING-CI-REMOTE" }
            },
            "entries": {
                "linux-wayland/gpu/backdrop_blur": {
                    "platform": "linux-wayland",
                    "capture_host": null,
                    "backend": "gpu",
                    "renderer": "vello_gpu",
                    "scene": "backdrop_blur",
                    "width": 320,
                    "height": 240,
                    "dpr": 1.0,
                    "color_space": "srgb",
                    "status": "PENDING-CI-REMOTE",
                    "path": null,
                    "sha256": null
                }
            }
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&initial).unwrap(),
        )
        .unwrap();
        let frame = render_cpu_scene("default").unwrap();
        commit_goldens(&dir, &[frame], "windows-x64").unwrap();
        let merged: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(merged["schema_version"], Value::from(2));
        assert_eq!(
            merged["entries"]["linux-wayland/gpu/backdrop_blur"]["status"],
            "PENDING-CI-REMOTE"
        );
        assert_eq!(
            merged["entries"]["windows-x64/cpu/default"]["status"],
            "verified"
        );
        assert_eq!(
            merged["entries"]["windows-x64/cpu/default"]["path"],
            "windows-x64/cpu/default.png"
        );
        // Partial single-scene update must NOT mark the whole platform "verified".
        assert_eq!(
            merged["platforms"]["windows-x64"]["status"], "partial",
            "partial update must not mark platform verified: {merged}"
        );

        // Full cpu+gpu coverage marks the platform "verified".
        let mut full_frames = Vec::new();
        for scene in CPU_GPU_SCENES {
            let cpu_f = render_cpu_scene(scene).unwrap();
            let mut gpu_f = cpu_f.clone();
            gpu_f.backend = CaptureBackend::Gpu;
            gpu_f.renderer = "vello_gpu".to_owned();
            full_frames.push(cpu_f);
            full_frames.push(gpu_f);
        }
        commit_goldens(&dir, &full_frames, "windows-x64").unwrap();
        let full_merged: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(
            full_merged["platforms"]["windows-x64"]["status"], "verified",
            "full cpu+gpu coverage must mark platform verified: {full_merged}"
        );

        // Updating web-chromium refreshes multi-host metadata instead of leaving stale runner.
        let mut stale_web = full_merged;
        stale_web["platforms"]["web-chromium"] = json!({
            "os": "stale-os",
            "arch": "stale-arch",
            "runner": "macos-latest",
            "gpu_driver": "webgpu-chromium",
            "status": "PENDING-CI-REMOTE"
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&stale_web).unwrap(),
        )
        .unwrap();
        let mut web_frame = render_cpu_scene("default").unwrap();
        web_frame.backend = CaptureBackend::Web;
        web_frame.renderer = "webgpu".to_owned();
        web_frame.scene = "workbench-default".to_owned();
        commit_goldens(&dir, &[web_frame], "linux-wayland").unwrap();
        let web_merged: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(
            web_merged["platforms"]["web-chromium"]["status"],
            "verified"
        );
        assert_eq!(
            web_merged["platforms"]["web-chromium"]["os"],
            std::env::consts::OS
        );
        assert_eq!(
            web_merged["platforms"]["web-chromium"]["arch"],
            std::env::consts::ARCH
        );
        assert_eq!(
            web_merged["platforms"]["web-chromium"]["capture_host"],
            host_platform_id()
        );
        assert_eq!(
            web_merged["platforms"]["web-chromium"]["runner"],
            "multi-host (see entry capture_host)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_new_scenes_render_non_flat_expected_content() {
        for scene in ["backdrop_blur", "wide_color", "dpr_2x"] {
            assert!(CPU_GPU_SCENES.contains(&scene), "missing scene `{scene}`");
            let rendered = render_cpu_scene(scene).unwrap();
            let meta = scene_metadata(scene);
            assert_eq!(
                (rendered.buffer.width, rendered.buffer.height),
                (meta.width, meta.height)
            );
            let distinct: std::collections::BTreeSet<[u8; 4]> = rendered
                .buffer
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .collect();
            assert!(
                distinct.len() >= 8,
                "scene {scene} produced only {} distinct RGBA colors",
                distinct.len()
            );
            assert!(
                rendered
                    .buffer
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[3] == 255),
                "scene {scene} must be fully opaque"
            );
        }

        let dpr = render_cpu_scene("dpr_2x").unwrap();
        assert_eq!(dpr.buffer.rgba.len(), 640 * 480 * 4);

        let wc = render_cpu_scene("wide_color").unwrap();
        let stride = wc.buffer.width as usize;
        // Center of top-left Display P3 red swatch (x=16..70, y=20..84).
        let idx = (50 * stride + 40) * 4;
        let [r, g, b, a] = [
            wc.buffer.rgba[idx],
            wc.buffer.rgba[idx + 1],
            wc.buffer.rgba[idx + 2],
            wc.buffer.rgba[idx + 3],
        ];
        assert_eq!(a, 255);
        assert!(
            r > 200 && r > g && r > b,
            "expected Display P3 red swatch, got [{r},{g},{b},{a}]"
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn gpu_backdrop_blur_encodes_two_blurs_wide_color_hdr_and_dpr_2x_dimensions() {
        let frames = render_gpu_scenes(&[
            "backdrop_blur".to_owned(),
            "wide_color".to_owned(),
            "dpr_2x".to_owned(),
        ])
        .expect("GPU scenes should render on available adapter");
        assert_eq!(frames.len(), 3);

        // Nested BackdropBlur must promote BOTH blurs to Dual-Kawase (not fall back to flat tint).
        let blur_frame = &frames[0];
        assert_eq!(blur_frame.encoded_blurs, Some(2));

        // Wide color records actual hdr_target_format only when Rgba16Float is active.
        let wc_frame = &frames[1];
        assert_eq!((wc_frame.buffer.width, wc_frame.buffer.height), (320, 240));
        if let Some(ref fmt) = wc_frame.hdr_target_format {
            assert_eq!(fmt, "Rgba16Float");
        }

        // dpr_2x must use a 640x480 GPU target, never reuse 320x240.
        let dpr_frame = &frames[2];
        assert_eq!(
            (dpr_frame.buffer.width, dpr_frame.buffer.height),
            (640, 480)
        );
        assert_eq!(dpr_frame.buffer.rgba.len(), 640 * 480 * 4);
    }

    #[test]
    fn manifest_includes_harmonyos_pc_and_mobile_slots() {
        for platform in ["harmonyos-pc", "harmonyos-mobile"] {
            assert!(
                KNOWN_PLATFORMS.contains(&platform),
                "KNOWN_PLATFORMS must contain `{platform}`"
            );
        }

        let manifest_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/goldens/manifest.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest_path.display()));
        let manifest: Value = serde_json::from_str(&raw).unwrap();

        let platforms = manifest["platforms"].as_object().unwrap();
        let entries = manifest["entries"].as_object().unwrap();

        for (platform, expected_runner) in [
            ("harmonyos-pc", "self-hosted,ohos,pc-2in1"),
            ("harmonyos-mobile", "self-hosted,ohos,mobile"),
        ] {
            let plat_obj = platforms
                .get(platform)
                .unwrap_or_else(|| panic!("manifest .platforms missing `{platform}`"));
            assert_eq!(
                plat_obj["status"],
                Value::String("PENDING-CI-REMOTE".into())
            );
            assert_eq!(plat_obj["os"], Value::String("harmonyos".into()));
            assert_eq!(plat_obj["arch"], Value::String("aarch64".into()));
            assert_eq!(plat_obj["gpu_driver"], Value::String("oh-vulkan".into()));
            assert_eq!(plat_obj["runner"], Value::String(expected_runner.into()));

            let expected_keys = expected_entry_keys_for_platform(platform);
            assert_eq!(expected_keys.len(), CPU_GPU_SCENES.len() * 2);
            for key in expected_keys {
                let entry = entries
                    .get(&key)
                    .unwrap_or_else(|| panic!("manifest .entries missing `{key}`"));
                let scene = entry["scene"].as_str().unwrap();
                let meta = scene_metadata(scene);
                assert_eq!(entry["platform"], Value::String(platform.into()));
                assert_eq!(entry["status"], Value::String("PENDING-CI-REMOTE".into()));
                assert_eq!(entry["path"], Value::Null);
                assert_eq!(entry["sha256"], Value::Null);
                assert_eq!(entry["capture_host"], Value::Null);
                assert_eq!(entry["width"], Value::from(meta.width));
                assert_eq!(entry["height"], Value::from(meta.height));
                assert_eq!(entry["dpr"], Value::from(f64::from(meta.dpr)));
                assert_eq!(entry["color_space"], Value::String(meta.color_space.into()));
            }
        }
    }

    #[test]
    fn load_manifest_for_check_rejects_v1_and_missing() {
        let dir = unique_temp_dir("forma-capture-manifest-strict-v2");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join("manifest.json");

        // 1. Missing manifest.json must return EXIT_IO (never Ok(None)).
        let missing_err = load_manifest_for_check(&dir)
            .expect_err("missing manifest.json must fail with EXIT_IO");
        assert_eq!(missing_err.code, EXIT_IO);

        // 2. Corrupt JSON must return EXIT_IO.
        std::fs::write(&manifest_path, b"{not valid json").unwrap();
        let corrupt_err = load_manifest_for_check(&dir)
            .expect_err("corrupt manifest.json must fail with EXIT_IO");
        assert_eq!(corrupt_err.code, EXIT_IO);

        // 3. schema_version = 1 must return EXIT_IO.
        let v1 = json!({
            "schema_version": 1,
            "platforms": {},
            "entries": {}
        });
        std::fs::write(&manifest_path, serde_json::to_vec_pretty(&v1).unwrap()).unwrap();
        let v1_err = load_manifest_for_check(&dir)
            .expect_err("schema_version = 1 manifest must fail with EXIT_IO");
        assert_eq!(v1_err.code, EXIT_IO);

        // 4. schema_version = 2 succeeds.
        let v2 = json!({
            "schema_version": GOLDEN_MANIFEST_SCHEMA_VERSION,
            "platforms": {},
            "entries": {}
        });
        std::fs::write(&manifest_path, serde_json::to_vec_pretty(&v2).unwrap()).unwrap();
        assert!(load_manifest_for_check(&dir).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_sim_from_env_round_trips_and_rejects_blank() {
        let dir = unique_temp_dir("forma-capture-sim-env");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Build a valid non-uniform 16x16 RGBA PNG.
        let mut rgba = vec![0u8; 16 * 16 * 4];
        for y in 0..16u32 {
            for x in 0..16u32 {
                let idx = ((y * 16 + x) * 4) as usize;
                rgba[idx] = (x * 16) as u8;
                rgba[idx + 1] = (y * 16) as u8;
                rgba[idx + 2] = 128;
                rgba[idx + 3] = 255;
            }
        }
        let valid_png = encode_png(&PixelBuffer {
            width: 16,
            height: 16,
            rgba,
        })
        .unwrap();
        let valid_path = dir.join("sim-valid.png");
        std::fs::write(&valid_path, &valid_png).unwrap();

        // Blank/solid dummy PNG must be rejected loudly.
        let blank_png = encode_png(&PixelBuffer {
            width: 16,
            height: 16,
            rgba: vec![255u8; 16 * 16 * 4],
        })
        .unwrap();
        let blank_path = dir.join("sim-blank.png");
        std::fs::write(&blank_path, &blank_png).unwrap();

        let goldens_dir = dir.join("goldens");
        let make_cfg = |platform: &str, update: bool| BackendCaptureConfig {
            backends: vec![CaptureBackend::Sim],
            scenes: Vec::new(),
            goldens_dir: goldens_dir.clone(),
            update,
            web_pkg: None,
            platform: Some(platform.to_owned()),
        };

        // Unset sim PNG returns honest runner-pending (EXIT_GATE).
        let (unset_out, unset_code) =
            run_capture_backends_with_sim_env(&make_cfg("android-emu", false), None, None).unwrap();
        assert_eq!(unset_code, EXIT_GATE, "{unset_out}");
        let unset_json: Value = serde_json::from_str(&unset_out).unwrap();
        assert_eq!(unset_json["results"][0]["status"], "runner-pending");

        // Blank PNG rejected on --update without writing manifest.json.
        let (blank_out, blank_code) = run_capture_backends_with_sim_env(
            &make_cfg("android-emu", true),
            Some(&blank_path),
            None,
        )
        .unwrap();
        assert_eq!(blank_code, EXIT_IO, "{blank_out}");
        let blank_json: Value = serde_json::from_str(&blank_out).unwrap();
        assert_eq!(blank_json["overall_pass"], Value::Bool(false));
        assert_eq!(blank_json["results"][0]["status"], "unavailable");
        assert!(!goldens_dir.join("manifest.json").exists());

        // Missing PNG rejected on --update without writing manifest.json.
        let (miss_out, miss_code) = run_capture_backends_with_sim_env(
            &make_cfg("ios-sim", true),
            Some(&dir.join("does-not-exist.png")),
            None,
        )
        .unwrap();
        assert_eq!(miss_code, EXIT_IO, "{miss_out}");
        assert!(!goldens_dir.join("manifest.json").exists());

        // Round-trip --update then --check for both android-emu and ios-sim.
        for (platform, expected_renderer) in [
            ("android-emu", "vello_cpu-composited"),
            ("ios-sim", "vello_cpu-sim"),
        ] {
            let (upd_out, upd_code) = run_capture_backends_with_sim_env(
                &make_cfg(platform, true),
                Some(&valid_path),
                None,
            )
            .unwrap();
            assert_eq!(upd_code, EXIT_OK, "{platform} update: {upd_out}");

            let (chk_out, chk_code) = run_capture_backends_with_sim_env(
                &make_cfg(platform, false),
                Some(&valid_path),
                None,
            )
            .unwrap();
            assert_eq!(chk_code, EXIT_OK, "{platform} check: {chk_out}");
            let chk_json: Value = serde_json::from_str(&chk_out).unwrap();
            assert_eq!(chk_json["overall_pass"], Value::Bool(true));
            assert_eq!(chk_json["results"][0]["renderer"], expected_renderer);
            assert_eq!(chk_json["results"][0]["status"], "pass");
            assert_eq!(chk_json["results"][0]["max_channel_diff"], Value::from(0));
            assert_eq!(chk_json["results"][0]["ssim"], Value::from(1.0));
        }

        let manifest: Value = serde_json::from_str(
            &std::fs::read_to_string(goldens_dir.join("manifest.json")).unwrap(),
        )
        .unwrap();
        for (platform, expected_renderer) in [
            ("android-emu", "vello_cpu-composited"),
            ("ios-sim", "vello_cpu-sim"),
        ] {
            assert_eq!(manifest["platforms"][platform]["status"], "verified");
            let key = format!("{platform}/sim/default");
            let entry = &manifest["entries"][&key];
            assert_eq!(entry["status"], "verified");
            assert_eq!(entry["renderer"], expected_renderer);
            assert_eq!(entry["width"], Value::from(16));
            assert_eq!(entry["height"], Value::from(16));
            assert_eq!(entry["capture_host"], host_platform_id());
            assert_eq!(entry["path"], format!("{platform}/sim/default.png"));
            assert!(entry["sha256"].as_str().is_some_and(is_valid_sha256_hex));
        }

        // Renderer override is honored.
        let (ovr_out, ovr_code) = run_capture_backends_with_sim_env(
            &make_cfg("android-emu", true),
            Some(&valid_path),
            Some("vulkan-emu"),
        )
        .unwrap();
        assert_eq!(ovr_code, EXIT_OK, "{ovr_out}");
        let ovr_json: Value = serde_json::from_str(&ovr_out).unwrap();
        assert_eq!(ovr_json["results"][0]["renderer"], "vulkan-emu");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
