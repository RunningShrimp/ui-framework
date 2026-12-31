//! Visual capture frame & 5 diagnostic overlay toggles (`FI-FD2`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::{Align, Badge, BadgeTone, Card, Chip, Direction, Element, Text, View};

use crate::domain::OverlayToggleState;
use crate::ui::InspectAppState;

/// Overlay layer keys matching `capture_frame` diagnostic overlays.
pub const OVERLAY_LAYERS: [(&str, &str); 5] = [
    ("hit_rects", "Hit Rects"),
    ("voronoi", "Voronoi"),
    ("apca", "APCA"),
    ("focus_order", "Focus Order"),
    ("ax_tags", "AX Tags"),
];

/// Build the visual overlay controls and frame preview card.
#[must_use]
pub fn build_overlay_pane(state: &InspectAppState) -> View {
    let mut toggles_row = Element::row(10.0).flex_wrap(true).align(Align::Center);
    for (key, label) in OVERLAY_LAYERS {
        let active = match key {
            "hit_rects" => state.overlays.hit_rects,
            "voronoi" => state.overlays.voronoi,
            "apca" => state.overlays.apca,
            "focus_order" => state.overlays.focus_order,
            "ax_tags" => state.overlays.ax_tags,
            _ => false,
        };
        toggles_row = toggles_row.push(
            Chip::new(label)
                .selected(active)
                .tone(BadgeTone::Accent)
                .action(format!("overlay:toggle:{key}")),
        );
    }

    let preview = Card::new("Visual Overlay Panel")
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(
                    Element::new(Role::Heading, "Visual Overlay")
                        .push(Text::title("Visual Overlay").color_role(ColorRole::Text)),
                )
                .push(
                    Badge::new(format!("{}/5 active", state.overlays.enabled_count()))
                        .tone(BadgeTone::Info),
                ),
        )
        .push(toggles_row)
        .push(
            Element::new(Role::Image, "Captured Frame Preview")
                .direction(Direction::Column)
                .padding(10.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Background)
                .border_role(1.0, ColorRole::Border)
                .push(
                    Text::caption(format!(
                        "Frame {:.1} ms | {}x{} | layers: {}",
                        state.session.frame_ms,
                        state.viewport_width as u32,
                        state.viewport_height as u32,
                        active_layer_summary(state.overlays),
                    ))
                    .color_role(ColorRole::Text),
                ),
        );
    let profiler_card = Card::new("Profiler")
        .push(
            Text::caption(format!(
                "Backend: {} | GPU: {} B",
                state.session.backend, state.session.gpu_bytes
            ))
            .color_role(ColorRole::Text),
        )
        .push(
            Text::caption(format!(
                "Reactive: {} evals / {} us",
                state.session.profiler.reactive_eval_count,
                state.session.profiler.reactive_duration_us
            ))
            .color_role(ColorRole::Text),
        )
        .push(
            Text::caption(format!(
                "Render: {} batches / {} draws",
                state.session.profiler.render_batches, state.session.profiler.draw_calls
            ))
            .color_role(ColorRole::Text),
        );
    Element::column(6.0)
        .push(preview)
        .push(profiler_card)
        .into()
}

/// Summarize enabled diagnostic overlay layer keys (or `"none"` when all are off).
#[must_use]
pub fn active_layer_summary(toggles: OverlayToggleState) -> String {
    let mut names = Vec::new();
    if toggles.hit_rects {
        names.push("hit_rects");
    }
    if toggles.voronoi {
        names.push("voronoi");
    }
    if toggles.apca {
        names.push("apca");
    }
    if toggles.focus_order {
        names.push("focus_order");
    }
    if toggles.ax_tags {
        names.push("ax_tags");
    }
    if names.is_empty() {
        String::from("none")
    } else {
        names.join(",")
    }
}

