//! Crisp vector and UI drawing helpers targeting `forma_render::embedded::StripRenderer`.

use std::f32::consts::PI;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use forma_kernel::{Paint, Path as ScenePath, Rect, SceneItem, Stroke};
use forma_render::embedded::font::{BitmapTextStyle, measure_bitmap_text, push_bitmap_text};

/// Non-premultiplied RGBA8 color alias.
pub(crate) type Rgba = [u8; 4];

/// Converts degrees to radians.
#[inline]
pub(crate) fn deg_to_rad(deg: f32) -> f32 {
    deg * (PI / 180.0)
}

/// Linearly interpolates between two RGBA8 colors at factor `t` clamped to `[0, 1]`.
pub(crate) fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * k + 0.5).clamp(0.0, 255.0) as u8
    };
    [
        mix(a[0], b[0]),
        mix(a[1], b[1]),
        mix(a[2], b[2]),
        mix(a[3], b[3]),
    ]
}

/// Returns a copy of `c` with overridden alpha channel.
#[inline]
pub(crate) const fn with_alpha(c: Rgba, a: u8) -> Rgba {
    [c[0], c[1], c[2], a]
}

/// Emits a solid axis-aligned rectangle.
pub(crate) fn solid_rect(items: &mut Vec<SceneItem>, x: f32, y: f32, w: f32, h: f32, rgba: Rgba) {
    items.push(SceneItem::Rect {
        rect: Rect {
            x,
            y,
            width: w,
            height: h,
        },
        rgba,
        clip: None,
    });
}

/// Emits a rounded card with solid fill and optional stroke border.
pub(crate) fn card(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    radius: f32,
    fill: Rgba,
    border: Option<Stroke>,
) {
    items.push(SceneItem::RoundedRect {
        rect,
        radii: [radius; 4],
        fill: Paint::Solid(fill),
        border,
        clip: None,
    });
}

/// Emits a rounded card with a vertical linear gradient fill and optional stroke border.
pub(crate) fn gradient_card(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    radius: f32,
    top_color: Rgba,
    bottom_color: Rgba,
    border: Option<Stroke>,
) {
    items.push(SceneItem::RoundedRect {
        rect,
        radii: [radius; 4],
        fill: Paint::LinearGradient {
            start: (rect.x, rect.y),
            end: (rect.x, rect.y + rect.height),
            stops: vec![(0.0, top_color), (1.0, bottom_color)],
        },
        border,
        clip: None,
    });
}

/// Emits a subtle soft drop shadow behind a rounded card.
pub(crate) fn shadow_card(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    radius: f32,
    color: Rgba,
    blur: f32,
    offset_y: f32,
) {
    items.push(SceneItem::BoxShadow {
        rect,
        radii: [radius; 4],
        color,
        blur,
        spread: 0.0,
        offset: (0.0, offset_y),
        clip: None,
    });
}

/// Emits a filled vector circle using a smooth polygon approximation.
pub(crate) fn circle(items: &mut Vec<SceneItem>, cx: f32, cy: f32, r: f32, rgba: Rgba) {
    let segs = ((r * 2.0).max(16.0) as usize).clamp(16, 48);
    let mut path = ScenePath::new();
    for i in 0..segs {
        let a = (i as f32 / segs as f32) * (2.0 * PI);
        let px = cx + a.cos() * r;
        let py = cy + a.sin() * r;
        if i == 0 {
            path.move_to(px, py);
        } else {
            path.line_to(px, py);
        }
    }
    path.close();
    items.push(SceneItem::Path {
        path,
        rgba,
        clip: None,
    });
}

