//! Raspberry Pi DRM/KMS + `evdev` hot-plug + `HMI_CJK_16` reference demo (`SPEC-V3-04-R5`).
//!
//! Uses `EmbeddedDisplayBackend::open_best_effort()` (DRM/KMS atomic -> legacy PAGE_FLIP -> fbdev)
//! and falls back to a memory-backed `FbdevSurface` when run without `/dev/dri/card0` or `/dev/fb0`.
#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use forma_design::{PackSpec, embedded_hmi_pack};
use forma_kernel::{FormaError, Rect, SceneItem};
use forma_platform::linux::fbdev::{
    EmbeddedDisplayBackend, FbPixelLayout, FbdevSurface, TouchAxisCalibration,
};
use forma_render_embedded::{DisplaySink, PixelFormat, StripConfig, StripRenderer};
use hmi_cjk_16::{BitmapFont, HMI_CJK_16};

const DEFAULT_FALLBACK_WIDTH: u32 = 320;
const DEFAULT_FALLBACK_HEIGHT: u32 = 240;
const DEFAULT_FALLBACK_STRIDE: usize = 320 * 4;
const CARD_BASE_WIDTH: f32 = 288.0;
const CARD_BASE_HEIGHT: f32 = 160.0;
const HMI_TITLE: &str = "FormaUI HMI";
const HMI_TEMP_LINE: &str = "温度: 24C";
const HMI_HUMIDITY_LINE: &str = "湿度: 52%";
const HMI_DEVICE_LINE: &str = "设备: OK";
const CSV_HEADER: &str =
    "frame_idx,vblank_seq,monotonic_ms,frame_dt_ms,evdev_attached,evdev_events";

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliArgs {
    frames: usize,
    csv_path: Option<PathBuf>,
    dump_ppm_path: Option<PathBuf>,
    target_hz: Option<u32>,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            frames: 1,
            csv_path: None,
            dump_ppm_path: None,
            target_hz: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameSample {
    frame_idx: usize,
    vblank_seq: u64,
    monotonic_ms: f64,
    frame_dt_ms: f64,
    evdev_attached: usize,
    evdev_events: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameStats {
    #[cfg_attr(not(test), allow(dead_code))]
    min_dt_ms: f64,
    p50_dt_ms: f64,
    p95_dt_ms: f64,
    max_dt_ms: f64,
    sustained_fps: f64,
    vblank_deltas: usize,
}

fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

fn parse_cli_args<I, S>(args: I) -> Result<CliArgs, FormaError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter();
    while let Some(flag_raw) = iter.next() {
        let flag = flag_raw.as_ref();
        match flag {
            "--frames" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| invalid_op("参数 --frames 缺少整数值"))?;
                let frames = raw
                    .as_ref()
                    .parse::<usize>()
                    .map_err(|_| invalid_op(format!("参数 --frames 整数无效: {}", raw.as_ref())))?;
                if frames == 0 {
                    return Err(invalid_op("参数 --frames 必须 >= 1"));
                }
                parsed.frames = frames;
            }
            "--csv" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| invalid_op("参数 --csv 缺少路径值"))?;
                parsed.csv_path = Some(PathBuf::from(raw.as_ref()));
            }
            "--dump-ppm" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| invalid_op("参数 --dump-ppm 缺少路径值"))?;
                parsed.dump_ppm_path = Some(PathBuf::from(raw.as_ref()));
            }
            "--target-hz" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| invalid_op("参数 --target-hz 缺少整数值"))?;
                let hz = raw.as_ref().parse::<u32>().map_err(|_| {
                    invalid_op(format!("参数 --target-hz 整数无效: {}", raw.as_ref()))
                })?;
                parsed.target_hz = Some(hz);
            }
            other => {
                return Err(invalid_op(format!("未知参数: {other}")));
            }
        }
    }
    Ok(parsed)
}