/// Apply enabled diagnostic overlays onto a copied RGBA8 `PixelBuffer` via `forma_ax::overlay`.
#[cfg(feature = "mcp")]
#[must_use]
pub fn render_overlay_buffer(
    base: &forma_kernel::PixelBuffer,
    toggles: OverlayToggleState,
    hit_rects: &[[i32; 4]],
    tags: &[(String, [i32; 4], bool)],
) -> forma_kernel::PixelBuffer {
    let mut out = base.clone();
    if toggles.hit_rects {
        for &[x, y, w, h] in hit_rects {
            forma_ax::overlay::stroke_rect(&mut out, x, y, w, h, forma_ax::overlay::HIT_RECT_RGBA);
        }
    }
    if toggles.voronoi {
        forma_ax::overlay::paint_voronoi_overlay(&mut out, hit_rects, (0, 0));
    }
    if toggles.apca {
        for &[x, y, w, h] in hit_rects {
            let (fg, bg) = sample_rect_fg_bg(base, [x, y, w, h]);
            let rgba = apca_stroke_rgba(fg, bg);
            forma_ax::overlay::stroke_rect(
                &mut out,
                x.saturating_add(1),
                y.saturating_add(1),
                w.saturating_sub(2).max(0),
                h.saturating_sub(2).max(0),
                rgba,
            );
        }
    }
    if toggles.focus_order {
        forma_ax::overlay::paint_focus_order_overlay(&mut out, hit_rects, (0, 0));
    }
    if toggles.ax_tags {
        forma_ax::overlay::paint_ax_tags_overlay(&mut out, tags, (0, 0));
    }
    out
}

/// Pass-grade contrast stroke green matching `forma-ax` overlay semantics.
#[cfg(feature = "mcp")]
const APCA_OK_RGBA: [u8; 4] = [0, 150, 0, 255];

