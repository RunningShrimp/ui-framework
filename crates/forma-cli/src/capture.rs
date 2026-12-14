//! `forma capture`:确定性像素基线与自检(E8;PHASE-10-VERIFY-E8-M1 §4)。
//!
//! 用 CPU 后端把共享演示场景(`crate::demo`)光栅成 PNG + 原始 RGBA,并写
//! 元数据(双 SHA-256)。`--check` 用**精确哈希**判定基线是否漂移;漂移时
//! 追加亮度 SSIM 诊断值(8×8 亮度窗,常数稳定项),帮助人工判断漂移量级。
//! 跨架构像素等价**不作主张**(CI 只做写→读自洽)。

use std::path::Path;

use forma_ax::journal::sha256_hex;
use forma_engine::FrameEngine;
use forma_kernel::FormaError;
use forma_render::encode_png;
use serde_json::{Map, Value};

use crate::{CliError, EXIT_OK, EXIT_RUNTIME};

/// SSIM 常数稳定项 C1 = (0.01·255)²。
const SSIM_C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);

/// SSIM 常数稳定项 C2 = (0.03·255)²。
const SSIM_C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);

/// SSIM 亮度窗边长(非重叠 8×8)。
const SSIM_WINDOW: usize = 8;

/// 一次渲染的完整产物。
pub struct CapturedFrame {
    /// PNG 字节(确定性编码,无滤波)。
    pub png: Vec<u8>,
    /// 原始 RGBA 字节(与 PNG 同像素)。
    pub rgba: Vec<u8>,
    /// 元数据 JSON(字段字典序)。
    pub meta: String,
    /// 宽(像素)。
    pub width: u32,
    /// 高(像素)。
    pub height: u32,
    /// RGBA SHA-256 十六进制。
    pub rgba_sha256: String,
    /// PNG SHA-256 十六进制。
    pub png_sha256: String,
}

/// 用 CPU 后端渲染演示场景并产出全部哈希(调用前需已 `tick_scene`)。
///
/// # Errors
///
/// 引擎读回或 PNG 编码失败时透传 [`FormaError`]。
pub fn render(engine: &mut FrameEngine, scene: &str) -> Result<CapturedFrame, FormaError> {
    let buffer = engine.capture_rgba()?;
    let png = encode_png(&buffer)?;
    let mut meta = Map::new();
    meta.insert("height".to_owned(), Value::from(buffer.height));
    meta.insert("node_count".to_owned(), Value::from(engine.ax.len()));
    meta.insert("png_sha256".to_owned(), Value::String(sha256_hex(&png)));
    meta.insert("renderer".to_owned(), Value::String("cpu".to_owned()));
    meta.insert(
        "rgba_sha256".to_owned(),
        Value::String(sha256_hex(&buffer.rgba)),
    );
    meta.insert("scene".to_owned(), Value::String(scene.to_owned()));
    meta.insert("width".to_owned(), Value::from(buffer.width));
    Ok(CapturedFrame {
        width: buffer.width,
        height: buffer.height,
        rgba_sha256: sha256_hex(&buffer.rgba),
        png_sha256: sha256_hex(&png),
        png,
        rgba: buffer.rgba,
        meta: Value::Object(meta).to_string(),
    })
}

/// `capture` 子命令:`--baseline <dir>` 写基线;`--check` 与基线精确比对。
///
/// 返回报告文本与退出码(漂移/基线缺失/损坏 = [`crate::EXIT_RUNTIME`])。
///
/// # Errors
///
/// 渲染或文件 IO 失败时透传 [`CliError`]。
pub fn run_baseline(
    engine: &mut FrameEngine,
    scene: &str,
    dir: &Path,
    check: bool,
) -> Result<(String, i32), CliError> {
    let frame =
        render(engine, scene).map_err(|e| CliError::usage(&format!("render failed: {e}")))?;
    if !check {
        write_baseline(dir, &frame)?;
        let mut text = format!(
            "capture: {}x{} png_sha256={} rgba_sha256={}\n",
            frame.width, frame.height, frame.png_sha256, frame.rgba_sha256
        );
        text.push_str(&format!("written: {}\n", dir.display()));
        return Ok((text, EXIT_OK));
    }
    check_baseline(dir, &frame)
}