/// Emits a filled annular arc sector between `r_inner` and `r_outer` from `start_deg` to `end_deg`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn annular_arc(
    items: &mut Vec<SceneItem>,
    cx: f32,
    cy: f32,
    r_inner: f32,
    r_outer: f32,
    start_deg: f32,
    end_deg: f32,
    segments: usize,
    rgba: Rgba,
    round_caps: bool,
) {
    let segs = segments.max(2);
    let a0 = deg_to_rad(start_deg);
    let a1 = deg_to_rad(end_deg);
    let mut path = ScenePath::new();
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let a = a0 + (a1 - a0) * t;
        let px = cx + a.cos() * r_outer;
        let py = cy + a.sin() * r_outer;
        if i == 0 {
            path.move_to(px, py);
        } else {
            path.line_to(px, py);
        }
    }
    for i in (0..=segs).rev() {
        let t = i as f32 / segs as f32;
        let a = a0 + (a1 - a0) * t;
        path.line_to(cx + a.cos() * r_inner, cy + a.sin() * r_inner);
    }
    path.close();
    items.push(SceneItem::Path {
        path,
        rgba,
        clip: None,
    });

    if round_caps {
        let mid_r = (r_inner + r_outer) * 0.5;
        let cap_r = (r_outer - r_inner) * 0.5;
        circle(
            items,
            cx + a0.cos() * mid_r,
            cy + a0.sin() * mid_r,
            cap_r,
            rgba,
        );
        circle(
            items,
            cx + a1.cos() * mid_r,
            cy + a1.sin() * mid_r,
            cap_r,
            rgba,
        );
    }
}

/// Emits a smooth multi-stop gradient annular arc by chaining small overlapping sectors.
#[allow(clippy::too_many_arguments)]
pub(crate) fn gradient_arc(
    items: &mut Vec<SceneItem>,
    cx: f32,
    cy: f32,
    r_inner: f32,
    r_outer: f32,
    start_deg: f32,
    end_deg: f32,
    slices: usize,
    stops: &[(f32, Rgba)],
) {
    let n = slices.max(1);
    let mid_r = (r_inner + r_outer) * 0.5;
    let cap_r = (r_outer - r_inner) * 0.5;
    if let Some(first) = stops.first() {
        let a0 = deg_to_rad(start_deg);
        circle(
            items,
            cx + a0.cos() * mid_r,
            cy + a0.sin() * mid_r,
            cap_r,
            first.1,
        );
    }
    for i in 0..n {
        let t0 = i as f32 / n as f32;
        let t1 = (i + 1) as f32 / n as f32;
        let tm = (t0 + t1) * 0.5;
        let s_deg = start_deg + (end_deg - start_deg) * t0 - 0.35;
        let e_deg = start_deg + (end_deg - start_deg) * t1 + 0.35;
        let c = sample_stops(stops, tm);
        annular_arc(items, cx, cy, r_inner, r_outer, s_deg, e_deg, 3, c, false);
    }
    if let Some(last) = stops.last() {
        let a1 = deg_to_rad(end_deg);
        circle(
            items,
            cx + a1.cos() * mid_r,
            cy + a1.sin() * mid_r,
            cap_r,
            last.1,
        );
    }
}

fn sample_stops(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    if stops.is_empty() {
        return [255, 255, 255, 255];
    }
    let tc = t.clamp(0.0, 1.0);
    if stops.len() == 1 || tc <= stops[0].0 {
        return stops[0].1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if tc <= t1 {
            let span = t1 - t0;
            let k = if span > 1e-5 { (tc - t0) / span } else { 1.0 };
            return lerp_rgba(c0, c1, k);
        }
    }
    stops[stops.len() - 1].1
}

/// Emits a thick line segment as a rotated rectangle with optional rounded caps.
#[allow(clippy::too_many_arguments)]
pub(crate) fn thick_line(
    items: &mut Vec<SceneItem>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    rgba: Rgba,
    round_caps: bool,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1e-4 {
        return;
    }
    let half = thickness * 0.5;
    let nx = (-dy / len) * half;
    let ny = (dx / len) * half;
    let mut path = ScenePath::new();
    path.move_to(x0 + nx, y0 + ny);
    path.line_to(x1 + nx, y1 + ny);
    path.line_to(x1 - nx, y1 - ny);
    path.line_to(x0 - nx, y0 - ny);
    path.close();
    items.push(SceneItem::Path {
        path,
        rgba,
        clip: None,
    });
    if round_caps {
        circle(items, x0, y0, half, rgba);
        circle(items, x1, y1, half, rgba);
    }
}