fn nearest_rank_percentile(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let n = sorted.len();
    let rank = pct.saturating_mul(n).div_ceil(100).max(1);
    sorted[(rank - 1).min(n - 1)]
}

fn compute_frame_stats(samples: &[FrameSample]) -> FrameStats {
    if samples.is_empty() {
        return FrameStats {
            min_dt_ms: 0.0,
            p50_dt_ms: 0.0,
            p95_dt_ms: 0.0,
            max_dt_ms: 0.0,
            sustained_fps: 0.0,
            vblank_deltas: 0,
        };
    }

    let vblank_deltas = samples
        .windows(2)
        .filter(|w| w[0].vblank_seq != w[1].vblank_seq)
        .count();

    // Exclude cold frame 0 when multi-frame steady-state samples are available.
    let steady = if samples.len() > 1 {
        &samples[1..]
    } else {
        samples
    };
    let mut dts: Vec<f64> = steady.iter().map(|s| s.frame_dt_ms).collect();
    dts.sort_by(f64::total_cmp);

    let min_dt_ms = dts[0];
    let max_dt_ms = dts[dts.len() - 1];
    let p50_dt_ms = nearest_rank_percentile(&dts, 50);
    let p95_dt_ms = nearest_rank_percentile(&dts, 95);
    let mean_dt_ms = dts.iter().sum::<f64>() / (dts.len() as f64);
    let sustained_fps = if mean_dt_ms > 0.0 {
        1000.0 / mean_dt_ms
    } else {
        0.0
    };

    FrameStats {
        min_dt_ms,
        p50_dt_ms,
        p95_dt_ms,
        max_dt_ms,
        sustained_fps,
        vblank_deltas,
    }
}

fn format_ppm_p6(width: u16, height: u16, rgba: &[u8]) -> Result<Vec<u8>, FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_op(format!(
            "PPM 导出尺寸必须大于零: {width}x{height}"
        )));
    }
    let pixel_count = usize::from(width) * usize::from(height);
    let expected_len = pixel_count * 4;
    if rgba.len() != expected_len {
        return Err(invalid_op(format!(
            "RGBA 缓冲长度不匹配: expected={expected_len}, actual={}",
            rgba.len()
        )));
    }
    let header = format!("P6\n{width} {height}\n255\n");
    let mut out = Vec::with_capacity(header.len() + pixel_count * 3);
    out.extend_from_slice(header.as_bytes());
    for px in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&[px[0], px[1], px[2]]);
    }
    Ok(out)
}

fn write_ppm_p6(path: &Path, width: u16, height: u16, rgba: &[u8]) -> Result<(), FormaError> {
    let bytes = format_ppm_p6(width, height, rgba)?;
    std::fs::write(path, bytes)
        .map_err(|err| invalid_op(format!("写入 PPM 失败 {}: {err}", path.display())))
}

fn format_telemetry_csv(samples: &[FrameSample]) -> String {
    let mut out = String::with_capacity(CSV_HEADER.len() + 1 + samples.len() * 48);
    let _ = writeln!(out, "{CSV_HEADER}");
    for s in samples {
        let _ = writeln!(
            out,
            "{},{},{:.3},{:.3},{},{}",
            s.frame_idx,
            s.vblank_seq,
            s.monotonic_ms,
            s.frame_dt_ms,
            s.evdev_attached,
            s.evdev_events
        );
    }
    out
}

// `forma-platform` does not re-export `forma_runtime::PlatformEvent`, so extract pointer coords
// from its derived `Debug` output without modifying crate dependencies or ownership boundaries.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_pointer_coords_debug(debug_repr: &str) -> Option<(f32, f32)> {
    let fields = debug_repr.strip_prefix("Pointer {")?.strip_suffix('}')?;
    let mut x = None;
    let mut y = None;
    for part in fields.split(',') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("x:") {
            let parsed = val.trim().parse::<f32>().ok()?;
            if parsed.is_finite() {
                x = Some(parsed);
            }
        } else if let Some(val) = trimmed.strip_prefix("y:") {
            let parsed = val.trim().parse::<f32>().ok()?;
            if parsed.is_finite() {
                y = Some(parsed);
            }
        }
    }
    Some((x?, y?))
}

