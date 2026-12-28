//! RP2350 / ESP32-S3 `no_std` OLED (`128x64` Mono1bpp) reference demo (`SPEC-V3-04-R5`).
//!
//! Replaces the 1.74 MiB Noto Sans SC OTF with the baked `7,980 B` 1bpp `HMI_CJK_16` subset
//! and streams 8-row strips (`<= 128 B` encoded strip buffer) through `StripRenderer`.
#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec::Vec;

use forma_kernel::{FormaError, Rect, SceneItem};
use forma_render_embedded::{
    FramebufferSink, PixelFormat, StripConfig, StripRenderStats, StripRenderer,
};
use hmi_cjk_16::{BitmapFont, HMI_CJK_16};

const WIDTH: u16 = 128;
const HEIGHT: u16 = 64;
const STRIP_HEIGHT: u16 = 8;

fn push_mono_text(items: &mut Vec<SceneItem>, x: f32, y: f32, text: &str) {
    let mut pen_x = x;
    for ch in text.chars() {
        let Some(g) = HMI_CJK_16.glyph(ch) else {
            pen_x += 6.0;
            continue;
        };
        let gx = pen_x + f32::from(g.x_offset);
        let gy = y + f32::from(g.y_offset);
        for row in 0..g.height {
            let mut col = 0u8;
            while col < g.width {
                if HMI_CJK_16.pixel_alpha(&g, col, row) > 0 {
                    let start = col;
                    col += 1;
                    while col < g.width && HMI_CJK_16.pixel_alpha(&g, col, row) > 0 {
                        col += 1;
                    }
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x: gx + f32::from(start),
                            y: gy + f32::from(row),
                            width: f32::from(col - start),
                            height: 1.0,
                        },
                        rgba: [255, 255, 255, 255],
                        clip: None,
                    });
                } else {
                    col += 1;
                }
            }
        }
        pen_x += f32::from(g.advance_x.max(1));
    }
}

/// Renders one `128x64` Mono1bpp OLED frame and returns `(strip_bytes, stats)`.
pub fn render_oled_frame() -> Result<(usize, StripRenderStats), FormaError> {
    let mut renderer = StripRenderer::new(StripConfig {
        width: WIDTH,
        height: HEIGHT,
        strip_height: STRIP_HEIGHT,
        format: PixelFormat::Mono1Bpp,
    });
    let mut sink = FramebufferSink::new(WIDTH, HEIGHT, PixelFormat::Mono1Bpp);
    let mut items = Vec::new();
    items.push(SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: f32::from(WIDTH),
            height: 2.0,
        },
        rgba: [255, 255, 255, 255],
        clip: None,
    });
    push_mono_text(&mut items, 4.0, 12.0, "温度24C");
    push_mono_text(&mut items, 4.0, 36.0, "湿度52%");
    let stats = renderer.render_items(&items, [0, 0, 0, 255], None, &mut sink)?;
    Ok((renderer.strip_buffer_bytes(), stats))
}

#[cfg(not(target_os = "none"))]
fn main() -> Result<(), FormaError> {
    let (strip_bytes, stats) = render_oled_frame()?;
    println!(
        "forma-embedded-mcu (host simulation): strip={}B font_flash={}B strips={} flushed={}B",
        strip_bytes,
        HMI_CJK_16.flash_bytes(),
        stats.strips_rendered,
        stats.bytes_flushed,
    );
    Ok(())
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
