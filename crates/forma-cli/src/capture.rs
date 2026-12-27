//! `forma capture`: deterministic `vello_cpu` offscreen capture, overlays, and baseline verification.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use forma_ax::journal::sha256_hex;
use forma_ax::{AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, TOOL_CAPTURE_FRAME};
use forma_kernel::{FormaError, HitlLedger, PayloadValue, ReactiveGraph};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use serde_json::{Map, Value, json};

use crate::attach::{AttachTarget, send_protocol_op};
use crate::inspect::{DEFAULT_STORY, VIEWPORT_H, VIEWPORT_W, build_story};
use crate::{CliError, EXIT_GATE, EXIT_IO, EXIT_OK};

const SSIM_C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
const SSIM_C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
const SSIM_WINDOW: usize = 8;

/// All supported non-mutating diagnostic overlay layers (`forma-ax` `capture_frame`).
pub const ALL_OVERLAYS: &[&str] = &["hit_rects", "voronoi", "apca", "focus_order", "ax_tags"];

/// `forma capture` configuration.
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
    let (mut engine, root) =
        build_story(story_id, 4).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    engine.set_backend(Box::new(CpuBackend::new(
        VIEWPORT_W as u16,
        VIEWPORT_H as u16,
    )));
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
    let result = send_protocol_op(target, "capture", params)?;
    let b64 = result
        .get("data")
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

fn base64_decode(input: &str) -> Result<Vec<u8>, CliError> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a' + 26),
            b'0'..=b'9' => u32::from(byte - b'0' + 52),
            b'+' => 62,
            b'/' => 63,
            other => {
                return Err(CliError::new(
                    EXIT_IO,
                    format!("invalid base64 byte {other:#x}"),
                ));
            }
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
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
            let num = (2.0 * ma * mb + SSIM_C1) * (2.0 * cov + SSIM_C2);
            let den = (ma * ma + mb * mb + SSIM_C1) * (va + vb + SSIM_C2);
            total += num / den;
            windows += 1;
            x0 += SSIM_WINDOW;
        }
        y0 += SSIM_WINDOW;
    }
    if windows == 0 {
        1.0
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
}