struct DirectBackendSink<'a> {
    backend: &'a mut EmbeddedDisplayBackend,
}

impl DisplaySink for DirectBackendSink<'_> {
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError> {
        self.backend.present_rgba_strip(x, y, width, height, pixels)
    }
}

struct RgbaFrameSink {
    width: u16,
    rgba: Vec<u8>,
}

impl RgbaFrameSink {
    fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            rgba: vec![0u8; usize::from(width) * usize::from(height) * 4],
        }
    }
}

impl DisplaySink for RgbaFrameSink {
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError> {
        let dst_stride = usize::from(self.width) * 4;
        let src_stride = usize::from(width) * 4;
        for row in 0..usize::from(height) {
            let src_start = row * src_stride;
            let dst_start = (usize::from(y) + row) * dst_stride + usize::from(x) * 4;
            let len = src_stride
                .min(pixels.len().saturating_sub(src_start))
                .min(self.rgba.len().saturating_sub(dst_start));
            if len > 0 {
                self.rgba[dst_start..dst_start + len]
                    .copy_from_slice(&pixels[src_start..src_start + len]);
            }
        }
        Ok(())
    }
}

fn push_baked_text(items: &mut Vec<SceneItem>, x: f32, y: f32, text: &str, color: [u8; 4]) {
    let mut pen_x = x;
    for ch in text.chars() {
        let Some(g) = HMI_CJK_16.glyph(ch) else {
            pen_x += 8.0;
            continue;
        };
        let gx = pen_x + f32::from(g.x_offset);
        let gy = y + f32::from(g.y_offset);
        for row in 0..g.height {
            let mut col = 0u8;
            while col < g.width {
                let alpha = HMI_CJK_16.pixel_alpha(&g, col, row);
                if alpha == 0 {
                    col += 1;
                    continue;
                }
                let start = col;
                col += 1;
                while col < g.width && HMI_CJK_16.pixel_alpha(&g, col, row) == alpha {
                    col += 1;
                }
                let eff_a = ((u16::from(color[3]) * u16::from(alpha)) / 255) as u8;
                if eff_a == 0 {
                    continue;
                }
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x: gx + f32::from(start),
                        y: gy + f32::from(row),
                        width: f32::from(col - start),
                        height: 1.0,
                    },
                    rgba: [color[0], color[1], color[2], eff_a],
                    clip: None,
                });
            }
        }
        pen_x += f32::from(g.advance_x.max(1));
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_hmi_scene(width: u16, height: u16, pack: &PackSpec) -> Vec<SceneItem> {
    build_hmi_scene_frame(width, height, 0, pack)
}

