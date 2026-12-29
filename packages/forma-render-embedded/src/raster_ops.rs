//! Geometry, SDF, paint sampling, image placement, path flattening, and blend helpers.

use alloc::vec::Vec;

use forma_kernel::{ImageBuffer, ImageFit, Paint, Path, PathCommand, Rect};

use super::math::{
    ceil_f32, clamp_f32, floor_f32, hypot_f32, is_identity_affine, lerp_f32, max_f32, min_f32,
    transform_point,
};
use super::raster::LayerState;

#[inline]
pub(super) fn valid_rect(r: Rect) -> bool {
    r.x.is_finite()
        && r.y.is_finite()
        && r.width.is_finite()
        && r.height.is_finite()
        && r.width > 0.0
        && r.height > 0.0
}

#[inline]
pub(super) fn point_in_rect(x: f32, y: f32, r: Rect) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

#[inline]
pub(super) fn intersect_opt_clip(rect: Rect, clip: Option<Rect>) -> Option<Rect> {
    match clip {
        None => Some(rect),
        Some(c) => rect.intersect(c),
    }
}

pub(super) fn transform_bounds_to_clip(
    rect: Rect,
    tf: [f64; 6],
    clip_box: (u16, u16, u16, u16),
) -> Option<(u16, u16, u16, u16)> {
    let corners = [
        transform_point(tf, rect.x, rect.y),
        transform_point(tf, rect.x + rect.width, rect.y),
        transform_point(tf, rect.x + rect.width, rect.y + rect.height),
        transform_point(tf, rect.x, rect.y + rect.height),
    ];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (px, py) in corners {
        min_x = min_f32(min_x, px);
        min_y = min_f32(min_y, py);
        max_x = max_f32(max_x, px);
        max_y = max_f32(max_y, py);
    }
    let x0 = clamp_f32(
        floor_f32(min_x),
        f32::from(clip_box.0),
        f32::from(clip_box.2),
    ) as u16;
    let y0 = clamp_f32(
        floor_f32(min_y),
        f32::from(clip_box.1),
        f32::from(clip_box.3),
    ) as u16;
    let x1 = clamp_f32(
        ceil_f32(max_x),
        f32::from(clip_box.0),
        f32::from(clip_box.2),
    ) as u16;
    let y1 = clamp_f32(
        ceil_f32(max_y),
        f32::from(clip_box.1),
        f32::from(clip_box.3),
    ) as u16;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

#[inline]
pub(super) fn rrect_sdf(px: f32, py: f32, rect: Rect, radii: [f32; 4]) -> f32 {
    let hw = rect.width * 0.5;
    let hh = rect.height * 0.5;
    let qx = px - (rect.x + hw);
    let qy = py - (rect.y + hh);
    let max_r = max_f32(min_f32(hw, hh), 0.0);
    let r = match (qx >= 0.0, qy >= 0.0) {
        (false, false) => radii[0],
        (true, false) => radii[1],
        (true, true) => radii[2],
        (false, true) => radii[3],
    };
    let r = if r.is_finite() {
        clamp_f32(r, 0.0, max_r)
    } else {
        0.0
    };
    let dx = qx.abs() - (hw - r);
    let dy = qy.abs() - (hh - r);
    let outside = hypot_f32(max_f32(dx, 0.0), max_f32(dy, 0.0));
    let inside = min_f32(max_f32(dx, dy), 0.0);
    outside + inside - r
}

#[inline]
pub(super) fn rrect_coverage(px: f32, py: f32, rect: Rect, radii: [f32; 4]) -> f32 {
    clamp_f32(0.5 - rrect_sdf(px, py, rect, radii), 0.0, 1.0)
}

fn sample_stops(stops: &[(f32, [u8; 4])], t: f32) -> [u8; 4] {
    if stops.is_empty() {
        return [0, 0, 0, 0];
    }
    let tc = clamp_f32(t, 0.0, 1.0);
    if stops.len() == 1 || tc <= stops[0].0 {
        return stops[0].1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if tc <= t1 {
            let span = t1 - t0;
            let k = if span > 1e-6 {
                clamp_f32((tc - t0) / span, 0.0, 1.0)
            } else {
                1.0
            };
            return [
                (lerp_f32(f32::from(c0[0]), f32::from(c1[0]), k) + 0.5) as u8,
                (lerp_f32(f32::from(c0[1]), f32::from(c1[1]), k) + 0.5) as u8,
                (lerp_f32(f32::from(c0[2]), f32::from(c1[2]), k) + 0.5) as u8,
                (lerp_f32(f32::from(c0[3]), f32::from(c1[3]), k) + 0.5) as u8,
            ];
        }
    }
    stops[stops.len() - 1].1
}

pub(super) fn sample_paint(paint: &Paint, x: f32, y: f32) -> [u8; 4] {
    match paint {
        Paint::Solid(c) => *c,
        Paint::LinearGradient { start, end, stops } => {
            let vx = end.0 - start.0;
            let vy = end.1 - start.1;
            let len2 = vx * vx + vy * vy;
            let t = if len2 > 1e-6 {
                ((x - start.0) * vx + (y - start.1) * vy) / len2
            } else {
                0.0
            };
            sample_stops(stops, t)
        }
        Paint::RadialGradient {
            center,
            radius,
            stops,
        } => {
            let t = if *radius > 1e-6 {
                hypot_f32(x - center.0, y - center.1) / *radius
            } else {
                1.0
            };
            sample_stops(stops, t)
        }
    }
}

pub(super) fn image_draw_rect(rect: Rect, iw: u32, ih: u32, fit: ImageFit) -> Rect {
    match fit {
        ImageFit::Fill => rect,
        ImageFit::Contain | ImageFit::Cover => {
            let sx = rect.width / iw as f32;
            let sy = rect.height / ih as f32;
            let scale = if fit == ImageFit::Contain {
                min_f32(sx, sy)
            } else {
                max_f32(sx, sy)
            };
            let dw = iw as f32 * scale;
            let dh = ih as f32 * scale;
            Rect {
                x: rect.x + (rect.width - dw) * 0.5,
                y: rect.y + (rect.height - dh) * 0.5,
                width: dw,
                height: dh,
            }
        }
    }
}

#[inline]
pub(super) fn apply_opacity(rgba: [u8; 4], opacity: f32) -> [u8; 4] {
    let a = clamp_f32(f32::from(rgba[3]) * opacity, 0.0, 255.0);
    [rgba[0], rgba[1], rgba[2], (a + 0.5) as u8]
}

#[inline]
pub(super) fn blend_px(buf: &mut [u8], off: usize, src: [u8; 4], coverage: f32) {
    let sa = clamp_f32((f32::from(src[3]) / 255.0) * coverage, 0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    if sa >= 0.999 {
        buf[off] = src[0];
        buf[off + 1] = src[1];
        buf[off + 2] = src[2];
        buf[off + 3] = 255;
        return;
    }
    let inv = 1.0 - sa;
    let dst_a = buf[off + 3];
    if dst_a == 255 {
        buf[off] = (f32::from(src[0]) * sa + f32::from(buf[off]) * inv + 0.5) as u8;
        buf[off + 1] = (f32::from(src[1]) * sa + f32::from(buf[off + 1]) * inv + 0.5) as u8;
        buf[off + 2] = (f32::from(src[2]) * sa + f32::from(buf[off + 2]) * inv + 0.5) as u8;
        return;
    }
    if dst_a == 0 {
        buf[off] = src[0];
        buf[off + 1] = src[1];
        buf[off + 2] = src[2];
        buf[off + 3] = clamp_f32(sa * 255.0 + 0.5, 0.0, 255.0) as u8;
        return;
    }
    let da = f32::from(dst_a) / 255.0;
    let dst_w = da * inv;
    let oa = sa + dst_w;
    if oa <= 0.0 {
        return;
    }
    let inv_oa = 1.0 / oa;
    buf[off] = clamp_f32(
        (f32::from(src[0]) * sa + f32::from(buf[off]) * dst_w) * inv_oa + 0.5,
        0.0,
        255.0,
    ) as u8;
    buf[off + 1] = clamp_f32(
        (f32::from(src[1]) * sa + f32::from(buf[off + 1]) * dst_w) * inv_oa + 0.5,
        0.0,
        255.0,
    ) as u8;
    buf[off + 2] = clamp_f32(
        (f32::from(src[2]) * sa + f32::from(buf[off + 2]) * dst_w) * inv_oa + 0.5,
        0.0,
        255.0,
    ) as u8;
    buf[off + 3] = clamp_f32(oa * 255.0 + 0.5, 0.0, 255.0) as u8;
}

/// Flattens a vector [`Path`] into closed polygonal subpaths in device space.
pub(super) fn flatten_path_into(
    path: &Path,
    tf: [f64; 6],
    poly_pts: &mut Vec<(f32, f32)>,
    subpaths: &mut Vec<(usize, usize)>,
) {
    poly_pts.clear();
    subpaths.clear();
    let mut sub_start = 0usize;
    let mut cur = (0.0_f32, 0.0_f32);
    let mut has_cur = false;

    let flush = |pts_len: usize, start: usize, subs: &mut Vec<(usize, usize)>| {
        let len = pts_len.saturating_sub(start);
        if len >= 3 {
            subs.push((start, len));
        }
    };

    for cmd in &path.commands {
        match *cmd {
            PathCommand::MoveTo(x, y) => {
                if has_cur {
                    flush(poly_pts.len(), sub_start, subpaths);
                }
                sub_start = poly_pts.len();
                poly_pts.push(transform_point(tf, x, y));
                cur = (x, y);
                has_cur = true;
            }
            PathCommand::LineTo(x, y) => {
                poly_pts.push(transform_point(tf, x, y));
                cur = (x, y);
                has_cur = true;
            }
            PathCommand::QuadTo(cx, cy, x, y) => {
                if has_cur {
                    for step in 1..=8u8 {
                        let t = f32::from(step) / 8.0;
                        let mt = 1.0 - t;
                        let px = mt * mt * cur.0 + 2.0 * mt * t * cx + t * t * x;
                        let py = mt * mt * cur.1 + 2.0 * mt * t * cy + t * t * y;
                        poly_pts.push(transform_point(tf, px, py));
                    }
                }
                cur = (x, y);
                has_cur = true;
            }
            PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                if has_cur {
                    for step in 1..=12u8 {
                        let t = f32::from(step) / 12.0;
                        let mt = 1.0 - t;
                        let px = mt * mt * mt * cur.0
                            + 3.0 * mt * mt * t * c1x
                            + 3.0 * mt * t * t * c2x
                            + t * t * t * x;
                        let py = mt * mt * mt * cur.1
                            + 3.0 * mt * mt * t * c1y
                            + 3.0 * mt * t * t * c2y
                            + t * t * t * y;
                        poly_pts.push(transform_point(tf, px, py));
                    }
                }
                cur = (x, y);
                has_cur = true;
            }
            PathCommand::Close => {
                flush(poly_pts.len(), sub_start, subpaths);
                sub_start = poly_pts.len();
                has_cur = false;
            }
        }
    }
    if has_cur {
        flush(poly_pts.len(), sub_start, subpaths);
    }
}

/// Computes the 4x vertical-supersampled even-odd coverage for one scanline row.
pub(super) fn accumulate_path_row(
    y: u16,
    x0: u16,
    x1: u16,
    poly_pts: &[(f32, f32)],
    subpaths: &[(usize, usize)],
    edge_xs: &mut Vec<f32>,
    row_cov: &mut [f32],
) {
    let cov_slice = &mut row_cov[usize::from(x0)..usize::from(x1)];
    for c in cov_slice.iter_mut() {
        *c = 0.0;
    }
    let clip_x0 = f32::from(x0);
    let clip_x1 = f32::from(x1);
    for sub in 0..4u8 {
        let sy = f32::from(y) + (f32::from(sub) + 0.5) * 0.25;
        edge_xs.clear();
        for &(start, len) in subpaths {
            for i in 0..len {
                let p0 = poly_pts[start + i];
                let p1 = poly_pts[start + if i + 1 == len { 0 } else { i + 1 }];
                if (p0.1 <= sy && p1.1 > sy) || (p1.1 <= sy && p0.1 > sy) {
                    let t = (sy - p0.1) / (p1.1 - p0.1);
                    edge_xs.push(lerp_f32(p0.0, p1.0, t));
                }
            }
        }
        edge_xs.sort_unstable_by(f32::total_cmp);
        let mut i = 0usize;
        while i + 1 < edge_xs.len() {
            let xl = max_f32(edge_xs[i], clip_x0);
            let xr = min_f32(edge_xs[i + 1], clip_x1);
            if xr > xl {
                let ix0 = floor_f32(xl) as u16;
                let ix1 = ceil_f32(xr) as u16;
                for ix in ix0.max(x0)..ix1.min(x1) {
                    let px0 = f32::from(ix);
                    let span = min_f32(xr, px0 + 1.0) - max_f32(xl, px0);
                    if span > 0.0 {
                        row_cov[usize::from(ix)] += span * 0.25;
                    }
                }
            }
            i += 2;
        }
    }
}

/// Scratch buffers passed to [`raster_path_into`].
pub(super) struct PathScratch<'a> {
    pub(super) poly_pts: &'a mut Vec<(f32, f32)>,
    pub(super) subpaths: &'a mut Vec<(usize, usize)>,
    pub(super) edge_xs: &'a mut Vec<f32>,
    pub(super) row_cov: &'a mut [f32],
}

