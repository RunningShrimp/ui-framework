#![allow(clippy::unwrap_used, clippy::expect_used)]

use alloc::vec;
use alloc::vec::Vec;

use forma_kernel::{
    Affine2D, ImageBuffer, ImageFit, Paint, Path, RecordedSceneFrame, Rect, RoundedClip, SceneItem,
    Stroke,
};

use super::font::{BitmapTextStyle, FONT_5X7, measure_bitmap_text, push_bitmap_text};
use super::pixel::{bytes_per_row, decode_to_rgba, encode_row, pack_rgb565, unpack_rgb565};
use super::*;

fn px_at(rgba: &[u8], width: u16, x: u16, y: u16) -> [u8; 4] {
    let i = (usize::from(y) * usize::from(width) + usize::from(x)) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn strip_buffer_sizes_match_exact_memory_budgets() {
    let r320 = StripRenderer::new(StripConfig {
        width: 320,
        height: 240,
        strip_height: 8,
        format: PixelFormat::Rgb565Be,
    });
    assert_eq!(r320.strip_buffer_bytes(), 5_120);

    let r128 = StripRenderer::new(StripConfig {
        width: 128,
        height: 64,
        strip_height: 8,
        format: PixelFormat::Mono1Bpp,
    });
    assert_eq!(r128.strip_buffer_bytes(), 128);

    let r800 = StripRenderer::new(StripConfig {
        width: 800,
        height: 480,
        strip_height: 8,
        format: PixelFormat::Rgb565Le,
    });
    assert_eq!(r800.strip_buffer_bytes(), 12_800);
}

#[test]
fn dirty_rect_skips_untouched_strips_and_flushes_under_25_percent() {
    let mut renderer = StripRenderer::new(StripConfig {
        width: 160,
        height: 128,
        strip_height: 8,
        format: PixelFormat::Rgb565Le,
    });
    let mut sink = FramebufferSink::new(160, 128, PixelFormat::Rgb565Le);
    let frame = RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 160.0,
                    height: 128.0,
                },
                rgba: [16, 20, 28, 255],
                clip: None,
            },
            SceneItem::Rect {
                rect: Rect {
                    x: 40.0,
                    y: 24.0,
                    width: 40.0,
                    height: 24.0,
                },
                rgba: [255, 64, 0, 255],
                clip: None,
            },
        ],
    };

    let full_bytes = 160 * 128 * 2;
    let stats = renderer
        .render_frame(
            &frame,
            Some(Rect {
                x: 40.0,
                y: 24.0,
                width: 40.0,
                height: 24.0,
            }),
            &mut sink,
        )
        .unwrap();
    assert_eq!(stats.strips_rendered, 3);
    assert_eq!(stats.strips_skipped, 13);
    assert!(
        stats.bytes_flushed * 4 < full_bytes,
        "flushed={} full={}",
        stats.bytes_flushed,
        full_bytes
    );

    let rgba = sink.decode_rgba();
    assert_eq!(px_at(&rgba, 160, 50, 30)[0], 255);
    // Outside dirty rect stays zeroed in sink.
    assert_eq!(px_at(&rgba, 160, 4, 4), [0, 0, 0, 255]);
}