/// 基线落盘:`forma-capture.png` + `forma-capture.rgba` + `meta.json`。
fn write_baseline(dir: &Path, frame: &CapturedFrame) -> Result<(), CliError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| CliError::usage(&format!("cannot create {}: {e}", dir.display())))?;
    let png_path = dir.join("forma-capture.png");
    let raw_path = dir.join("forma-capture.rgba");
    let meta_path = dir.join("meta.json");
    std::fs::write(&png_path, &frame.png)
        .map_err(|e| CliError::usage(&format!("cannot write {}: {e}", png_path.display())))?;
    std::fs::write(&raw_path, &frame.rgba)
        .map_err(|e| CliError::usage(&format!("cannot write {}: {e}", raw_path.display())))?;
    std::fs::write(&meta_path, &frame.meta)
        .map_err(|e| CliError::usage(&format!("cannot write {}: {e}", meta_path.display())))?;
    Ok(())
}

/// `--check`:读回基线元数据与原始 RGBA,与本次渲染精确比对。
fn check_baseline(dir: &Path, frame: &CapturedFrame) -> Result<(String, i32), CliError> {
    let meta_path = dir.join("meta.json");
    let raw_path = dir.join("forma-capture.rgba");
    let raw = std::fs::read_to_string(&meta_path).map_err(|e| {
        CliError::usage(&format!(
            "baseline missing or unreadable {}: {e}",
            meta_path.display()
        ))
    })?;
    let meta: Value = serde_json::from_str(&raw).map_err(|e| {
        CliError::usage(&format!("baseline malformed {}: {e}", meta_path.display()))
    })?;
    let expected_rgba_sha = meta
        .get("rgba_sha256")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CliError::usage(&format!(
                "baseline missing rgba_sha256: {}",
                meta_path.display()
            ))
        })?
        .to_owned();
    let stored = std::fs::read(&raw_path).map_err(|e| {
        CliError::usage(&format!(
            "baseline missing or unreadable {}: {e}",
            raw_path.display()
        ))
    })?;
    let stored_sha = sha256_hex(&stored);
    let mut text = format!("capture --check: got rgba_sha256={}\n", frame.rgba_sha256);
    if frame.rgba_sha256 == expected_rgba_sha && frame.rgba_sha256 == stored_sha {
        text.push_str("check: match\n");
        return Ok((text, EXIT_OK));
    }
    text.push_str(&format!(
        "drift: meta={expected_rgba_sha} stored={stored_sha} got={}\n",
        frame.rgba_sha256
    ));
    if stored.len() == frame.rgba.len()
        && stored.len() == frame.width as usize * frame.height as usize * 4
    {
        text.push_str(&format!(
            "ssim_diagnostic: {:.4}\n",
            ssim(&stored, &frame.rgba, frame.width, frame.height)
        ));
    } else {
        text.push_str(&format!(
            "ssim_diagnostic: n/a (stored {} bytes vs frame {} bytes)\n",
            stored.len(),
            frame.rgba.len()
        ));
    }
    text.push_str("check: DRIFT\n");
    Ok((text, EXIT_RUNTIME))
}

/// 单像素 Rec.601 亮度(诊断口径,不做感知均匀化;详设 §4 同系数)。
fn luma(rgba: &[u8], pixel: usize) -> f64 {
    let base = pixel * 4;
    0.299 * f64::from(rgba[base])
        + 0.587 * f64::from(rgba[base + 1])
        + 0.114 * f64::from(rgba[base + 2])
}