/// Emits a smooth polyline made of round-capped thick segments.
pub(crate) fn polyline(
    items: &mut Vec<SceneItem>,
    points: &[(f32, f32)],
    thickness: f32,
    rgba: Rgba,
    round_joints: bool,
) {
    for win in points.windows(2) {
        let p0 = win[0];
        let p1 = win[1];
        thick_line(items, p0.0, p0.1, p1.0, p1.1, thickness, rgba, round_joints);
    }
}

/// Emits a filled area polygon under a polyline down to `baseline_y`.
pub(crate) fn spark_area_fill(
    items: &mut Vec<SceneItem>,
    points: &[(f32, f32)],
    baseline_y: f32,
    rgba: Rgba,
) {
    if points.len() < 2 {
        return;
    }
    let mut path = ScenePath::new();
    path.move_to(points[0].0, baseline_y);
    for &(px, py) in points {
        path.line_to(px, py);
    }
    if let Some(&(last_x, _)) = points.last() {
        path.line_to(last_x, baseline_y);
    }
    path.close();
    items.push(SceneItem::Path {
        path,
        rgba,
        clip: None,
    });
}

/// Emits a tapered instrument needle pointing from `(cx, cy)` toward `angle_deg`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tapered_needle(
    items: &mut Vec<SceneItem>,
    cx: f32,
    cy: f32,
    angle_deg: f32,
    tail_len: f32,
    tip_len: f32,
    base_half_w: f32,
    tip_half_w: f32,
    rgba: Rgba,
) {
    let a = deg_to_rad(angle_deg);
    let dx = a.cos();
    let dy = a.sin();
    let nx = -dy;
    let ny = dx;

    let bx = cx - dx * tail_len;
    let by = cy - dy * tail_len;
    let tx = cx + dx * tip_len;
    let ty = cy + dy * tip_len;

    let mut path = ScenePath::new();
    path.move_to(bx + nx * base_half_w, by + ny * base_half_w);
    path.line_to(tx + nx * tip_half_w, ty + ny * tip_half_w);
    path.line_to(tx - nx * tip_half_w, ty - ny * tip_half_w);
    path.line_to(bx - nx * base_half_w, by - ny * base_half_w);
    path.close();
    items.push(SceneItem::Path {
        path,
        rgba,
        clip: None,
    });
}

/// Emits a radial tick mark along a circular gauge perimeter.
#[allow(clippy::too_many_arguments)]
pub(crate) fn radial_tick(
    items: &mut Vec<SceneItem>,
    cx: f32,
    cy: f32,
    angle_deg: f32,
    r0: f32,
    r1: f32,
    thickness: f32,
    rgba: Rgba,
) {
    let a = deg_to_rad(angle_deg);
    let (ca, sa) = (a.cos(), a.sin());
    thick_line(
        items,
        cx + ca * r0,
        cy + sa * r0,
        cx + ca * r1,
        cy + sa * r1,
        thickness,
        rgba,
        false,
    );
}

/// Draws bitmap text left-aligned at `(x, y)`.
pub(crate) fn text_left(
    items: &mut Vec<SceneItem>,
    x: f32,
    y: f32,
    text: &str,
    style: BitmapTextStyle,
) {
    push_bitmap_text(items, x, y, text, style);
}

/// Draws bitmap text horizontally centered at `cx` with top edge at `y`.
pub(crate) fn text_center(
    items: &mut Vec<SceneItem>,
    cx: f32,
    y: f32,
    text: &str,
    style: BitmapTextStyle,
) {
    let (tw, _) = measure_bitmap_text(text, style);
    push_bitmap_text(items, (cx - tw * 0.5).round(), y, text, style);
}

/// Draws bitmap text right-aligned to `right_x` with top edge at `y`.
pub(crate) fn text_right(
    items: &mut Vec<SceneItem>,
    right_x: f32,
    y: f32,
    text: &str,
    style: BitmapTextStyle,
) {
    let (tw, _) = measure_bitmap_text(text, style);
    push_bitmap_text(items, (right_x - tw).round(), y, text, style);
}

