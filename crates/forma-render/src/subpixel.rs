//! RGB/BGR LCD subpixel antialiasing using 3x horizontal supersampling + 5-tap FIR filter
//! (`SPEC-V5-06-R4`).
//!
//! Operates strictly in **linear light** so subpixel fringes stay energy-balanced and avoids
//! unsigned underflow. Callers MUST bypass subpixel compositing for color emoji (`run.is_color`),
//! non-opaque target pixels (`dst_alpha < 255`), and non-axis-aligned transforms.

/// Subpixel LCD filter channel ordering (`SPEC-V5-06-R4`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SubpixelOrder {
    /// Standard grayscale alpha coverage (default; safe for translucent/rotated/wide-gamut layers).
    #[default]
    Grayscale,
    /// Horizontal RGB LCD stripe order (3x horizontal supersampling + 5-tap FIR filter).
    Rgb,
    /// Horizontal BGR LCD stripe order (reversed R/B subpixel channels).
    Bgr,
}

/// Horizontal scratch padding in logical pixels (`±1 px`) required by the 5-tap FIR kernel.
pub const SUBPIXEL_PAD_PX: usize = 1;

/// Convert a single 8-bit sRGB channel to linear light in `0.0..=1.0`.
#[inline]
pub(crate) fn srgb_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert a linear-light channel in `0.0..=1.0` back to an 8-bit sRGB byte.
#[inline]
pub(crate) fn linear_to_srgb(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// Apply the energy-conserving 5-tap FIR filter (`[8, 77, 86, 77, 8]`, sum = `256`) to a
/// `3x`-wide grayscale coverage row (`coverage_3x.len() >= out_rgb.len() * 3`).
pub fn lcd_filter_row(coverage_3x: &[u8], out_rgb: &mut [[u8; 3]], order: SubpixelOrder) {
    const WEIGHTS: [u32; 5] = [8, 77, 86, 77, 8];
    let len = coverage_3x.len();
    if len == 0 || out_rgb.is_empty() {
        out_rgb.fill([0, 0, 0]);
        return;
    }
    let max_idx = (len - 1) as isize;
    for (px, out) in out_rgb.iter_mut().enumerate() {
        let base = px.saturating_mul(3);
        let mut channels = [0u8; 3];
        for (ch, slot) in channels.iter_mut().enumerate() {
            let center = (base.saturating_add(ch)) as isize;
            let mut sum = 0u32;
            for (tap, &w) in WEIGHTS.iter().enumerate() {
                let idx = (center + tap as isize - 2).clamp(0, max_idx) as usize;
                sum += u32::from(coverage_3x[idx]) * w;
            }
            *slot = ((sum + 128) >> 8).min(255) as u8;
        }
        *out = match order {
            SubpixelOrder::Grayscale => {
                let avg =
                    ((u16::from(channels[0]) + u16::from(channels[1]) + u16::from(channels[2]) + 1)
                        / 3) as u8;
                [avg, avg, avg]
            }
            SubpixelOrder::Rgb => channels,
            SubpixelOrder::Bgr => [channels[2], channels[1], channels[0]],
        };
    }
}

/// Blend an RGB subpixel coverage mask onto `dst_rgba` (tightly packed RGBA8) in linear light.
///
/// Automatically falls back to grayscale luminance coverage on pixels with `dst_alpha < 255`
/// or skips entirely when `is_color` is `true`, guarding against signed coordinate underflow.
#[allow(clippy::too_many_arguments)]
pub fn composite_subpixel_glyph(
    dst_rgba: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    dst_x: isize,
    dst_y: isize,
    coverage_rgb: &[[u8; 3]],
    gw: usize,
    gh: usize,
    fg_rgba: [u8; 4],
    is_color: bool,
) {
    if is_color || fg_rgba[3] == 0 || dst_w == 0 || dst_h == 0 || gw == 0 || gh == 0 {
        return;
    }
    let fg_a = f32::from(fg_rgba[3]) / 255.0;
    let fg_lin = [
        srgb_to_linear(fg_rgba[0]),
        srgb_to_linear(fg_rgba[1]),
        srgb_to_linear(fg_rgba[2]),
    ];
    for gy in 0..gh {
        let Some(dy) = dst_y.checked_add(gy as isize) else {
            continue;
        };
        if dy < 0 || dy >= dst_h as isize {
            continue;
        }
        let dy_u = dy as usize;
        for gx in 0..gw {
            let Some(dx) = dst_x.checked_add(gx as isize) else {
                continue;
            };
            if dx < 0 || dx >= dst_w as isize {
                continue;
            }
            let Some(&rgb_cov) = coverage_rgb.get(gy * gw + gx) else {
                continue;
            };
            if rgb_cov == [0, 0, 0] {
                continue;
            }
            let off = (dy_u * dst_w + dx as usize) * 4;
            let Some(dst) = dst_rgba.get_mut(off..off + 4) else {
                continue;
            };
            if dst[3] == 255 {
                for ch in 0..3 {
                    let cov = (f32::from(rgb_cov[ch]) / 255.0) * fg_a;
                    let d_lin = srgb_to_linear(dst[ch]);
                    dst[ch] = linear_to_srgb(d_lin + (fg_lin[ch] - d_lin) * cov);
                }
            } else {
                // Non-opaque surfaces fall back to grayscale coverage to avoid LCD fringes.
                let avg =
                    ((u16::from(rgb_cov[0]) + u16::from(rgb_cov[1]) + u16::from(rgb_cov[2]) + 1)
                        / 3) as u8;
                let cov = (f32::from(avg) / 255.0) * fg_a;
                let dst_a = f32::from(dst[3]) / 255.0;
                let out_a = cov + dst_a * (1.0 - cov);
                if out_a > 0.0 {
                    for ch in 0..3 {
                        let d_premul = srgb_to_linear(dst[ch]) * dst_a;
                        let f_premul = fg_lin[ch] * cov;
                        dst[ch] = linear_to_srgb((f_premul + d_premul * (1.0 - cov)) / out_a);
                    }
                    dst[3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Rasterize a single non-color glyph run at 3x horizontal supersampling with `±1px` scratch
/// padding, filter in linear-light-ready coverage space, and composite directly into `pixmap`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rasterize_subpixel_glyph_run(
    pixmap: &mut vello_cpu::Pixmap,
    resources: &mut vello_cpu::Resources,
    font: &vello_cpu::peniko::FontData,
    run: &forma_kernel::GlyphRunData,
    bounds: forma_kernel::Rect,
    clip: Option<forma_kernel::Rect>,
    order: SubpixelOrder,
) -> bool {
    use vello_cpu::{
        Glyph, PixelFormat, Pixmap, RasterizerSettings, RenderMode, TargetInit, color::AlphaColor,
        kurbo::Affine,
    };

    let surf_w = usize::from(pixmap.width());
    let surf_h = usize::from(pixmap.height());
    if surf_w == 0 || surf_h == 0 || run.is_color || run.rgba[3] == 0 {
        return false;
    }
    let effective = match clip {
        Some(c) => match bounds.intersect(c) {
            Some(r) => r,
            None => return false,
        },
        None => bounds,
    };
    let clip_x0 = effective.x.floor().max(0.0).min(surf_w as f32) as usize;
    let clip_y0 = effective.y.floor().max(0.0).min(surf_h as f32) as usize;
    let clip_x1 = (effective.x + effective.width)
        .ceil()
        .max(0.0)
        .min(surf_w as f32) as usize;
    let clip_y1 = (effective.y + effective.height)
        .ceil()
        .max(0.0)
        .min(surf_h as f32) as usize;
    if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
        return false;
    }
    // Keep ±1 px horizontal padding strictly for FIR filter sampling/scratch, never for writes.
    let rx0 = (effective.x.floor() - 1.0).max(0.0) as usize;
    let rx1 = ((effective.x + effective.width).ceil() + 1.0)
        .max(0.0)
        .min(surf_w as f32) as usize;
    let rw = rx1.saturating_sub(rx0);
    let cw = clip_x1 - clip_x0;
    let ch = clip_y1 - clip_y0;
    let pad_left = clip_x0 - rx0;
    let padded_w = rw.saturating_add(SUBPIXEL_PAD_PX * 2);
    let Some(scratch_w_u16) = padded_w
        .checked_mul(3)
        .and_then(|w| u16::try_from(w).ok())
        .filter(|&w| w > 0)
    else {
        return false;
    };
    let Some(scratch_h_u16) = u16::try_from(ch).ok().filter(|&h| h > 0) else {
        return false;
    };

    let glyphs: Vec<Glyph> = run
        .glyphs
        .iter()
        .filter(|g| g.x.is_finite() && g.y.is_finite())
        .map(|g| Glyph {
            id: g.glyph_id,
            x: g.x,
            y: g.y,
        })
        .collect();
    if glyphs.is_empty() {
        return false;
    }
    let coords = crate::common::to_normalized_coords(&run.variations);
    let mut ctx = crate::cpu_backend::make_render_context(scratch_w_u16, scratch_h_u16, 0);
    ctx.set_transform(
        Affine::scale_non_uniform(3.0, 1.0)
            * Affine::translate((SUBPIXEL_PAD_PX as f64 - rx0 as f64, -(clip_y0 as f64))),
    );
    ctx.set_paint(crate::common::to_color([255, 255, 255, 255]));
    let _ = ctx
        .glyph_run(resources, font)
        .font_size(run.font_size)
        .atlas_cache(false)
        .normalized_coords(&coords)
        .fill_glyphs(glyphs.into_iter());
    ctx.flush();
    let mut scratch = Pixmap::new(scratch_w_u16, scratch_h_u16);
    ctx.render_with(
        &mut scratch,
        resources,
        RasterizerSettings {
            render_mode: RenderMode::OptimizeQuality,
            target_init: TargetInit::Clear(AlphaColor::TRANSPARENT),
            pixel_format: PixelFormat::Rgba8,
            offset: (0, 0),
        },
    );

    let sw3 = usize::from(scratch_w_u16);
    let scratch_data = scratch.data();
    let mut cov_row = vec![0u8; sw3];
    let mut filtered_row = vec![[0u8; 3]; padded_w];
    let mut dst_row = vec![0u8; cw * 4];
    for row in 0..ch {
        let base = row * sw3;
        for x in 0..sw3 {
            cov_row[x] = scratch_data[base + x].a;
        }
        lcd_filter_row(&cov_row, &mut filtered_row, order);
        let unpadded = &filtered_row[SUBPIXEL_PAD_PX + pad_left..SUBPIXEL_PAD_PX + pad_left + cw];
        if unpadded.iter().all(|&c| c == [0, 0, 0]) {
            continue;
        }
        let px_base = (clip_y0 + row) * surf_w + clip_x0;
        {
            let src_px = pixmap.data();
            for (col, &cov) in unpadded.iter().enumerate() {
                if cov == [0, 0, 0] {
                    continue;
                }
                let p = src_px[px_base + col];
                let out = &mut dst_row[col * 4..col * 4 + 4];
                if p.a == 255 || p.a == 0 {
                    out.copy_from_slice(&[p.r, p.g, p.b, p.a]);
                } else {
                    let a = f32::from(p.a);
                    out[0] = ((f32::from(p.r) * 255.0 / a).round()).clamp(0.0, 255.0) as u8;
                    out[1] = ((f32::from(p.g) * 255.0 / a).round()).clamp(0.0, 255.0) as u8;
                    out[2] = ((f32::from(p.b) * 255.0 / a).round()).clamp(0.0, 255.0) as u8;
                    out[3] = p.a;
                }
            }
        }
        composite_subpixel_glyph(&mut dst_row, cw, 1, 0, 0, unpadded, cw, 1, run.rgba, false);
        let out_px = pixmap.data_mut();
        for (col, &cov) in unpadded.iter().enumerate() {
            if cov == [0, 0, 0] {
                continue;
            }
            let off = col * 4;
            let a = dst_row[off + 3];
            if a == 255 || a == 0 {
                out_px[px_base + col] = vello_cpu::color::PremulRgba8 {
                    r: dst_row[off],
                    g: dst_row[off + 1],
                    b: dst_row[off + 2],
                    a,
                };
            } else {
                let af = f32::from(a) / 255.0;
                out_px[px_base + col] = vello_cpu::color::PremulRgba8 {
                    r: (f32::from(dst_row[off]) * af).round().clamp(0.0, 255.0) as u8,
                    g: (f32::from(dst_row[off + 1]) * af).round().clamp(0.0, 255.0) as u8,
                    b: (f32::from(dst_row[off + 2]) * af).round().clamp(0.0, 255.0) as u8,
                    a,
                };
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::CpuBackend;
    use forma_kernel::{
        GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, RenderBackend, SceneItem,
    };

    #[test]
    fn cpu_backend_subpixel_flushes_bg_before_alpha_check_and_matches_draw_damaged() {
        let font_bytes = include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");
        let font_id = 42u64;
        let run = GlyphRunData {
            font_id,
            font_index: 0,
            font_size: 20.0,
            rgba: [0, 0, 0, 255],
            is_color: false,
            variations: Vec::new(),
            glyphs: vec![
                PositionedGlyph {
                    glyph_id: 36, // 'A'
                    x: 8.0,
                    y: 28.0,
                },
                PositionedGlyph {
                    glyph_id: 43, // 'H'
                    x: 24.0,
                    y: 28.0,
                },
            ],
        };
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 40.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                },
                SceneItem::GlyphRun {
                    run,
                    bounds: Rect {
                        x: 4.0,
                        y: 4.0,
                        width: 48.0,
                        height: 32.0,
                    },
                    clip: None,
                },
            ],
        };

        let mut gray = CpuBackend::new(64, 40);
        gray.register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        gray.submit_frame(&frame).unwrap();

        let mut rgb = CpuBackend::new(64, 40);
        rgb.set_subpixel_order(SubpixelOrder::Rgb);
        rgb.register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        rgb.submit_frame(&frame).unwrap();

        let mut rgb_dmg = CpuBackend::new(64, 40);
        rgb_dmg.set_subpixel_order(SubpixelOrder::Rgb);
        rgb_dmg
            .register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        rgb_dmg
            .submit_frame_damaged(
                &frame,
                &[Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 24.0,
                    height: 24.0,
                }],
            )
            .unwrap();

        let g_buf = gray.readback_rgba(None).unwrap();
        let r_buf = rgb.readback_rgba(None).unwrap();
        let d_buf = rgb_dmg.readback_rgba(None).unwrap();
        assert_eq!(
            r_buf.rgba, d_buf.rgba,
            "draw and draw_damaged must match byte-for-byte"
        );
        assert_ne!(
            g_buf.rgba, r_buf.rgba,
            "RGB subpixel output must differ from grayscale on opaque bg"
        );
        let has_subpixel_diff = r_buf.rgba.as_chunks::<4>().0.iter().any(|p| p[0] != p[2]);
        assert!(
            has_subpixel_diff,
            "opaque RGB subpixel glyph must produce colored edge subpixels"
        );

        // Transparent surface (no opaque bg item): must fall back to grayscale (zero R != B fringe).
        let transparent_frame = RecordedSceneFrame {
            frame_index: 1,
            items: vec![frame.items[1].clone()],
        };
        let mut rgb_trans = CpuBackend::new(64, 40);
        rgb_trans.set_subpixel_order(SubpixelOrder::Rgb);
        rgb_trans
            .register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        rgb_trans.submit_frame(&transparent_frame).unwrap();
        let t_buf = rgb_trans.readback_rgba(None).unwrap();
        assert!(
            t_buf.rgba.as_chunks::<4>().0.iter().all(|p| p[0] == p[2]),
            "transparent target must never emit RGB color fringes"
        );
    }

    #[test]
    fn lcd_filter_conserves_energy_in_linear_light_and_bypasses_color_or_alpha() {
        // 5-tap FIR weights sum to 256 so solid white coverage stays exactly [255, 255, 255].
        let cov = vec![255u8; 9 * 3];
        let mut out_rgb = vec![[0u8; 3]; 9];
        lcd_filter_row(&cov, &mut out_rgb, SubpixelOrder::Rgb);
        assert_eq!(out_rgb[4], [255, 255, 255]);

        // Asymmetric impulse proves RGB and BGR swap R and B channels without underflow.
        let mut impulse = vec![0u8; 5 * 3];
        impulse[2 * 3] = 255; // left subpixel of pixel 2
        let mut rgb = vec![[0u8; 3]; 5];
        let mut bgr = vec![[0u8; 3]; 5];
        lcd_filter_row(&impulse, &mut rgb, SubpixelOrder::Rgb);
        lcd_filter_row(&impulse, &mut bgr, SubpixelOrder::Bgr);
        assert!(
            rgb[2][0] > rgb[2][2],
            "RGB filter must weight R > B on left impulse"
        );
        assert_eq!(rgb[2][0], bgr[2][2], "BGR filter must swap R and B");
        assert_eq!(rgb[2][2], bgr[2][0], "BGR filter must swap B and R");
        assert_eq!(rgb[2][1], bgr[2][1], "G channel stays identical");

        // Linear-light blend on opaque white background with black foreground at 50% coverage:
        // linear(1.0) * 0.5 + linear(0.0) * 0.5 = 0.5 linear -> ~188 sRGB (NOT 128 gamma-space!).
        let mut opaque = [255u8, 255, 255, 255];
        composite_subpixel_glyph(
            &mut opaque,
            1,
            1,
            0,
            0,
            &[[128, 128, 128]],
            1,
            1,
            [0, 0, 0, 255],
            false,
        );
        assert!(
            opaque[0] > 170 && opaque[0] < 200,
            "expected linear-light mid-gray ~188, got {}",
            opaque[0]
        );

        // Non-opaque destination (alpha < 255) must never emit R != B subpixel color fringes.
        let mut translucent = [255u8, 255, 255, 128];
        composite_subpixel_glyph(
            &mut translucent,
            1,
            1,
            0,
            0,
            &[[255, 128, 0]],
            1,
            1,
            [0, 0, 0, 255],
            false,
        );
        assert_eq!(
            translucent[0], translucent[2],
            "translucent surface must fall back to grayscale (no color fringe)"
        );

        // Color glyphs (`is_color = true`) bypass subpixel blending completely.
        let orig = [10u8, 20, 30, 255];
        let mut untouched = orig;
        composite_subpixel_glyph(
            &mut untouched,
            1,
            1,
            0,
            0,
            &[[255, 0, 0]],
            1,
            1,
            [255, 255, 255, 255],
            true,
        );
        assert_eq!(untouched, orig);

        // Negative origin coordinates clip safely without integer underflow/panic.
        let mut canvas = vec![255u8; 4 * 4 * 4];
        composite_subpixel_glyph(
            &mut canvas,
            4,
            4,
            -2,
            -1,
            &[[200, 100, 50]; 6],
            3,
            2,
            [0, 0, 0, 255],
            false,
        );
    }

    #[test]
    fn subpixel_rasterizer_strictly_respects_clip_and_skips_zero_coverage_translucent_pixels() {
        let font_bytes = include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");
        let font_id = 77u64;
        let font = vello_cpu::peniko::FontData::new(
            vello_cpu::peniko::Blob::new(std::sync::Arc::new(font_bytes.to_vec())),
            0,
        );
        let run = GlyphRunData {
            font_id,
            font_index: 0,
            font_size: 24.0,
            rgba: [0, 0, 0, 255],
            is_color: false,
            variations: Vec::new(),
            glyphs: vec![
                PositionedGlyph {
                    glyph_id: 36, // 'A'
                    x: 8.0,
                    y: 28.0,
                },
                PositionedGlyph {
                    glyph_id: 43, // 'H'
                    x: 24.0,
                    y: 28.0,
                },
            ],
        };
        let bounds = Rect {
            x: 6.0,
            y: 8.0,
            width: 40.0,
            height: 24.0,
        };
        let clip = Rect {
            x: 12.0,
            y: 14.0,
            width: 12.0,
            height: 10.0,
        };

        // Sentinel premultiplied opaque pixel outside clip; must remain untouched on all 4 sides.
        let mut pixmap = vello_cpu::Pixmap::new(64, 40);
        let sentinel = vello_cpu::color::PremulRgba8 {
            r: 201,
            g: 211,
            b: 221,
            a: 255,
        };
        pixmap.data_mut().fill(sentinel);
        let mut resources = vello_cpu::Resources::new();
        assert!(rasterize_subpixel_glyph_run(
            &mut pixmap,
            &mut resources,
            &font,
            &run,
            bounds,
            Some(clip),
            SubpixelOrder::Rgb,
        ));
        let mut modified_inside = 0usize;
        for y in 0..40usize {
            for x in 0..64usize {
                let p = pixmap.data()[y * 64 + x];
                let in_clip = (12..24).contains(&x) && (14..24).contains(&y);
                if !in_clip {
                    assert_eq!(
                        p, sentinel,
                        "pixel ({x}, {y}) outside clip was modified by subpixel rasterizer"
                    );
                } else if p != sentinel {
                    modified_inside += 1;
                }
            }
        }
        assert!(
            modified_inside > 0,
            "expected glyph coverage inside the clip rect"
        );

        // Translucent target with a non-round-tripping premultiplied value (1, 1, 1, 2 -> 128 -> 1,
        // vs 3, 5, 7, 17 -> rounding drift if touched): zero-coverage pixels must stay bit-exact.
        let mut trans = vello_cpu::Pixmap::new(64, 40);
        let drift_prone = vello_cpu::color::PremulRgba8 {
            r: 3,
            g: 5,
            b: 7,
            a: 17,
        };
        trans.data_mut().fill(drift_prone);
        assert!(rasterize_subpixel_glyph_run(
            &mut trans,
            &mut resources,
            &font,
            &run,
            bounds,
            None,
            SubpixelOrder::Rgb,
        ));
        // Far corner of `bounds` (top-left pixel of glyph bbox) has zero glyph coverage.
        assert_eq!(
            trans.data()[8 * 64 + 6],
            drift_prone,
            "zero-coverage translucent pixel inside bounds must remain bit-exact"
        );
        // Bottom-right corner of `bounds` (x=45, y=31) also has zero glyph coverage.
        assert_eq!(
            trans.data()[31 * 64 + 45],
            drift_prone,
            "zero-coverage translucent pixel at bounds corner must remain bit-exact"
        );
    }

    #[test]
    fn subpixel_order_wired() {
        let font_bytes = include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");
        let font_id = 99u64;
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 40.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                },
                SceneItem::GlyphRun {
                    run: GlyphRunData {
                        font_id,
                        font_index: 0,
                        font_size: 20.0,
                        rgba: [0, 0, 0, 255],
                        is_color: false,
                        variations: Vec::new(),
                        glyphs: vec![PositionedGlyph {
                            glyph_id: 36,
                            x: 12.0,
                            y: 28.0,
                        }],
                    },
                    bounds: Rect {
                        x: 8.0,
                        y: 6.0,
                        width: 40.0,
                        height: 30.0,
                    },
                    clip: None,
                },
            ],
        };

        let mut gray = CpuBackend::new(64, 40);
        assert_eq!(gray.subpixel_order(), SubpixelOrder::Grayscale);
        gray.register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        gray.submit_frame(&frame).unwrap();

        let mut rgb = CpuBackend::new(64, 40);
        rgb.set_subpixel_order(SubpixelOrder::Rgb);
        assert_eq!(rgb.subpixel_order(), SubpixelOrder::Rgb);
        rgb.register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        rgb.submit_frame(&frame).unwrap();

        let mut bgr = CpuBackend::new(64, 40);
        bgr.set_subpixel_order(SubpixelOrder::Bgr);
        assert_eq!(bgr.subpixel_order(), SubpixelOrder::Bgr);
        bgr.register_font_bytes(font_id, std::sync::Arc::from(&font_bytes[..]))
            .unwrap();
        bgr.submit_frame(&frame).unwrap();

        let g_buf = gray.readback_rgba(None).unwrap();
        let r_buf = rgb.readback_rgba(None).unwrap();
        let b_buf = bgr.readback_rgba(None).unwrap();
        assert_ne!(g_buf.rgba, r_buf.rgba);
        assert_ne!(r_buf.rgba, b_buf.rgba);
        assert!(r_buf.rgba.as_chunks::<4>().0.iter().any(|p| p[0] != p[2]));
        assert!(b_buf.rgba.as_chunks::<4>().0.iter().any(|p| p[0] != p[2]));
    }
}