/// 亮度 SSIM 诊断值:8×8 非重叠窗(行优先切分)统计量的标准式均值;
/// 零方差窗退化为亮度均值项,不额外特判。
fn ssim(a: &[u8], b: &[u8], width: u32, height: u32) -> f64 {
    let stride = width as usize;
    let mut total = 0.0_f64;
    let mut windows = 0_usize;
    let mut y0 = 0_usize;
    while y0 + SSIM_WINDOW <= height as usize {
        let mut x0 = 0_usize;
        while x0 + SSIM_WINDOW <= stride {
            let mut mean_a = 0.0_f64;
            let mut mean_b = 0.0_f64;
            for y in y0..y0 + SSIM_WINDOW {
                for x in x0..x0 + SSIM_WINDOW {
                    mean_a += luma(a, y * stride + x);
                    mean_b += luma(b, y * stride + x);
                }
            }
            let count = f64::from((SSIM_WINDOW * SSIM_WINDOW) as u32);
            mean_a /= count;
            mean_b /= count;
            let mut var_a = 0.0_f64;
            let mut var_b = 0.0_f64;
            let mut covar = 0.0_f64;
            for y in y0..y0 + SSIM_WINDOW {
                for x in x0..x0 + SSIM_WINDOW {
                    let da = luma(a, y * stride + x) - mean_a;
                    let db = luma(b, y * stride + x) - mean_b;
                    var_a += da * da;
                    var_b += db * db;
                    covar += da * db;
                }
            }
            let numerator = (2.0 * mean_a * mean_b + SSIM_C1) * (2.0 * covar + SSIM_C2);
            let denominator =
                (mean_a * mean_a + mean_b * mean_b + SSIM_C1) * (var_a + var_b + SSIM_C2);
            total += numerator / denominator;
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
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::demo::{VIEWPORT_HEIGHT, VIEWPORT_WIDTH, build_demo_scene, tick_scene};
    use forma_layout::Size;

    fn demo_engine() -> (FrameEngine, crate::demo::DemoScene) {
        let mut engine = FrameEngine::new(Size {
            width: VIEWPORT_WIDTH,
            height: VIEWPORT_HEIGHT,
        });
        engine.backend = Box::new(forma_render::CpuBackend::new(320, 240));
        let scene = build_demo_scene(&mut engine).unwrap();
        tick_scene(&mut engine, scene.root).unwrap();
        (engine, scene)
    }

    #[test]
    fn render_is_deterministic_with_matching_hashes() {
        let (mut engine, _scene) = demo_engine();
        let first = render(&mut engine, "forma-demo").unwrap();
        let second = render(&mut engine, "forma-demo").unwrap();
        assert_eq!(first.rgba_sha256, second.rgba_sha256);
        assert_eq!(first.png_sha256, second.png_sha256);
        assert_eq!(first.width, 320);
        assert_eq!(first.height, 240);
        assert!(first.meta.contains("\"renderer\":\"cpu\""));
    }

    #[test]
    fn write_then_check_matches() {
        let (mut engine, _scene) = demo_engine();
        let dir = std::env::temp_dir().join("forma-e8-capture-tests");
        let (_t, code) = run_baseline(&mut engine, "forma-demo", &dir, false).unwrap();
        assert_eq!(code, EXIT_OK);
        let (text, code) = run_baseline(&mut engine, "forma-demo", &dir, true).unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(text.contains("check: match"));
    }

    #[test]
    fn tampered_baseline_reports_drift_and_ssim() {
        let (mut engine, _scene) = demo_engine();
        let dir = std::env::temp_dir().join("forma-e8-capture-drift");
        let _ = std::fs::remove_dir_all(&dir);
        let (_t, code) = run_baseline(&mut engine, "forma-demo", &dir, false).unwrap();
        assert_eq!(code, EXIT_OK);
        // 篡改 raw 第一个字节 → 哈希漂移 + SSIM 诊断可解析。
        let raw_path = dir.join("forma-capture.rgba");
        let mut raw = std::fs::read(&raw_path).unwrap();
        raw[0] = raw[0].wrapping_add(40);
        std::fs::write(&raw_path, &raw).unwrap();
        let (text, code) = run_baseline(&mut engine, "forma-demo", &dir, true).unwrap();
        assert_eq!(code, EXIT_RUNTIME);
        assert!(text.contains("check: DRIFT"));
        assert!(text.contains("ssim_diagnostic:"));
    }

    #[test]
    fn missing_baseline_is_runtime_family() {
        let (mut engine, _scene) = demo_engine();
        let dir = std::env::temp_dir().join("forma-e8-capture-absent");
        let _ = std::fs::remove_dir_all(&dir);
        let outcome = run_baseline(&mut engine, "forma-demo", &dir, true);
        assert!(matches!(&outcome, Err(e) if e.code == EXIT_RUNTIME));
    }

    #[test]
    fn ssim_perfect_match_is_one() {
        let (mut engine, _scene) = demo_engine();
        let frame = render(&mut engine, "forma-demo").unwrap();
        let value = ssim(&frame.rgba, &frame.rgba, frame.width, frame.height);
        assert!((value - 1.0).abs() < 1e-9);
    }
}
