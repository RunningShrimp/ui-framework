//! `forma capture`: deterministic `vello_cpu` offscreen capture and baseline verification.

use std::path::Path;

use forma_ax::journal::sha256_hex;
use forma_kernel::FormaError;
use forma_render::{CpuBackend, encode_png};
use forma_runtime::FrameEngine;
use serde_json::{Map, Value};

use crate::inspect::{SceneKind, VIEWPORT_H, VIEWPORT_W, build_and_tick};
use crate::{CliError, EXIT_GATE, EXIT_IO, EXIT_OK};

const SSIM_C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
const SSIM_C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
const SSIM_WINDOW: usize = 8;

/// Rendered frame plus deterministic hashes.
pub struct CapturedFrame {
    /// PNG bytes.
    pub png: Vec<u8>,
    /// Raw RGBA bytes.
    pub rgba: Vec<u8>,
    /// JSON metadata.
    pub meta: String,
    /// Width in px.
    pub width: u32,
    /// Height in px.
    pub height: u32,
    /// SHA-256 of raw RGBA bytes.
    pub rgba_sha256: String,
    /// SHA-256 of PNG bytes.
    pub png_sha256: String,
}

/// Render a ticked engine via `CpuBackend` and encode PNG + hashes.
pub fn render(engine: &mut FrameEngine, scene: &str) -> Result<CapturedFrame, FormaError> {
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
    meta.insert("scene".into(), Value::String(scene.to_owned()));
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

/// Capture `scene` and either write baseline artifacts to `dir` or verify against them.
///
/// With `check = true`, fails explicitly with `EXIT_IO` (`3`) and `missing baseline`
/// when `dir/meta.json` or `dir/forma-capture.rgba` does not exist.
pub fn run_capture(scene: SceneKind, dir: &Path, check: bool) -> Result<(String, i32), CliError> {
    let (mut engine, nodes) =
        build_and_tick(scene, 4).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    engine.set_backend(Box::new(CpuBackend::new(
        VIEWPORT_W as u16,
        VIEWPORT_H as u16,
    )));
    let _ = nodes;
    let frame =
        render(&mut engine, scene.as_str()).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    if !check {
        std::fs::create_dir_all(dir)
            .map_err(|e| CliError::new(EXIT_IO, format!("cannot create {}: {e}", dir.display())))?;
        for (name, bytes) in [
            ("forma-capture.png", frame.png.as_slice()),
            ("forma-capture.rgba", frame.rgba.as_slice()),
            ("meta.json", frame.meta.as_bytes()),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).map_err(|e| {
                CliError::new(EXIT_IO, format!("cannot write {}: {e}", path.display()))
            })?;
        }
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
    let raw_path = dir.join("forma-capture.rgba");
    if !meta_path.is_file() || !raw_path.is_file() {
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
    if frame.rgba_sha256 == expected && frame.rgba_sha256 == stored_sha {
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
    Ok((
        format!(
            "capture --check: DRIFT\nmeta={expected} stored={stored_sha} got={}\nssim_diagnostic: {diag}\n",
            frame.rgba_sha256
        ),
        EXIT_GATE,
    ))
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
        let err = run_capture(SceneKind::Demo, &dir, true).unwrap_err();
        assert_eq!(err.code, EXIT_IO);
        assert!(err.message.contains("missing baseline"), "{}", err.message);
    }

    #[test]
    fn capture_write_check_and_drift_detection() {
        let dir = std::env::temp_dir().join(format!("forma-capture-rw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (_out, code) = run_capture(SceneKind::Demo, &dir, false).unwrap();
        assert_eq!(code, EXIT_OK);
        let (out, code) = run_capture(SceneKind::Demo, &dir, true).unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("check: match"), "{out}");

        let raw_path = dir.join("forma-capture.rgba");
        let mut raw = std::fs::read(&raw_path).unwrap();
        raw[0] = raw[0].wrapping_add(50);
        std::fs::write(&raw_path, &raw).unwrap();
        let (out, code) = run_capture(SceneKind::Demo, &dir, true).unwrap();
        assert_eq!(code, EXIT_GATE);
        assert!(out.contains("DRIFT"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
