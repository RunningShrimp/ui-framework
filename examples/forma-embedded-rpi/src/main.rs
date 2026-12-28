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

const WIDTH: u16 = 320;
const HEIGHT: u16 = 240;
const STRIP_HEIGHT: u16 = 10;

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

fn build_hmi_scene() -> Vec<SceneItem> {
    let mut items = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: f32::from(WIDTH),
                height: 40.0,
            },
            rgba: [24, 34, 52, 255],
            clip: None,
        },
        SceneItem::Rect {
            rect: Rect {
                x: 16.0,
                y: 56.0,
                width: 288.0,
                height: 160.0,
            },
            rgba: [28, 38, 56, 255],
            clip: None,
        },
    ];
    push_baked_text(&mut items, 20.0, 12.0, "FormaUI HMI", [235, 242, 255, 255]);
    push_baked_text(&mut items, 32.0, 88.0, "温度: 24C", [120, 210, 255, 255]);
    push_baked_text(&mut items, 32.0, 128.0, "湿度: 52%", [140, 240, 190, 255]);
    push_baked_text(&mut items, 32.0, 168.0, "设备: OK", [240, 245, 255, 255]);
    items
}

fn main() -> Result<(), FormaError> {
    let start = Instant::now();
    let mut renderer = StripRenderer::new(StripConfig {
        width: WIDTH,
        height: HEIGHT,
        strip_height: STRIP_HEIGHT,
        format: PixelFormat::Rgba8888,
    });
    let mut sink = RgbaFrameSink::new(WIDTH, HEIGHT);
    let items = build_hmi_scene();
    let stats = renderer.render_items(&items, [12, 16, 24, 255], None, &mut sink)?;

    let mut backend = match EmbeddedDisplayBackend::open_best_effort() {
        Ok(b) => b,
        Err(_) => {
            let mem = FbdevSurface::from_memory(
                u32::from(WIDTH),
                u32::from(HEIGHT),
                usize::from(WIDTH) * 4,
                FbPixelLayout::Xrgb8888,
            )?;
            EmbeddedDisplayBackend::Fbdev(mem)
        }
    };
    let _seq = backend.present_rgba(u32::from(WIDTH), u32::from(HEIGHT), &sink.rgba)?;

    #[cfg(target_os = "linux")]
    let evdev_attached = {
        let mut hotplug = forma_platform::linux::hotplug::EvdevHotplugManager::new_linux(
            "/dev/input",
            TouchAxisCalibration {
                min_x: 0,
                max_x: 4095,
                min_y: 0,
                max_y: 4095,
                screen_w: f32::from(WIDTH),
                screen_h: f32::from(HEIGHT),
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
            screen_w: f32::from(WIDTH),
            screen_h: f32::from(HEIGHT),
        };
        0usize
    };

    println!(
        "forma-embedded-rpi: mode={:?} font_flash={}B strips={} evdev={} host_first_frame={:.2}ms",
        backend.active_mode(),
        HMI_CJK_16.flash_bytes(),
        stats.strips_rendered,
        evdev_attached,
        start.elapsed().as_secs_f64() * 1000.0,
    );
    Ok(())
}