#[test]
fn all_six_pixel_formats_pack_unpack_and_dither() {
    let mut row = vec![0u8; 16 * 4];
    for x in 0..16u8 {
        let off = usize::from(x) * 4;
        row[off..off + 4].copy_from_slice(&[x * 16, x * 16, x * 16, 255]);
    }
    for fmt in [
        PixelFormat::Rgb565Le,
        PixelFormat::Rgb565Be,
        PixelFormat::Mono1Bpp,
        PixelFormat::Mono1BppDither,
        PixelFormat::Gray4,
        PixelFormat::Rgba8888,
    ] {
        let stride = bytes_per_row(16, fmt);
        let mut packed = vec![0u8; stride];
        let written = encode_row(&row, 0, 16, 0, fmt, &mut packed);
        assert_eq!(written, stride);
        let mut decoded = vec![0u8; 16 * 4];
        decode_to_rgba(&packed, 16, 1, fmt, &mut decoded);
        // Darkest pixel stays dark, brightest pixel stays bright across all formats.
        assert!(decoded[0] <= 16, "{fmt:?} dark={}", decoded[0]);
        assert!(decoded[15 * 4] >= 224, "{fmt:?} bright={}", decoded[15 * 4]);
    }

    // RGB565 exact pack/unpack round-trip sanity.
    let p = pack_rgb565(255, 0, 0);
    assert_eq!(unpack_rgb565(p), [255, 0, 0]);
    assert_eq!(p, 0xF800);

    // Bayer dithering on mid-gray 4x4 block produces mixed 0 and 255 pixels.
    let mid_row = [128u8, 128, 128, 255].repeat(8);
    let mut dither_buf = vec![0u8; bytes_per_row(8, PixelFormat::Mono1BppDither) * 4];
    for y in 0..4u16 {
        let off = usize::from(y);
        encode_row(
            &mid_row,
            0,
            8,
            y,
            PixelFormat::Mono1BppDither,
            &mut dither_buf[off..off + 1],
        );
    }
    let mut out = vec![0u8; 8 * 4 * 4];
    decode_to_rgba(&dither_buf, 8, 4, PixelFormat::Mono1BppDither, &mut out);
    let lit = out
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] == 255)
        .count();
    assert!(lit > 4 && lit < 28, "expected dither mix, got lit={lit}");
}

#[test]
fn rounded_rect_aa_gradient_border_and_shadow_render() {
    let mut renderer = StripRenderer::new(StripConfig {
        width: 96,
        height: 64,
        strip_height: 8,
        format: PixelFormat::Rgba8888,
    });
    let mut sink = FramebufferSink::new(96, 64, PixelFormat::Rgba8888);
    let frame = RecordedSceneFrame {
        frame_index: 0,
        items: vec![
            SceneItem::BoxShadow {
                rect: Rect {
                    x: 12.0,
                    y: 12.0,
                    width: 64.0,
                    height: 36.0,
                },
                radii: [10.0; 4],
                color: [0, 0, 0, 180],
                blur: 8.0,
                spread: 0.0,
                offset: (3.0, 3.0),
                clip: None,
            },
            SceneItem::RoundedRect {
                rect: Rect {
                    x: 12.0,
                    y: 12.0,
                    width: 64.0,
                    height: 36.0,
                },
                radii: [10.0; 4],
                fill: Paint::LinearGradient {
                    start: (12.0, 12.0),
                    end: (76.0, 12.0),
                    stops: vec![(0.0, [255, 40, 40, 255]), (1.0, [40, 80, 255, 255])],
                },
                border: Some(Stroke {
                    width: 2.0,
                    color: [255, 255, 255, 255],
                }),
                clip: None,
            },
        ],
    };
    renderer
        .render_items(&frame.items, [20, 20, 24, 255], None, &mut sink)
        .unwrap();
    let rgba = sink.decode_rgba();

    // Outside corner remains background.
    assert_eq!(px_at(&rgba, 96, 12, 12), [20, 20, 24, 255]);
    // Gradient left is red-dominant, right is blue-dominant.
    let left = px_at(&rgba, 96, 20, 30);
    let right = px_at(&rgba, 96, 68, 30);
    assert!(left[0] > left[2] + 80, "left={left:?}");
    assert!(right[2] > right[0] + 80, "right={right:?}");
    // Top border is bright white.
    assert!(px_at(&rgba, 96, 44, 12)[1] > 200);
    // Drop shadow darkens below the card relative to plain bg.
    let shadow = px_at(&rgba, 96, 44, 51);
    assert!(shadow[0] < 20, "shadow={shadow:?}");
}