/// Rasterizes a clipped [`ImageBuffer`] into the active RGBA strip buffer.
#[allow(clippy::too_many_arguments)]
pub(super) fn raster_image_into(
    rgba_strip: &mut [u8],
    strip_width: u16,
    rect: Rect,
    image: &ImageBuffer,
    fit: ImageFit,
    radii: [f32; 4],
    clip: Option<Rect>,
    strip_y0: u16,
    clip_box: (u16, u16, u16, u16),
    state: &LayerState,
    layers: &[LayerState],
) -> bool {
    let expected = (image.width as usize)
        .saturating_mul(image.height as usize)
        .saturating_mul(4);
    if !valid_rect(rect) || image.width == 0 || image.height == 0 || image.rgba.len() < expected {
        return false;
    }
    let Some(local) = intersect_opt_clip(rect, clip) else {
        return false;
    };
    let Some((x0, y0, x1, y1)) = transform_bounds_to_clip(local, state.transform, clip_box) else {
        return false;
    };
    let Some(inv) = state.inv_transform else {
        return false;
    };
    let draw_rect = image_draw_rect(rect, image.width, image.height, fit);
    if !valid_rect(draw_rect) {
        return false;
    }
    let identity = is_identity_affine(state.transform);
    let w = usize::from(strip_width);
    let (iw, ih) = (image.width as f32, image.height as f32);
    for y in y0..y1 {
        let py = f32::from(y) + 0.5;
        let row_off = usize::from(y - strip_y0) * w * 4;
        for x in x0..x1 {
            let px = f32::from(x) + 0.5;
            let (lx, ly) = if identity {
                (px, py)
            } else {
                transform_point(inv, px, py)
            };
            if let Some(c) = clip
                && !point_in_rect(lx, ly, c)
            {
                continue;
            }
            let cov = rrect_coverage(lx, ly, rect, radii);
            if cov <= 0.0 || !point_in_rect(lx, ly, draw_rect) {
                continue;
            }
            let u = clamp_f32((lx - draw_rect.x) / draw_rect.width, 0.0, 1.0);
            let v = clamp_f32((ly - draw_rect.y) / draw_rect.height, 0.0, 1.0);
            let sx = clamp_f32(floor_f32(u * iw), 0.0, iw - 1.0) as usize;
            let sy = clamp_f32(floor_f32(v * ih), 0.0, ih - 1.0) as usize;
            let si = (sy * image.width as usize + sx) * 4;
            let src = [
                image.rgba[si],
                image.rgba[si + 1],
                image.rgba[si + 2],
                image.rgba[si + 3],
            ];
            if src[3] == 0 {
                continue;
            }
            let lc = super::raster::layer_clip_alpha_of(layers, px, py);
            if lc > 0.0 {
                blend_px(
                    rgba_strip,
                    row_off + usize::from(x) * 4,
                    src,
                    cov * lc * state.opacity,
                );
            }
        }
    }
    true
}