/// Composite straight-alpha `fg` over `bg` in sRGB `[0, 255]`; returns `[0, 0, 0, 0]`
/// when combined alpha is non-positive or non-finite.
#[cfg(feature = "mcp")]
fn composite_over(fg: [u8; 4], bg: [u8; 4]) -> [u8; 4] {
    let af = f32::from(fg[3]) / 255.0;
    let ab = f32::from(bg[3]) / 255.0;
    let out_a = af + ab * (1.0 - af);
    if out_a <= 0.0 || !out_a.is_finite() {
        return [0, 0, 0, 0];
    }
    let blend = |f: u8, b: u8| -> u8 {
        let c = (f32::from(f) * af + f32::from(b) * ab * (1.0 - af)) / out_a;
        if c.is_finite() {
            c.round().clamp(0.0, 255.0) as u8
        } else {
            0
        }
    };
    [
        blend(fg[0], bg[0]),
        blend(fg[1], bg[1]),
        blend(fg[2], bg[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Evaluate signed APCA `Lc` for straight-alpha `fg` over `bg`, reusing `forma_ax::apca_lc`.
///
/// Returns `0.0` (fail) when `fg == bg`, when `bg` is fully transparent (`bg[3] == 0`,
/// avoiding an arbitrary matte assumption), or if the computed contrast is non-finite.
#[cfg(feature = "mcp")]
fn evaluate_apca_lc(fg: [u8; 4], bg: [u8; 4]) -> f32 {
    if fg == bg || bg[3] == 0 {
        return 0.0;
    }
    let effective_bg = if bg[3] == 255 {
        bg
    } else {
        composite_over(bg, [0, 0, 0, 255])
    };
    let effective_fg = composite_over(fg, effective_bg);
    if effective_fg == effective_bg {
        return 0.0;
    }
    let lc = forma_ax::apca_lc(effective_fg, effective_bg);
    if lc.is_finite() { lc } else { 0.0 }
}

#[cfg(feature = "mcp")]
fn apca_stroke_rgba(fg: [u8; 4], bg: [u8; 4]) -> [u8; 4] {
    let lc = evaluate_apca_lc(fg, bg).abs();
    if lc >= forma_ax::audit::MIN_TEXT_APCA_LC {
        APCA_OK_RGBA
    } else if lc >= forma_ax::audit::MIN_LARGE_TEXT_APCA_LC {
        forma_ax::overlay::APCA_LARGE_ONLY_RGBA
    } else {
        forma_ax::overlay::APCA_FAIL_RGBA
    }
}

#[cfg(feature = "mcp")]
fn sample_rect_fg_bg(base: &forma_kernel::PixelBuffer, rect: [i32; 4]) -> ([u8; 4], [u8; 4]) {
    let buf_w = i32::try_from(base.width).unwrap_or(i32::MAX);
    let buf_h = i32::try_from(base.height).unwrap_or(i32::MAX);
    let [x, y, w, h] = rect;
    if w <= 0 || h <= 0 {
        return ([0, 0, 0, 0], [0, 0, 0, 0]);
    }
    let left = x.clamp(0, buf_w);
    let top = y.clamp(0, buf_h);
    let right = x.saturating_add(w).clamp(0, buf_w);
    let bottom = y.saturating_add(h).clamp(0, buf_h);
    let cw = right.saturating_sub(left);
    let ch = bottom.saturating_sub(top);
    if cw <= 0 || ch <= 0 {
        return ([0, 0, 0, 0], [0, 0, 0, 0]);
    }
    // Inset by 1px when room remains so 1px borders/focus rings do not spoof text contrast.
    let (sample_left, sample_top, sample_right, sample_bottom) = if cw > 2 && ch > 2 {
        (
            left.saturating_add(1),
            top.saturating_add(1),
            right.saturating_sub(1),
            bottom.saturating_sub(1),
        )
    } else {
        (left, top, right, bottom)
    };
    let sw = sample_right.saturating_sub(sample_left);
    let sh = sample_bottom.saturating_sub(sample_top);
    let area = i64::from(sw) * i64::from(sh);
    // Stride each axis independently so skinny rects (e.g. 2000x13, 14x1600) still sample interior rows/cols.
    let (step_x, step_y) = if area <= 16_384 {
        (1, 1)
    } else {
        (
            (sw.saturating_add(63) / 64).max(1),
            (sh.saturating_add(63) / 64).max(1),
        )
    };
    let mut counts: std::collections::BTreeMap<[u8; 4], u32> = std::collections::BTreeMap::new();
    let mut row = sample_top;
    while row < sample_bottom {
        let mut col = sample_left;
        while col < sample_right {
            if let Some(index) = (row as usize)
                .checked_mul(base.width as usize)
                .and_then(|r| r.checked_add(col as usize))
                .and_then(|i| i.checked_mul(4))
                && let Some(px) = base.rgba.get(index..index + 4)
            {
                let rgba = [px[0], px[1], px[2], px[3]];
                let entry = counts.entry(rgba).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            col = col.saturating_add(step_x);
        }
        row = row.saturating_add(step_y);
    }
    if counts.is_empty() {
        return ([0, 0, 0, 0], [0, 0, 0, 0]);
    }
    // Dominant opaque pixel if present; otherwise dominant pixel overall. Tie-break: smallest RGBA (`BTreeMap` order).
    let mut best_opaque: Option<([u8; 4], u32)> = None;
    let mut best_any: Option<([u8; 4], u32)> = None;
    for (&rgba, &count) in &counts {
        if rgba[3] == 255 && best_opaque.is_none_or(|(_, bc)| count > bc) {
            best_opaque = Some((rgba, count));
        }
        if best_any.is_none_or(|(_, bc)| count > bc) {
            best_any = Some((rgba, count));
        }
    }
    let Some((bg, _)) = best_opaque.or(best_any) else {
        return ([0, 0, 0, 0], [0, 0, 0, 0]);
    };
    // Dominant non-bg color (outlier-resistant); ties break by higher |Lc|.
    let mut best_fg = bg;
    let mut best_score: (u32, f32) = (0, 0.0);
    for (&rgba, &count) in &counts {
        if rgba == bg {
            continue;
        }
        let lc = evaluate_apca_lc(rgba, bg).abs();
        if count > best_score.0 || (count == best_score.0 && lc > best_score.1) {
            best_fg = rgba;
            best_score = (count, lc);
        }
    }
    (best_fg, bg)
}

#[cfg(all(test, feature = "mcp"))]
mod tests {
    use forma_kernel::PixelBuffer;

    use super::{
        APCA_OK_RGBA, OverlayToggleState, apca_stroke_rgba, composite_over, evaluate_apca_lc,
        render_overlay_buffer, sample_rect_fg_bg,
    };

    fn solid_buffer(width: u32, height: u32, rgba: [u8; 4]) -> PixelBuffer {
        let count = (width as usize) * (height as usize);
        let mut buf = Vec::with_capacity(count * 4);
        for _ in 0..count {
            buf.extend_from_slice(&rgba);
        }
        PixelBuffer {
            width,
            height,
            rgba: buf,
        }
    }

    fn fill_rect(buf: &mut PixelBuffer, x0: u32, y0: u32, w: u32, h: u32, rgba: [u8; 4]) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let idx = ((y * buf.width + x) as usize) * 4;
                buf.rgba[idx..idx + 4].copy_from_slice(&rgba);
            }
        }
    }

    fn pixel_at(buf: &PixelBuffer, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y * buf.width + x) as usize) * 4;
        [
            buf.rgba[idx],
            buf.rgba[idx + 1],
            buf.rgba[idx + 2],
            buf.rgba[idx + 3],
        ]
    }

    fn apca_only_toggles() -> OverlayToggleState {
        OverlayToggleState {
            apca: true,
            ..Default::default()
        }
    }

    #[test]
    fn apca_overlay_distinguishes_high_contrast_pass_from_low_contrast_and_identical_fg_bg() {
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let mid_gray = [128, 128, 128, 255];
        let low_bg = [150, 150, 150, 255];
        let low_fg = [120, 120, 120, 255];

        let mut base = solid_buffer(48, 24, white);
        // [0, 0, 16, 16]: white bg + black interior bar -> pass
        fill_rect(&mut base, 4, 6, 8, 4, black);
        // [16, 0, 16, 16]: uniform gray (fg == bg) -> fail
        fill_rect(&mut base, 16, 0, 16, 16, mid_gray);
        // [32, 0, 16, 16]: low-contrast gray bg + gray bar -> fail
        fill_rect(&mut base, 32, 0, 16, 16, low_bg);
        fill_rect(&mut base, 36, 6, 8, 4, low_fg);

        let same_lc = evaluate_apca_lc(mid_gray, mid_gray);
        assert_eq!(same_lc, 0.0);
        let bw_lc = evaluate_apca_lc(black, white);
        assert!(bw_lc.is_finite());
        assert!(bw_lc.abs() >= forma_ax::audit::MIN_TEXT_APCA_LC);
        let low_lc = evaluate_apca_lc(low_fg, low_bg);
        assert!(low_lc.is_finite());
        assert!(low_lc.abs() < forma_ax::audit::MIN_LARGE_TEXT_APCA_LC);

        let rects = [[0, 0, 16, 16], [16, 0, 16, 16], [32, 0, 16, 16]];
        let out = render_overlay_buffer(&base, apca_only_toggles(), &rects, &[]);

        assert_eq!(pixel_at(&out, 1, 1), [0, 150, 0, 255]);
        assert_eq!(pixel_at(&out, 17, 1), forma_ax::overlay::APCA_FAIL_RGBA);
        assert_eq!(pixel_at(&out, 33, 1), forma_ax::overlay::APCA_FAIL_RGBA);
    }

    #[test]
    fn apca_overlay_ignores_dark_border_and_single_pixel_outlier_on_low_contrast_rect() {
        let black = [0, 0, 0, 255];
        let low_bg = [150, 150, 150, 255];
        let low_fg = [120, 120, 120, 255];

        let mut base = solid_buffer(20, 20, low_bg);
        // 1px solid black outer border
        fill_rect(&mut base, 0, 0, 20, 1, black);
        fill_rect(&mut base, 0, 19, 20, 1, black);
        fill_rect(&mut base, 0, 0, 1, 20, black);
        fill_rect(&mut base, 19, 0, 1, 20, black);
        // Dominant low-contrast interior bar (10x6)
        fill_rect(&mut base, 5, 7, 10, 6, low_fg);
        // Single stray black outlier pixel inside
        fill_rect(&mut base, 2, 2, 1, 1, black);

        assert_eq!(sample_rect_fg_bg(&base, [0, 0, 20, 20]), (low_fg, low_bg));
        let out = render_overlay_buffer(&base, apca_only_toggles(), &[[0, 0, 20, 20]], &[]);
        assert_eq!(pixel_at(&out, 1, 1), forma_ax::overlay::APCA_FAIL_RGBA);
    }

    #[test]
    fn apca_overlay_samples_skinny_wide_rect_independently_on_both_axes() {
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let mut base = solid_buffer(2000, 13, white);
        // Interior inset area is 1998x11 = 21_978 > 16_384, forcing axis-independent striding.
        fill_rect(&mut base, 10, 4, 1980, 4, black);

        assert_eq!(sample_rect_fg_bg(&base, [0, 0, 2000, 13]), (black, white));
        let out = render_overlay_buffer(&base, apca_only_toggles(), &[[0, 0, 2000, 13]], &[]);
        assert_eq!(pixel_at(&out, 1, 1), APCA_OK_RGBA);
    }

    #[test]
    fn apca_alpha_compositing_handles_transparency_and_identical_pairs_without_nan() {
        assert_eq!(evaluate_apca_lc([0, 0, 0, 0], [0, 0, 0, 0]), 0.0);
        assert_eq!(
            evaluate_apca_lc([255, 255, 255, 255], [255, 255, 255, 0]),
            0.0
        );
        assert_eq!(
            evaluate_apca_lc([200, 200, 200, 128], [200, 200, 200, 128]),
            0.0
        );
        assert_eq!(
            evaluate_apca_lc([255, 255, 255, 0], [255, 255, 255, 255]),
            0.0
        );

        let opaque_lc = evaluate_apca_lc([0, 0, 0, 255], [255, 255, 255, 255]).abs();
        let semi_dark_lc = evaluate_apca_lc([0, 0, 0, 128], [255, 255, 255, 255]);
        assert!(semi_dark_lc.is_finite());
        assert!(semi_dark_lc.abs() < opaque_lc);
        assert_eq!(
            apca_stroke_rgba([0, 0, 0, 128], [255, 255, 255, 255]),
            forma_ax::overlay::APCA_LARGE_ONLY_RGBA
        );

        let faint_dark_lc = evaluate_apca_lc([0, 0, 0, 64], [255, 255, 255, 255]);
        assert!(faint_dark_lc.is_finite());
        assert_eq!(
            apca_stroke_rgba([0, 0, 0, 64], [255, 255, 255, 255]),
            forma_ax::overlay::APCA_FAIL_RGBA
        );

        assert_eq!(
            composite_over([10, 20, 30, 0], [40, 50, 60, 0]),
            [0, 0, 0, 0]
        );
    }

    #[test]
    fn apca_overlay_leaves_buffer_unchanged_on_oob_degenerate_and_truncated_inputs() {
        let base = solid_buffer(16, 16, [150, 150, 150, 255]);
        let degenerate_rects = [
            [100, 100, 10, 10],
            [0, 0, 0, 10],
            [0, 0, 10, 0],
            [0, 0, -4, 4],
        ];
        for rect in degenerate_rects {
            assert_eq!(sample_rect_fg_bg(&base, rect), ([0, 0, 0, 0], [0, 0, 0, 0]));
        }
        let all_rects = [
            [100, 100, 10, 10],
            [0, 0, 0, 10],
            [0, 0, 10, 0],
            [0, 0, -4, 4],
            [2, 2, 2, 2],
        ];
        let out = render_overlay_buffer(&base, apca_only_toggles(), &all_rects, &[]);
        assert_eq!(out.rgba, base.rgba);

        let trunc = PixelBuffer {
            width: 8,
            height: 8,
            rgba: Vec::new(),
        };
        assert_eq!(
            sample_rect_fg_bg(&trunc, [0, 0, 8, 8]),
            ([0, 0, 0, 0], [0, 0, 0, 0])
        );
        assert_eq!(
            render_overlay_buffer(&trunc, apca_only_toggles(), &[[0, 0, 8, 8]], &[]).rgba,
            trunc.rgba
        );
    }
}