#[test]
fn path_polygon_and_layer_transform_and_image_render() {
    let mut renderer = StripRenderer::new(StripConfig {
        width: 80,
        height: 48,
        strip_height: 8,
        format: PixelFormat::Rgba8888,
    });
    let mut sink = FramebufferSink::new(80, 48, PixelFormat::Rgba8888);

    let mut tri = Path::new();
    tri.move_to(20.0, 6.0);
    tri.line_to(36.0, 38.0);
    tri.line_to(4.0, 38.0);
    tri.close();

    let img = ImageBuffer::new(
        2,
        2,
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ],
    );

    let items = vec![
        SceneItem::Path {
            path: tri,
            rgba: [0, 220, 120, 255],
            clip: None,
        },
        SceneItem::PushLayer {
            clip: Some(RoundedClip {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 20.0,
                    height: 20.0,
                },
                radii: [0.0; 4],
            }),
            opacity: 1.0,
            transform: Affine2D([1.0, 0.0, 0.0, 1.0, 44.0, 8.0]),
        },
        SceneItem::Image {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            image: img,
            fit: ImageFit::Fill,
            radii: [0.0; 4],
            clip: None,
        },
        SceneItem::PopLayer,
    ];
    renderer
        .render_items(&items, [0, 0, 0, 255], None, &mut sink)
        .unwrap();
    let rgba = sink.decode_rgba();

    // Triangle interior is green, top corner exterior is black.
    assert_eq!(px_at(&rgba, 80, 20, 28), [0, 220, 120, 255]);
    assert_eq!(px_at(&rgba, 80, 5, 8), [0, 0, 0, 255]);
    // Image mapped through PushLayer translation to (44, 8).
    assert_eq!(px_at(&rgba, 80, 46, 10), [255, 0, 0, 255]);
    assert_eq!(px_at(&rgba, 80, 60, 10), [0, 255, 0, 255]);
    assert_eq!(px_at(&rgba, 80, 46, 24), [0, 0, 255, 255]);
    assert_eq!(px_at(&rgba, 80, 60, 24), [255, 255, 0, 255]);
}

#[test]
fn bitmap_font_rom_size_measure_and_coalesced_spans() {
    assert_eq!(core::mem::size_of_val(&FONT_5X7), 475);
    let style = BitmapTextStyle {
        scale: 2,
        color: [255, 255, 255, 255],
        letter_spacing: 1,
    };
    let (w, h) = measure_bitmap_text("42%", style);
    assert_eq!(w, (3 * 5 + 2) as f32 * 2.0);
    assert_eq!(h, 7.0 * 2.0);

    let mut items = Vec::new();
    push_bitmap_text(&mut items, 4.0, 4.0, "HHH", style);
    // Horizontal coalescing merges the middle crossbar of 'H' into 1 span per glyph.
    assert!(
        items.len() < 3 * 17,
        "expected span coalescing, got {}",
        items.len()
    );
}

#[test]
fn mono1bpp_128x64_strip_buffer_fits_128_bytes() {
    let mut renderer = StripRenderer::new(StripConfig {
        width: 128,
        height: 64,
        strip_height: 8,
        format: PixelFormat::Mono1Bpp,
    });
    assert!(
        renderer.strip_buffer_bytes() <= 128,
        "expected <= 128 B OLED strip buffer, got {}",
        renderer.strip_buffer_bytes()
    );
    let mut sink = FramebufferSink::new(128, 64, PixelFormat::Mono1Bpp);
    let mut items = vec![SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 128.0,
            height: 16.0,
        },
        rgba: [255, 255, 255, 255],
        clip: None,
    }];
    push_bitmap_text(&mut items, 8.0, 24.0, "OLED OK", BitmapTextStyle::default());
    let stats = renderer
        .render_items(&items, [0, 0, 0, 255], None, &mut sink)
        .unwrap();
    assert_eq!(stats.strips_rendered, 8);
    assert_eq!(stats.bytes_flushed, 128 * 64 / 8);
}