fn build_hmi_scene_frame(
    width: u16,
    height: u16,
    frame_idx: usize,
    pack: &PackSpec,
) -> Vec<SceneItem> {
    let colors = pack.dark.colors;
    let spacing = pack.dark.spacing;
    let xs = f32::from(spacing.xs);
    let sm = f32::from(spacing.sm);
    let md = f32::from(spacing.md);
    let lg = f32::from(spacing.lg);
    let border_w = f32::from(pack.dark.border_width);

    let w = f32::from(width);
    let h = f32::from(height);
    let bar_h = (lg * 2.0).min(h);
    let avail_h = (h - bar_h).max(0.0);

    // Keep DLP `md` breathing room at 320x240 and center the 288x160 card on larger modes.
    let card_w = CARD_BASE_WIDTH.min(if w > md * 2.0 { w - md * 2.0 } else { w });
    let card_h = CARD_BASE_HEIGHT.min(if avail_h > md * 2.0 {
        avail_h - md * 2.0
    } else {
        avail_h
    });
    let card_x = ((w - card_w) * 0.5).max(0.0);
    let card_y = bar_h + ((avail_h - card_h) * 0.5).max(0.0);

    let header_x = if w >= lg * 2.0 { lg } else { 0.0 };
    let header_y = ((bar_h - 16.0) * 0.5).max(0.0);

    let text_x = card_x + lg.min(card_w * 0.1);
    let line_step = (card_h * 0.25).min(lg * 2.0);
    let line_y0 = card_y + (card_h - line_step * 2.0 - 16.0).max(0.0) * 0.5;

    let indicator_h = sm.min(card_h);
    let indicator_w = (lg + xs).min(card_w);
    let indicator_y = (card_y + card_h - sm - indicator_h)
        .clamp(card_y, card_y + (card_h - indicator_h).max(0.0));
    let max_offset = (card_w - indicator_w).max(0.0);
    let raw_offset = u8::try_from((frame_idx % 64) * 3).unwrap_or(0);
    let indicator_x = card_x + f32::from(raw_offset).min(max_offset);

    let mut items = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: w,
                height: bar_h,
            },
            rgba: colors.elevated,
            clip: None,
        },
        SceneItem::Rect {
            rect: Rect {
                x: card_x,
                y: card_y,
                width: card_w,
                height: card_h,
            },
            rgba: colors.border,
            clip: None,
        },
    ];
    if border_w > 0.0 && card_w > border_w * 2.0 && card_h > border_w * 2.0 {
        items.push(SceneItem::Rect {
            rect: Rect {
                x: card_x + border_w,
                y: card_y + border_w,
                width: card_w - border_w * 2.0,
                height: card_h - border_w * 2.0,
            },
            rgba: colors.surface,
            clip: None,
        });
    } else {
        items.push(SceneItem::Rect {
            rect: Rect {
                x: card_x,
                y: card_y,
                width: card_w,
                height: card_h,
            },
            rgba: colors.surface,
            clip: None,
        });
    }
    items.push(SceneItem::Rect {
        rect: Rect {
            x: indicator_x,
            y: indicator_y,
            width: indicator_w,
            height: indicator_h,
        },
        rgba: colors.accent,
        clip: None,
    });
    push_baked_text(&mut items, header_x, header_y, HMI_TITLE, colors.text);
    push_baked_text(&mut items, text_x, line_y0, HMI_TEMP_LINE, colors.accent);
    push_baked_text(
        &mut items,
        text_x,
        line_y0 + line_step,
        HMI_HUMIDITY_LINE,
        pack.dark_ext.success,
    );
    push_baked_text(
        &mut items,
        text_x,
        line_y0 + line_step * 2.0,
        HMI_DEVICE_LINE,
        colors.text,
    );
    items
}

fn render_hmi_frame_to_sink(
    width: u16,
    height: u16,
    frame_idx: usize,
    pack: &PackSpec,
    sink: &mut impl DisplaySink,
) -> Result<usize, FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_op(format!(
            "HMI 渲染尺寸必须大于零: {width}x{height}"
        )));
    }
    let strip_height = if height <= 240 { 10 } else { 16 }.min(height);
    let mut renderer = StripRenderer::new(StripConfig {
        width,
        height,
        strip_height,
        format: PixelFormat::Rgba8888,
    });
    let items = build_hmi_scene_frame(width, height, frame_idx, pack);
    let stats = renderer.render_items(&items, pack.dark.colors.background, None, sink)?;
    usize::try_from(stats.strips_rendered).map_err(|_| {
        invalid_op(format!(
            "条带数量超出 usize 范围: {}",
            stats.strips_rendered
        ))
    })
}

#[cfg_attr(not(test), allow(dead_code))]
fn render_hmi_frame(
    width: u16,
    height: u16,
    pack: &PackSpec,
) -> Result<(Vec<u8>, usize), FormaError> {
    render_hmi_frame_at(width, height, 0, pack)
}

