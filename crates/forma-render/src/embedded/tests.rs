#![allow(clippy::unwrap_used, clippy::expect_used)]

use alloc::vec;
use alloc::vec::Vec;

use forma_kernel::{
    Affine2D, ImageBuffer, ImageFit, Paint, Path, RecordedSceneFrame, Rect, RoundedClip, SceneItem,
    Stroke,
};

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
fn rotary_and_keypad_mapper_transitions() {
    let mut mapper = EmbeddedInputMapper::new();
    assert_eq!(mapper.mode(), EmbeddedInputMode::FocusNavigation);
    assert_eq!(mapper.on_rotary(RotaryEvent::Cw(0)), None);
    assert_eq!(mapper.on_rotary(RotaryEvent::Release), None);
    assert_eq!(
        mapper.on_rotary(RotaryEvent::Cw(2)),
        Some(EmbeddedAction::FocusNext)
    );
    assert_eq!(
        mapper.on_rotary(RotaryEvent::Ccw(1)),
        Some(EmbeddedAction::FocusPrev)
    );
    assert_eq!(
        mapper.on_key(KeypadKey::Down),
        Some(EmbeddedAction::FocusNext)
    );
    assert_eq!(
        mapper.on_key(KeypadKey::Left),
        Some(EmbeddedAction::FocusPrev)
    );
    assert_eq!(mapper.on_key(KeypadKey::Ok), Some(EmbeddedAction::Activate));

    assert_eq!(
        mapper.on_rotary(RotaryEvent::LongPress),
        Some(EmbeddedAction::ToggleAdjustMode)
    );
    assert_eq!(mapper.mode(), EmbeddedInputMode::ValueAdjust);
    assert_eq!(
        mapper.on_rotary(RotaryEvent::Cw(3)),
        Some(EmbeddedAction::Increment(3))
    );
    assert_eq!(
        mapper.on_rotary(RotaryEvent::Ccw(2)),
        Some(EmbeddedAction::Decrement(2))
    );
    assert_eq!(
        mapper.on_key(KeypadKey::Right),
        Some(EmbeddedAction::Increment(1))
    );
    assert_eq!(
        mapper.on_key(KeypadKey::Up),
        Some(EmbeddedAction::Decrement(1))
    );
    assert_eq!(mapper.on_key(KeypadKey::Back), Some(EmbeddedAction::Cancel));
    assert_eq!(mapper.mode(), EmbeddedInputMode::FocusNavigation);
}

#[test]
fn direct_strip_renderer_skips_rgba_buffer_and_renders_bitmap_font() {
    let cfg_mono = StripConfig {
        width: 64,
        height: 16,
        strip_height: 8,
        format: PixelFormat::Mono1Bpp,
    };
    let mut mono = DirectStripRenderer::new(cfg_mono);
    assert_eq!(
        mono.working_ram_bytes(),
        bytes_per_strip(64, 8, PixelFormat::Mono1Bpp)
    );
    assert_eq!(mono.working_ram_bytes(), 64);

    let cfg_565 = StripConfig {
        width: 64,
        height: 16,
        strip_height: 8,
        format: PixelFormat::Rgb565Le,
    };
    let mut r565 = DirectStripRenderer::new(cfg_565);
    assert_eq!(
        r565.working_ram_bytes(),
        bytes_per_strip(64, 8, PixelFormat::Rgb565Le)
    );
    assert_eq!(r565.working_ram_bytes(), 1024);

    let mut items = Vec::new();
    items.push(SceneItem::RoundedRect {
        rect: Rect {
            x: 2.0,
            y: 2.0,
            width: 60.0,
            height: 12.0,
        },
        radii: [3.0; 4],
        fill: Paint::Solid([0, 0, 255, 255]),
        border: Some(Stroke {
            width: 1.0,
            color: [255, 255, 255, 255],
        }),
        clip: None,
    });
    let (tw, th) = measure_with_font(&BuiltinFont5x7, "OK", 1);
    assert!(tw > 0 && th == 7);
    push_with_font(
        &mut items,
        &BuiltinFont5x7,
        8.0,
        4.0,
        "OK",
        1,
        [255, 255, 255, 255],
    );

    let mut mono_sink = FramebufferSink::new(64, 16, PixelFormat::Mono1Bpp);
    let stats = mono
        .render_items(&items, [0, 0, 0, 255], None, &mut mono_sink)
        .unwrap();
    assert_eq!(stats.strips_rendered, 2);
    assert!(mono_sink.data().iter().any(|&b| b != 0));

    let mut rgb_sink = FramebufferSink::new(64, 16, PixelFormat::Rgb565Le);
    r565.render_items(&items, [0, 0, 0, 255], None, &mut rgb_sink)
        .unwrap();
    let rgba = rgb_sink.decode_rgba();
    assert_ne!(&rgba[..], vec![0u8; rgba.len()].as_slice());
}