fn path_overlaps_strip_y(path: &Path, tf: [f64; 6], y0: u16, y1: u16) -> bool {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut extend = |x: f32, y: f32| {
        let (_, py) = transform_point(tf, x, y);
        if py.is_finite() {
            min_y = min_f32(min_y, py);
            max_y = max_f32(max_y, py);
        }
    };
    for cmd in &path.commands {
        match *cmd {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => extend(x, y),
            PathCommand::QuadTo(cx, cy, x, y) => {
                extend(cx, cy);
                extend(x, y);
            }
            PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                extend(c1x, c1y);
                extend(c2x, c2y);
                extend(x, y);
            }
            PathCommand::Close => {}
        }
    }
    min_y.is_finite()
        && max_y.is_finite()
        && ceil_f32(max_y) > f32::from(y0)
        && floor_f32(min_y) < f32::from(y1)
}

/// Rasterizes a vector [`Path`] into the active RGBA strip buffer using 4x AA.
#[allow(clippy::too_many_arguments)]
pub(super) fn raster_path_into(
    rgba_strip: &mut [u8],
    strip_width: u16,
    scratch: PathScratch<'_>,
    path: &Path,
    rgba: [u8; 4],
    clip: Option<Rect>,
    strip_y0: u16,
    clip_box: (u16, u16, u16, u16),
    state: &LayerState,
    layers: &[LayerState],
) -> bool {
    if rgba[3] == 0 || path.is_empty() {
        return false;
    }
    if !path_overlaps_strip_y(path, state.transform, clip_box.1, clip_box.3) {
        return false;
    }
    flatten_path_into(path, state.transform, scratch.poly_pts, scratch.subpaths);
    if scratch.subpaths.is_empty() {
        return false;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for &(px, py) in scratch.poly_pts.iter() {
        min_x = min_f32(min_x, px);
        min_y = min_f32(min_y, py);
        max_x = max_f32(max_x, px);
        max_y = max_f32(max_y, py);
    }
    let mut x0 = clamp_f32(
        floor_f32(min_x),
        f32::from(clip_box.0),
        f32::from(clip_box.2),
    ) as u16;
    let mut y0 = clamp_f32(
        floor_f32(min_y),
        f32::from(clip_box.1),
        f32::from(clip_box.3),
    ) as u16;
    let mut x1 = clamp_f32(
        ceil_f32(max_x),
        f32::from(clip_box.0),
        f32::from(clip_box.2),
    ) as u16;
    let mut y1 = clamp_f32(
        ceil_f32(max_y),
        f32::from(clip_box.1),
        f32::from(clip_box.3),
    ) as u16;
    if let Some(c) = clip {
        let Some((cx0, cy0, cx1, cy1)) = transform_bounds_to_clip(c, state.transform, clip_box)
        else {
            return false;
        };
        x0 = x0.max(cx0);
        y0 = y0.max(cy0);
        x1 = x1.min(cx1);
        y1 = y1.min(cy1);
    }
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let w = usize::from(strip_width);
    for y in y0..y1 {
        accumulate_path_row(
            y,
            x0,
            x1,
            scratch.poly_pts,
            scratch.subpaths,
            scratch.edge_xs,
            scratch.row_cov,
        );
        let py = f32::from(y) + 0.5;
        let row_off = usize::from(y - strip_y0) * w * 4;
        for x in x0..x1 {
            let cov = clamp_f32(scratch.row_cov[usize::from(x)], 0.0, 1.0);
            if cov > 0.0 {
                let lc = super::raster::layer_clip_alpha_of(layers, f32::from(x) + 0.5, py);
                if lc > 0.0 {
                    blend_px(
                        rgba_strip,
                        row_off + usize::from(x) * 4,
                        rgba,
                        cov * lc * state.opacity,
                    );
                }
            }
        }
    }
    true
}
