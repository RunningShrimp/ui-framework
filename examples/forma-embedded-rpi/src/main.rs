//! Raspberry Pi DRM/KMS + `evdev` hot-plug + `HMI_CJK_16` reference demo (`SPEC-V3-04-R5`).
//!
//! Uses `EmbeddedDisplayBackend::open_best_effort()` (DRM/KMS atomic -> legacy PAGE_FLIP -> fbdev)
//! and falls back to a memory-backed `FbdevSurface` when run without `/dev/dri/card0` or `/dev/fb0`.
#![forbid(unsafe_code)]

use std::time::Instant;

use forma_kernel::{FormaError, Rect, SceneItem};
use forma_platform::linux::fbdev::{
    EmbeddedDisplayBackend, FbPixelLayout, FbdevSurface, TouchAxisCalibration,
};
use forma_render_embedded::{DisplaySink, PixelFormat, StripConfig, StripRenderer};
use hmi_cjk_16::{BitmapFont, HMI_CJK_16};

const DEFAULT_FALLBACK_WIDTH: u32 = 320;
const DEFAULT_FALLBACK_HEIGHT: u32 = 240;
const DEFAULT_FALLBACK_STRIDE: usize = 320 * 4;
const CLEAR_RGBA: [u8; 4] = [12, 16, 24, 255];
const STATUS_BAR_HEIGHT: f32 = 40.0;
const CARD_BASE_WIDTH: f32 = 288.0;
const CARD_BASE_HEIGHT: f32 = 160.0;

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

fn build_hmi_scene(width: u16, height: u16) -> Vec<SceneItem> {
    let w = f32::from(width);
    let h = f32::from(height);
    let bar_h = STATUS_BAR_HEIGHT.min(h);
    let avail_h = (h - bar_h).max(0.0);

    // Preserve 16px side breathing room at 320x240 and center the base 288x160 card on larger modes.
    let card_w = CARD_BASE_WIDTH.min(if w > 32.0 { w - 32.0 } else { w });
    let card_h = CARD_BASE_HEIGHT.min(if avail_h > 32.0 {
        avail_h - 32.0
    } else {
        avail_h
    });
    let card_x = ((w - card_w) * 0.5).max(0.0);
    let card_y = bar_h + ((avail_h - card_h) * 0.5).max(0.0);

    let header_x = if w >= 40.0 { 20.0 } else { 0.0 };
    let header_y = ((bar_h - 16.0) * 0.5).max(0.0);

    let text_x = card_x + 16.0_f32.min(card_w * 0.1);
    let line_step = (card_h * 0.25).min(40.0);
    let line_y0 = card_y + (card_h - line_step * 2.0 - 16.0).max(0.0) * 0.5;

    let mut items = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: w,
                height: bar_h,
            },
            rgba: [24, 34, 52, 255],
            clip: None,
        },
        SceneItem::Rect {
            rect: Rect {
                x: card_x,
                y: card_y,
                width: card_w,
                height: card_h,
            },
            rgba: [28, 38, 56, 255],
            clip: None,
        },
    ];
    push_baked_text(
        &mut items,
        header_x,
        header_y,
        "FormaUI HMI",
        [235, 242, 255, 255],
    );
    push_baked_text(
        &mut items,
        text_x,
        line_y0,
        "温度: 24C",
        [120, 210, 255, 255],
    );
    push_baked_text(
        &mut items,
        text_x,
        line_y0 + line_step,
        "湿度: 52%",
        [140, 240, 190, 255],
    );
    push_baked_text(
        &mut items,
        text_x,
        line_y0 + line_step * 2.0,
        "设备: OK",
        [240, 245, 255, 255],
    );
    items
}

fn render_hmi_frame(width: u16, height: u16) -> Result<(Vec<u8>, usize), FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("HMI 渲染尺寸必须大于零: {width}x{height}"),
        });
    }
    let strip_height = if height <= 240 { 10 } else { 16 }.min(height);
    let mut renderer = StripRenderer::new(StripConfig {
        width,
        height,
        strip_height,
        format: PixelFormat::Rgba8888,
    });
    let mut sink = RgbaFrameSink::new(width, height);
    let items = build_hmi_scene(width, height);
    let stats = renderer.render_items(&items, CLEAR_RGBA, None, &mut sink)?;
    let strips_rendered =
        usize::try_from(stats.strips_rendered).map_err(|_| FormaError::InvalidOperation {
            reason: format!("条带数量超出 usize 范围: {}", stats.strips_rendered),
        })?;
    Ok((sink.rgba, strips_rendered))
}

fn main() -> Result<(), FormaError> {
    let start = Instant::now();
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
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("显示宽度无效或超出 u16 范围: {disp_w}"),
        })?;
    let render_h = u16::try_from(disp_h)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("显示高度无效或超出 u16 范围: {disp_h}"),
        })?;

    let (rgba, strips_rendered) = render_hmi_frame(render_w, render_h)?;
    let _seq = backend.present_rgba(disp_w, disp_h, &rgba)?;

    #[cfg(target_os = "linux")]
    let evdev_attached = {
        let mut hotplug = forma_platform::linux::hotplug::EvdevHotplugManager::new_linux(
            "/dev/input",
            TouchAxisCalibration {
                min_x: 0,
                max_x: 4095,
                min_y: 0,
                max_y: 4095,
                screen_w: f32::from(render_w),
                screen_h: f32::from(render_h),
            },
            forma_platform::linux::hotplug::DEFAULT_RESCAN_INTERVAL_MS,
        );
        let _ = hotplug.poll_events(0);
        hotplug.attached_count()
    };
    #[cfg(not(target_os = "linux"))]
    let evdev_attached = {
        let _ = TouchAxisCalibration {
            min_x: 0,
            max_x: 4095,
            min_y: 0,
            max_y: 4095,
            screen_w: f32::from(render_w),
            screen_h: f32::from(render_h),
        };
        0usize
    };

    println!(
        "forma-embedded-rpi: mode={:?} dims={}x{} font_flash={}B strips={} evdev={} host_first_frame={:.2}ms",
        backend.active_mode(),
        disp_w,
        disp_h,
        HMI_CJK_16.flash_bytes(),
        strips_rendered,
        evdev_attached,
        start.elapsed().as_secs_f64() * 1000.0,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn count_foreground_pixels(rgba: &[u8]) -> usize {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != CLEAR_RGBA)
            .count()
    }

    #[test]
    fn render_hmi_frame_320x240_produces_exact_rgba_and_foreground_pixels() {
        let (rgba, strips) = render_hmi_frame(320, 240).unwrap();
        assert_eq!(rgba.len(), 320 * 240 * 4);
        assert_eq!(strips, 24);
        assert!(count_foreground_pixels(&rgba) > 0);
    }

    #[test]
    fn render_hmi_frame_1024x768_produces_exact_rgba_and_foreground_pixels() {
        let (rgba, strips) = render_hmi_frame(1024, 768).unwrap();
        assert_eq!(rgba.len(), 1024 * 768 * 4);
        assert_eq!(strips, 48);
        assert!(count_foreground_pixels(&rgba) > 0);
    }

    #[test]
    fn render_hmi_frame_rejects_zero_dimensions() {
        assert!(matches!(
            render_hmi_frame(0, 240),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            render_hmi_frame(320, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