/// Draws bitmap text centered both horizontally and vertically inside `rect`.
pub(crate) fn text_center_in(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    text: &str,
    style: BitmapTextStyle,
) {
    let (tw, th) = measure_bitmap_text(text, style);
    let x = (rect.x + (rect.width - tw) * 0.5).round();
    let y = (rect.y + (rect.height - th) * 0.5).round();
    push_bitmap_text(items, x, y, text, style);
}

/// Emits a small horizontal dotted divider line.
pub(crate) fn dashed_hline(
    items: &mut Vec<SceneItem>,
    x0: f32,
    x1: f32,
    y: f32,
    dash: f32,
    gap: f32,
    rgba: Rgba,
) {
    let mut x = x0;
    while x < x1 {
        let w = dash.min(x1 - x);
        solid_rect(items, x, y, w, 1.0, rgba);
        x += dash + gap;
    }
}

/// Emits a segmented horizontal telemetry level meter bar.
#[allow(clippy::too_many_arguments)]
pub(crate) fn segmented_bar(
    items: &mut Vec<SceneItem>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    segments: usize,
    gap: f32,
    fill_ratio: f32,
    active_color: Rgba,
    inactive_color: Rgba,
) {
    if segments == 0 {
        return;
    }
    let seg_w = (width - gap * (segments.saturating_sub(1) as f32)) / segments as f32;
    let active_count = (fill_ratio.clamp(0.0, 1.0) * segments as f32).round() as usize;
    for i in 0..segments {
        let sx = x + i as f32 * (seg_w + gap);
        let c = if i < active_count {
            active_color
        } else {
            inactive_color
        };
        card(
            items,
            Rect {
                x: sx,
                y,
                width: seg_w,
                height,
            },
            1.5,
            c,
            None,
        );
    }
}

/// Emits a warning triangle vector icon centered at `(cx, cy)` with radius `r`.
pub(crate) fn warning_triangle(
    items: &mut Vec<SceneItem>,
    cx: f32,
    cy: f32,
    r: f32,
    color: Rgba,
    cut: Rgba,
) {
    let mut tri = ScenePath::new();
    tri.move_to(cx, cy - r);
    tri.line_to(cx + r * 0.95, cy + r * 0.8);
    tri.line_to(cx - r * 0.95, cy + r * 0.8);
    tri.close();
    items.push(SceneItem::Path {
        path: tri,
        rgba: color,
        clip: None,
    });
    solid_rect(items, cx - 1.0, cy - r * 0.35, 2.0, r * 0.65, cut);
    solid_rect(items, cx - 1.0, cy + r * 0.42, 2.0, 2.0, cut);
}

/// Upscales an RGBA8 buffer by integer `factor` using nearest-neighbor sampling.
pub(crate) fn upscale_nearest(src: &[u8], w: u16, h: u16, factor: u16) -> Vec<u8> {
    let f = usize::from(factor.max(1));
    let sw = usize::from(w);
    let sh = usize::from(h);
    let dw = sw * f;
    let dh = sh * f;
    let mut dst = vec![0u8; dw * dh * 4];
    for sy in 0..sh {
        for sx in 0..sw {
            let si = (sy * sw + sx) * 4;
            let px = [src[si], src[si + 1], src[si + 2], src[si + 3]];
            for dy in 0..f {
                let row = (sy * f + dy) * dw;
                for dx in 0..f {
                    let di = (row + sx * f + dx) * 4;
                    dst[di..di + 4].copy_from_slice(&px);
                }
            }
        }
    }
    dst
}

/// Writes an RGBA8 buffer as an 8-bit PNG file at `path`.
pub(crate) fn write_rgba_png(
    path: &Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("png header {}: {e}", path.display()))?;
    png_writer
        .write_image_data(rgba)
        .map_err(|e| format!("png data {}: {e}", path.display()))?;
    Ok(())
}