#[test]
fn rgb565_320x240_10row_strip_fits_8kib_and_exceeds_30fps() {
    extern crate std;

    let mut renderer = StripRenderer::new(StripConfig {
        width: 320,
        height: 240,
        strip_height: 10,
        format: PixelFormat::Rgb565Le,
    });
    assert!(
        renderer.strip_buffer_bytes() <= 6_400,
        "expected <= 6400 B (<= 8 KiB) RGB565 10-row strip buffer, got {}",
        renderer.strip_buffer_bytes()
    );
    let mut sink = FramebufferSink::new(320, 240, PixelFormat::Rgb565Le);
    let mut items = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 36.0,
            },
            rgba: [24, 32, 48, 255],
            clip: None,
        },
        SceneItem::RoundedRect {
            rect: Rect {
                x: 16.0,
                y: 48.0,
                width: 288.0,
                height: 144.0,
            },
            radii: [12.0; 4],
            fill: Paint::Solid([32, 44, 66, 255]),
            border: Some(Stroke {
                width: 1.5,
                color: [96, 160, 255, 255],
            }),
            clip: None,
        },
    ];
    push_bitmap_text(
        &mut items,
        32.0,
        12.0,
        "FORMA 320x240",
        BitmapTextStyle {
            scale: 2,
            color: [240, 245, 255, 255],
            letter_spacing: 1,
        },
    );

    let frames = 60usize;
    let start = std::time::Instant::now();
    for _ in 0..frames {
        let stats = renderer
            .render_items(&items, [12, 16, 24, 255], None, &mut sink)
            .unwrap();
        assert_eq!(stats.strips_rendered, 24);
    }
    let elapsed_secs = start.elapsed().as_secs_f64();
    let fps = frames as f64 / elapsed_secs.max(1e-6);
    assert!(
        fps >= 30.0,
        "expected >= 30.0 FPS across 60 full 320x240 RGB565 frames, got {fps:.2} FPS ({elapsed_secs:.3}s)"
    );
}

#[test]
fn blend_px_uses_straight_alpha_when_dst_is_translucent() {
    let mut transparent = [0u8, 0, 0, 0];
    super::raster_ops::blend_px(&mut transparent, 0, [255, 0, 0, 128], 1.0);
    assert_eq!(transparent, [255, 0, 0, 128]);

    let mut half_blue = [0u8, 0, 255, 128];
    super::raster_ops::blend_px(&mut half_blue, 0, [255, 0, 0, 128], 1.0);
    assert!(
        half_blue[0] > 160 && half_blue[0] < 180,
        "expected straight-alpha red ~170, got {half_blue:?}"
    );
    assert!(
        half_blue[2] > 75 && half_blue[2] < 95,
        "expected straight-alpha blue ~85, got {half_blue:?}"
    );
    assert!(half_blue[3] > 185 && half_blue[3] < 200);
}

#[test]
fn framebuffer_sink_flush_strip_clamps_to_row_stride() {
    let mut sink = FramebufferSink::new(4, 2, PixelFormat::Rgba8888);
    let wide_strip = [99u8; 4 * 4];
    sink.flush_strip(3, 0, 4, 1, &wide_strip).unwrap();
    // Row 0 col 3 written; row 1 col 0 must remain untouched.
    assert_eq!(&sink.data()[12..16], &[99, 99, 99, 99]);
    assert_eq!(&sink.data()[16..20], &[0, 0, 0, 0]);
}

#[test]
fn strip_renderer_trims_scratch_and_culls_off_strip_path() {
    let mut renderer = StripRenderer::new(StripConfig {
        width: 32,
        height: 32,
        strip_height: 8,
        format: PixelFormat::Rgba8888,
    });
    let mut sink = FramebufferSink::new(32, 32, PixelFormat::Rgba8888);
    let mut path = Path::new();
    path.move_to(2.0, 20.0);
    path.line_to(18.0, 20.0);
    path.line_to(10.0, 30.0);
    path.close();
    let items = vec![SceneItem::Path {
        path,
        rgba: [255, 128, 0, 255],
        clip: None,
    }];
    renderer
        .render_items(&items, [0, 0, 0, 255], None, &mut sink)
        .unwrap();
    let rgba = sink.decode_rgba();
    assert_eq!(px_at(&rgba, 32, 10, 4), [0, 0, 0, 255]);
    assert_eq!(px_at(&rgba, 32, 10, 24), [255, 128, 0, 255]);
}