fn render_hmi_frame_at(
    width: u16,
    height: u16,
    frame_idx: usize,
    pack: &PackSpec,
) -> Result<(Vec<u8>, usize), FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_op(format!(
            "HMI 渲染尺寸必须大于零: {width}x{height}"
        )));
    }
    let mut sink = RgbaFrameSink::new(width, height);
    let strips_rendered = render_hmi_frame_to_sink(width, height, frame_idx, pack, &mut sink)?;
    Ok((sink.rgba, strips_rendered))
}

fn main() -> Result<(), FormaError> {
    let args = parse_cli_args(std::env::args().skip(1))?;
    // Informational only: DRM/KMS paces frames on real VBlank without artificial sleeps.
    let _ = args.target_hz;

    let t0 = Instant::now();
    let mut backend = match EmbeddedDisplayBackend::open_best_effort() {
        Ok(b) => b,
        Err(_) => {
            let mem = FbdevSurface::from_memory(
                DEFAULT_FALLBACK_WIDTH,
                DEFAULT_FALLBACK_HEIGHT,
                DEFAULT_FALLBACK_STRIDE,
                FbPixelLayout::Xrgb8888,
            )?;
            EmbeddedDisplayBackend::Fbdev(mem)
        }
    };
    let (disp_w, disp_h) = backend.dimensions();
    let render_w = u16::try_from(disp_w)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| invalid_op(format!("显示宽度无效或超出 u16 范围: {disp_w}")))?;
    let render_h = u16::try_from(disp_h)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| invalid_op(format!("显示高度无效或超出 u16 范围: {disp_h}")))?;

    let default_cal = TouchAxisCalibration {
        min_x: 0,
        max_x: 4095,
        min_y: 0,
        max_y: 4095,
        screen_w: f32::from(render_w),
        screen_h: f32::from(render_h),
    };
    #[cfg(target_os = "linux")]
    let mut hotplug = forma_platform::linux::hotplug::EvdevHotplugManager::new_linux(
        "/dev/input",
        default_cal,
        forma_platform::linux::hotplug::DEFAULT_RESCAN_INTERVAL_MS,
    );
    #[cfg(not(target_os = "linux"))]
    let _ = default_cal;

    let pack = embedded_hmi_pack();
    let mut samples = Vec::with_capacity(args.frames);
    let mut evdev_events_total = 0usize;
    let mut evdev_min_attached: Option<usize> = None;
    let mut evdev_max_attached = 0usize;
    let mut last_evdev_attached = 0usize;
    let mut first_pointer: Option<(f32, f32)> = None;
    let mut last_pointer: Option<(f32, f32)> = None;
    let mut last_strips_rendered = 0usize;
    let mut cold_first_frame_ms = 0.0_f64;
    let mut prev_frame_done: Option<Instant> = None;

    for frame_idx in 0..args.frames {
        let frame_start = Instant::now();
        let (strips_rendered, seq) = if frame_idx == 0
            && let Some(ppm_path) = args.dump_ppm_path.as_deref()
        {
            let (rgba, strips) = render_hmi_frame_at(render_w, render_h, frame_idx, &pack)?;
            write_ppm_p6(ppm_path, render_w, render_h, &rgba)?;
            let seq = backend.present_rgba(disp_w, disp_h, &rgba)?;
            (strips, seq)
        } else {
            let mut sink = DirectBackendSink {
                backend: &mut backend,
            };
            let strips = render_hmi_frame_to_sink(render_w, render_h, frame_idx, &pack, &mut sink)?;
            let seq = backend.flush_frame()?;
            (strips, seq)
        };
        last_strips_rendered = strips_rendered;
        let frame_done = Instant::now();

        let elapsed = t0.elapsed();
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        let monotonic_ms = elapsed.as_secs_f64() * 1000.0;

        #[cfg(target_os = "linux")]
        let (evdev_attached, evdev_events) = {
            let events = hotplug.poll_events(elapsed_ms);
            for ev in &events {
                let dbg = format!("{ev:?}");
                if let Some(coords) = parse_pointer_coords_debug(&dbg) {
                    if first_pointer.is_none() {
                        first_pointer = Some(coords);
                    }
                    last_pointer = Some(coords);
                }
            }
            (hotplug.attached_count(), events.len())
        };
        #[cfg(not(target_os = "linux"))]
        let (evdev_attached, evdev_events) = {
            let _ = (elapsed_ms, &mut first_pointer, &mut last_pointer);
            (0usize, 0usize)
        };

        evdev_events_total = evdev_events_total.saturating_add(evdev_events);
        evdev_min_attached =
            Some(evdev_min_attached.map_or(evdev_attached, |prev| prev.min(evdev_attached)));
        evdev_max_attached = evdev_max_attached.max(evdev_attached);
        last_evdev_attached = evdev_attached;

        if frame_idx == 0 {
            cold_first_frame_ms = monotonic_ms;
        }
        let frame_dt_ms = match prev_frame_done {
            None => (frame_done - frame_start).as_secs_f64() * 1000.0,
            Some(prev) => (frame_done - prev).as_secs_f64() * 1000.0,
        };
        prev_frame_done = Some(frame_done);

        samples.push(FrameSample {
            frame_idx,
            vblank_seq: seq,
            monotonic_ms,
            frame_dt_ms,
            evdev_attached,
            evdev_events,
        });
    }

    if let Some(csv_path) = args.csv_path.as_deref() {
        let csv = format_telemetry_csv(&samples);
        std::fs::write(csv_path, csv)
            .map_err(|err| invalid_op(format!("写入 CSV 失败 {}: {err}", csv_path.display())))?;
    }

    let mut summary = format!(
        "forma-embedded-rpi: mode={:?} dims={}x{} font_flash={}B strips={} evdev={} host_first_frame={:.2}ms",
        backend.active_mode(),
        disp_w,
        disp_h,
        HMI_CJK_16.flash_bytes(),
        last_strips_rendered,
        last_evdev_attached,
        cold_first_frame_ms,
    );
    if args.frames > 1 {
        let stats = compute_frame_stats(&samples);
        let min_attached = evdev_min_attached.unwrap_or(0);
        let _ = write!(
            summary,
            " frames={} sustained_fps={:.2} p50_ms={:.2} p95_ms={:.2} max_ms={:.2} vblank_deltas={} evdev_events={} evdev_range={}-{}",
            args.frames,
            stats.sustained_fps,
            stats.p50_dt_ms,
            stats.p95_dt_ms,
            stats.max_dt_ms,
            stats.vblank_deltas,
            evdev_events_total,
            min_attached,
            evdev_max_attached,
        );
    }
    println!("{summary}");
    if let (Some(first), Some(last)) = (first_pointer, last_pointer) {
        println!(
            "evdev_pointer: first=({:.1},{:.1}) last=({:.1},{:.1})",
            first.0, first.1, last.0, last.1
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn count_foreground_pixels(rgba: &[u8], background: [u8; 4]) -> usize {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != background)
            .count()
    }

    #[test]
    fn baked_font_covers_bei_and_all_hmi_labels() {
        assert!(
            HMI_CJK_16.glyph('备').is_some(),
            "HMI_CJK_16 must contain '备' (U+5907)"
        );
        for label in [HMI_TITLE, HMI_TEMP_LINE, HMI_HUMIDITY_LINE, HMI_DEVICE_LINE] {
            for ch in label.chars().filter(|c| *c != ' ') {
                assert!(
                    HMI_CJK_16.glyph(ch).is_some(),
                    "missing glyph '{ch}' (U+{:04X}) in label \"{label}\"",
                    u32::from(ch)
                );
            }
        }
    }

    #[test]
    fn render_hmi_frame_320x240_produces_exact_rgba_and_foreground_pixels() {
        let pack = embedded_hmi_pack();
        let (rgba, strips) = render_hmi_frame(320, 240, &pack).unwrap();
        assert_eq!(rgba.len(), 320 * 240 * 4);
        assert_eq!(strips, 24);
        assert!(count_foreground_pixels(&rgba, pack.dark.colors.background) > 0);
    }

    #[test]
    fn render_hmi_frame_1024x768_produces_exact_rgba_and_foreground_pixels() {
        let pack = embedded_hmi_pack();
        let (rgba, strips) = render_hmi_frame(1024, 768, &pack).unwrap();
        assert_eq!(rgba.len(), 1024 * 768 * 4);
        assert_eq!(strips, 48);
        assert!(count_foreground_pixels(&rgba, pack.dark.colors.background) > 0);
    }

    #[test]
    fn direct_backend_sink_matches_rgba_frame_sink_pixel_for_pixel() {
        let pack = embedded_hmi_pack();
        for frame_idx in [0, 3] {
            let (rgba, rgba_strips) = render_hmi_frame_at(320, 240, frame_idx, &pack).unwrap();
            let mut expected_xrgb = Vec::with_capacity(rgba.len());
            for px in rgba.as_chunks::<4>().0 {
                expected_xrgb.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
            }

            let fb = FbdevSurface::from_memory(320, 240, 320 * 4, FbPixelLayout::Xrgb8888).unwrap();
            let mut backend = EmbeddedDisplayBackend::Fbdev(fb);
            let mut sink = DirectBackendSink {
                backend: &mut backend,
            };
            let direct_strips =
                render_hmi_frame_to_sink(320, 240, frame_idx, &pack, &mut sink).unwrap();
            assert_eq!(backend.flush_frame().unwrap(), 0);
            assert_eq!(direct_strips, rgba_strips);

            let EmbeddedDisplayBackend::Fbdev(fb) = backend else {
                panic!("expected Fbdev backend");
            };
            let mem = fb.memory().unwrap();
            assert_eq!(mem, expected_xrgb.as_slice());

            // Top-left status bar uses `elevated`; bottom-left corner uses `background` in XRGB8888.
            let elev = pack.dark.colors.elevated;
            assert_eq!(&mem[0..4], &[elev[2], elev[1], elev[0], 0xFF]);
            let bg = pack.dark.colors.background;
            let bottom_left = 239 * 320 * 4;
            assert_eq!(
                &mem[bottom_left..bottom_left + 4],
                &[bg[2], bg[1], bg[0], 0xFF]
            );
        }
    }

    #[test]
    fn render_hmi_frame_rejects_zero_dimensions() {
        let pack = embedded_hmi_pack();
        assert!(matches!(
            render_hmi_frame(0, 240, &pack),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            render_hmi_frame(320, 0, &pack),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn compute_frame_stats_computes_percentiles_fps_and_vblank_deltas() {
        let samples = vec![
            FrameSample {
                frame_idx: 0,
                vblank_seq: 100,
                monotonic_ms: 50.0,
                frame_dt_ms: 50.0, // Cold frame excluded from steady-state stats.
                evdev_attached: 1,
                evdev_events: 0,
            },
            FrameSample {
                frame_idx: 1,
                vblank_seq: 101,
                monotonic_ms: 60.0,
                frame_dt_ms: 10.0,
                evdev_attached: 1,
                evdev_events: 1,
            },
            FrameSample {
                frame_idx: 2,
                vblank_seq: 101,
                monotonic_ms: 75.0,
                frame_dt_ms: 15.0,
                evdev_attached: 1,
                evdev_events: 0,
            },
            FrameSample {
                frame_idx: 3,
                vblank_seq: 103,
                monotonic_ms: 95.0,
                frame_dt_ms: 20.0,
                evdev_attached: 2,
                evdev_events: 2,
            },
            FrameSample {
                frame_idx: 4,
                vblank_seq: 104,
                monotonic_ms: 130.0,
                frame_dt_ms: 35.0,
                evdev_attached: 2,
                evdev_events: 0,
            },
        ];
        let stats = compute_frame_stats(&samples);
        assert_eq!(stats.min_dt_ms, 10.0);
        assert_eq!(stats.p50_dt_ms, 15.0);
        assert_eq!(stats.p95_dt_ms, 35.0);
        assert_eq!(stats.max_dt_ms, 35.0);
        assert!((stats.sustained_fps - 50.0).abs() < 1e-9);
        assert_eq!(stats.vblank_deltas, 3);

        let single = compute_frame_stats(&samples[..1]);
        assert_eq!(single.min_dt_ms, 50.0);
        assert_eq!(single.p50_dt_ms, 50.0);
        assert_eq!(single.p95_dt_ms, 50.0);
        assert_eq!(single.max_dt_ms, 50.0);
        assert!((single.sustained_fps - 20.0).abs() < 1e-9);
        assert_eq!(single.vblank_deltas, 0);
    }

    #[test]
    fn render_hmi_frame_at_animates_consecutive_frames() {
        let pack = embedded_hmi_pack();
        assert_eq!(
            build_hmi_scene(320, 240, &pack),
            build_hmi_scene_frame(320, 240, 0, &pack)
        );
        let f0 = render_hmi_frame_at(320, 240, 0, &pack).unwrap();
        let f1 = render_hmi_frame_at(320, 240, 1, &pack).unwrap();
        assert_eq!(f0.1, 24);
        assert_eq!(f1.1, 24);
        assert_ne!(f0.0, f1.0);
        assert_eq!(f0, render_hmi_frame(320, 240, &pack).unwrap());
    }

    #[test]
    fn format_ppm_p6_writes_exact_header_and_rgb_payload() {
        let rgba = [
            10, 20, 30, 255, // (0, 0)
            40, 50, 60, 128, // (1, 0)
        ];
        let ppm = format_ppm_p6(2, 1, &rgba).unwrap();
        let expected = b"P6\n2 1\n255\n\x0a\x14\x1e\x28\x32\x3c";
        assert_eq!(ppm.as_slice(), expected);
        assert!(matches!(
            format_ppm_p6(2, 1, &rgba[..4]),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn parse_cli_args_accepts_valid_and_rejects_zero_frames_or_unknown() {
        let defaults = parse_cli_args(Vec::<&str>::new()).unwrap();
        assert_eq!(defaults, CliArgs::default());

        let valid = parse_cli_args([
            "--frames",
            "120",
            "--csv",
            "out/rpi.csv",
            "--dump-ppm",
            "out/frame0.ppm",
            "--target-hz",
            "60",
        ])
        .unwrap();
        assert_eq!(
            valid,
            CliArgs {
                frames: 120,
                csv_path: Some(PathBuf::from("out/rpi.csv")),
                dump_ppm_path: Some(PathBuf::from("out/frame0.ppm")),
                target_hz: Some(60),
            }
        );

        assert!(matches!(
            parse_cli_args(["--frames", "0"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--frames", "abc"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--frames"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--unknown"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--target-hz", "-1"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--csv"]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_cli_args(["--dump-ppm"]),
            Err(FormaError::InvalidOperation { .. })
        ));

        assert_eq!(
            parse_pointer_coords_debug(
                "Pointer { id: 0, kind: Down, button: 0, x: 400.5, y: 240.0, scale: 1.0 }"
            ),
            Some((400.5, 240.0))
        );
        assert_eq!(
            parse_pointer_coords_debug("Wheel { dx: 0.0, dy: 3.0 }"),
            None
        );
    }
}
