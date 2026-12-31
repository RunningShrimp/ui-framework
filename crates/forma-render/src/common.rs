//! 共享渲染辅助模块(SPEC-03-R1.2):消除 `lib.rs`/`gpu.rs`/`gpu_window.rs`
//! 间的路径转换、圆角夹取、渐变/图片布局、亮度采样与 wgpu 初始化重复代码。

use forma_kernel::{
    FormaError, ImageBuffer, ImageFit, LuminanceStats, NativeViewSlot, Paint, PathCommand, Rect,
    SceneItem, rect_contains_point,
};
use vello_cpu::{
    kurbo::{Affine, BezPath, Rect as KurboRect, RoundedRect, RoundedRectRadii, Shape},
    peniko::{Color, ColorStop, Gradient},
};

/// 将 `Arc<[u8]>` 零拷贝包装为 `peniko::Blob<u8>` 共享句柄(供 CPU/GPU 共用)。
struct SharedBytes(std::sync::Arc<[u8]>);

impl AsRef<[u8]> for SharedBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// 零拷贝构造 `peniko::Blob<u8>`,避免 `Vec<u8>` 深拷贝。
#[inline]
pub(crate) fn shared_blob(bytes: &std::sync::Arc<[u8]>) -> vello_cpu::peniko::Blob<u8> {
    vello_cpu::peniko::Blob::new(std::sync::Arc::new(SharedBytes(std::sync::Arc::clone(
        bytes,
    ))))
}

/// 内核矩形 → `kurbo::Rect`(设备像素)。
#[inline]
pub(crate) fn to_kurbo_rect(rect: Rect) -> KurboRect {
    KurboRect::new(
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.x + rect.width),
        f64::from(rect.y + rect.height),
    )
}

/// 校验矩形是否有限且面积为正。
#[inline]
pub(crate) fn is_valid_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > 0.0
        && rect.height > 0.0
}

/// 将四角半径夹取到 `[0, min(w, h) / 2]` 并转换为 `kurbo::RoundedRectRadii`。
#[inline]
pub(crate) fn clamped_rrect_radii(rect: Rect, radii: [f32; 4]) -> RoundedRectRadii {
    let max_r = (rect.width.min(rect.height) * 0.5).max(0.0);
    let clamp = |r: f32| -> f64 {
        if r.is_finite() {
            f64::from(r.clamp(0.0, max_r))
        } else {
            0.0
        }
    };
    RoundedRectRadii::new(
        clamp(radii[0]),
        clamp(radii[1]),
        clamp(radii[2]),
        clamp(radii[3]),
    )
}

/// 构造夹取后的 `kurbo::RoundedRect`。
#[inline]
pub(crate) fn to_rounded_rect(rect: Rect, radii: [f32; 4]) -> RoundedRect {
    RoundedRect::from_rect(to_kurbo_rect(rect), clamped_rrect_radii(rect, radii))
}

/// 构造夹取后的圆角矩形 `BezPath`。
#[inline]
pub(crate) fn rounded_rect_path(rect: Rect, radii: [f32; 4]) -> BezPath {
    to_rounded_rect(rect, radii).to_path(0.1)
}

/// 任意非零圆角判定。
#[inline]
pub(crate) fn has_nonzero_radius(radii: [f32; 4]) -> bool {
    radii.iter().any(|&r| r.is_finite() && r > 0.0)
}

/// 将 RGBA8 转为 `peniko::Color`。
#[inline]
pub(crate) fn to_color(rgba: [u8; 4]) -> Color {
    Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3])
}

/// `forma_kernel::paint::Path` → `kurbo::BezPath`(CPU/GPU 共用单一转换)。
pub(crate) fn bez_path_from_commands(path: &forma_kernel::paint::Path) -> BezPath {
    let mut bez = BezPath::new();
    for command in &path.commands {
        match *command {
            PathCommand::MoveTo(x, y) => {
                bez.move_to((f64::from(x), f64::from(y)));
            }
            PathCommand::LineTo(x, y) => {
                bez.line_to((f64::from(x), f64::from(y)));
            }
            PathCommand::QuadTo(cx, cy, x, y) => {
                bez.quad_to((f64::from(cx), f64::from(cy)), (f64::from(x), f64::from(y)));
            }
            PathCommand::CubicTo(x1, y1, x2, y2, x, y) => {
                bez.curve_to(
                    (f64::from(x1), f64::from(y1)),
                    (f64::from(x2), f64::from(y2)),
                    (f64::from(x), f64::from(y)),
                );
            }
            PathCommand::Close => bez.close_path(),
        }
    }
    bez
}

/// 将 `Paint` 的渐变变体转换为 `peniko::Gradient`;实色或无有效色标返回 `None`。
pub(crate) fn build_peniko_gradient(paint: &Paint) -> Option<Gradient> {
    let to_stops = |stops: &[(f32, [u8; 4])]| -> Vec<ColorStop> {
        let mut out: Vec<ColorStop> = stops
            .iter()
            .filter(|(offset, _)| offset.is_finite())
            .map(|&(offset, rgba)| ColorStop {
                offset: offset.clamp(0.0, 1.0),
                color: to_color(rgba).into(),
            })
            .collect();
        out.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        out
    };
    match paint {
        Paint::Solid(_) => None,
        Paint::LinearGradient { start, end, stops } => {
            if !start.0.is_finite()
                || !start.1.is_finite()
                || !end.0.is_finite()
                || !end.1.is_finite()
            {
                return None;
            }
            let cs = to_stops(stops);
            if cs.is_empty() {
                return None;
            }
            Some(
                Gradient::new_linear(
                    (f64::from(start.0), f64::from(start.1)),
                    (f64::from(end.0), f64::from(end.1)),
                )
                .with_stops(cs.as_slice()),
            )
        }
        Paint::RadialGradient {
            center,
            radius,
            stops,
        } => {
            if !center.0.is_finite()
                || !center.1.is_finite()
                || !radius.is_finite()
                || *radius <= 0.0
            {
                return None;
            }
            let cs = to_stops(stops);
            if cs.is_empty() {
                return None;
            }
            Some(
                Gradient::new_radial((f64::from(center.0), f64::from(center.1)), *radius)
                    .with_stops(cs.as_slice()),
            )
        }
    }
}

/// 确定性全字节 64 位哈希(4 路并行混合,确保任意单像素变更均失效缓存)。
pub(crate) fn hash_rgba_bytes(width: u32, height: u32, bytes: &[u8]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut s0 = u64::from(width).wrapping_mul(K) ^ bytes.len() as u64;
    let mut s1 = u64::from(height).wrapping_mul(K) ^ 0x9e37_79b9_7f4a_7c15;
    let mut s2 = 0xbf58_476d_1ce4_e5b9_u64;
    let mut s3 = 0x94d0_49bb_1331_11eb_u64;

    let (chunks, rem) = bytes.as_chunks::<32>();
    for chunk in chunks {
        let w0 = u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        let w1 = u64::from_le_bytes([
            chunk[8], chunk[9], chunk[10], chunk[11], chunk[12], chunk[13], chunk[14], chunk[15],
        ]);
        let w2 = u64::from_le_bytes([
            chunk[16], chunk[17], chunk[18], chunk[19], chunk[20], chunk[21], chunk[22], chunk[23],
        ]);
        let w3 = u64::from_le_bytes([
            chunk[24], chunk[25], chunk[26], chunk[27], chunk[28], chunk[29], chunk[30], chunk[31],
        ]);
        s0 = (s0.rotate_left(5) ^ w0).wrapping_mul(K);
        s1 = (s1.rotate_left(5) ^ w1).wrapping_mul(K);
        s2 = (s2.rotate_left(5) ^ w2).wrapping_mul(K);
        s3 = (s3.rotate_left(5) ^ w3).wrapping_mul(K);
    }

    let mut h = s0 ^ s1.rotate_left(17) ^ s2.rotate_left(31) ^ s3.rotate_left(47);
    let (tail_words, tail_bytes) = rem.as_chunks::<8>();
    for w in tail_words {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(K);
    }
    for &b in tail_bytes {
        h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    h
}

/// 校验图片缓冲尺寸与字节长度是否一致且非空。
#[inline]
pub(crate) fn is_valid_image(image: &ImageBuffer) -> bool {
    if image.width == 0 || image.height == 0 {
        return false;
    }
    let expected = usize::try_from(image.width)
        .ok()
        .and_then(|w| {
            usize::try_from(image.height)
                .ok()
                .and_then(|h| w.checked_mul(h))
        })
        .and_then(|px| px.checked_mul(4));
    expected == Some(image.rgba.len())
}

/// 计算图片从像素坐标 `(0..img_w, 0..img_h)` 映射到目标矩形的变换。
///
/// 返回 `(draw_rect, image_to_dest_affine)`:`Fill` 拉伸填满目标矩形,
/// `Contain` 居中留白完整容纳,`Cover` 居中覆盖(由调用方以 `dest` 裁剪溢出)。
pub(crate) fn compute_image_placement(
    dest: Rect,
    img_w: u32,
    img_h: u32,
    fit: ImageFit,
) -> Option<(Rect, Affine)> {
    if !is_valid_rect(dest) || img_w == 0 || img_h == 0 {
        return None;
    }
    let dw = f64::from(dest.width);
    let dh = f64::from(dest.height);
    let iw = f64::from(img_w);
    let ih = f64::from(img_h);
    let (sx, sy, ox, oy, draw_rect) = match fit {
        ImageFit::Fill => (dw / iw, dh / ih, f64::from(dest.x), f64::from(dest.y), dest),
        ImageFit::Contain => {
            let s = (dw / iw).min(dh / ih);
            let rw = iw * s;
            let rh = ih * s;
            let x = f64::from(dest.x) + (dw - rw) * 0.5;
            let y = f64::from(dest.y) + (dh - rh) * 0.5;
            (
                s,
                s,
                x,
                y,
                Rect {
                    x: x as f32,
                    y: y as f32,
                    width: rw as f32,
                    height: rh as f32,
                },
            )
        }
        ImageFit::Cover => {
            let s = (dw / iw).max(dh / ih);
            let rw = iw * s;
            let rh = ih * s;
            let x = f64::from(dest.x) + (dw - rw) * 0.5;
            let y = f64::from(dest.y) + (dh - rh) * 0.5;
            (s, s, x, y, dest)
        }
    };
    let transform = Affine::new([sx, 0.0, 0.0, sy, ox, oy]);
    Some((draw_rect, transform))
}

/// 估算阴影渲染矩形(扩散 + 平移)与有效圆角/高斯标准差。
#[inline]
pub(crate) fn shadow_geometry(
    rect: Rect,
    radii: [f32; 4],
    blur: f32,
    spread: f32,
    offset: (f32, f32),
) -> Option<(Rect, f64, f32)> {
    if !is_valid_rect(rect)
        || !blur.is_finite()
        || !spread.is_finite()
        || !offset.0.is_finite()
        || !offset.1.is_finite()
    {
        return None;
    }
    let w = rect.width + spread * 2.0;
    let h = rect.height + spread * 2.0;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let avg_r = (radii[0] + radii[1] + radii[2] + radii[3]) * 0.25;
    let max_r = (w.min(h) * 0.5).max(0.0);
    let radius = (avg_r + spread).clamp(0.0, max_r);
    let std_dev = (blur.max(0.0)) * 0.5;
    Some((
        Rect {
            x: rect.x + offset.0 - spread,
            y: rect.y + offset.1 - spread,
            width: w,
            height: h,
        },
        f64::from(radius),
        std_dev,
    ))
}

/// 预乘 RGBA8 → 非预乘 RGB8。
#[inline]
pub(crate) fn unpremultiply(r: u8, g: u8, b: u8, a: u8) -> (u8, u8, u8) {
    if a == 0 {
        return (0, 0, 0);
    }
    if a == 255 {
        return (r, g, b);
    }
    let scale = |c: u8| -> u8 {
        let v = (u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a);
        v.min(255) as u8
    };
    (scale(r), scale(g), scale(b))
}

/// sRGB 相对亮度(WCAG 2.x;入参须为非预乘 RGB,委托 `forma_kernel::math::relative_luminance`)。
#[inline]
pub(crate) fn luminance(r: u8, g: u8, b: u8) -> f32 {
    forma_kernel::math::relative_luminance([r, g, b, 255])
}

/// 采样预乘 RGBA8 缓冲中指定区域的亮度均值与对比度(内部经 `unpremultiply` 转为非预乘 RGB;CPU/GPU 共用单一实现)。
pub(crate) fn sample_luminance_stats_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    region: Rect,
) -> Option<LuminanceStats> {
    let x0 = region.x.max(0.0) as u32;
    let y0 = region.y.max(0.0) as u32;
    let x1 = ((region.x + region.width).max(0.0) as u32).min(width);
    let y1 = ((region.y + region.height).max(0.0) as u32).min(height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for y in y0..y1 {
        for x in x0..x1 {
            let off = ((y * width + x) * 4) as usize;
            let px = rgba.get(off..off + 4)?;
            let (r, g, b) = unpremultiply(px[0], px[1], px[2], px[3]);
            let lum = luminance(r, g, b);
            sum += lum;
            count += 1;
            min = min.min(lum);
            max = max.max(lum);
        }
    }
    if count == 0 {
        return None;
    }
    let mean = sum / count as f32;
    let contrast = if max > min {
        (max + 0.05) / (min + 0.05)
    } else {
        1.0
    };
    Some(LuminanceStats { mean, contrast })
}

/// 路径控制点保守包围盒。
pub(crate) fn path_bounds(path: &forma_kernel::paint::Path) -> Rect {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut include = |x: f32, y: f32| {
        if x < min_x {
            min_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if x > max_x {
            max_x = x;
        }
        if y > max_y {
            max_y = y;
        }
    };
    for command in &path.commands {
        match *command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => include(x, y),
            PathCommand::QuadTo(cx, cy, x, y) => {
                include(cx, cy);
                include(x, y);
            }
            PathCommand::CubicTo(x1, y1, x2, y2, x, y) => {
                include(x1, y1);
                include(x2, y2);
                include(x, y);
            }
            PathCommand::Close => {}
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    Rect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    }
}

/// 计算场景项的局部包围盒与可选裁剪矩形。
pub(crate) fn scene_item_region(item: &SceneItem) -> Option<(Rect, Option<Rect>)> {
    match item {
        SceneItem::Rect { rect, clip, .. }
        | SceneItem::BackdropBlur { rect, clip, .. }
        | SceneItem::Image { rect, clip, .. }
        | SceneItem::WideRect { rect, clip, .. }
        | SceneItem::GlyphRun {
            bounds: rect, clip, ..
        } => Some((*rect, *clip)),
        SceneItem::Path { path, clip, .. } => Some((path_bounds(path), *clip)),
        SceneItem::RoundedRect {
            rect, border, clip, ..
        } => {
            let pad = border.map_or(0.0, |s| s.width.max(0.0) * 0.5);
            Some((
                Rect {
                    x: rect.x - pad,
                    y: rect.y - pad,
                    width: rect.width + pad * 2.0,
                    height: rect.height + pad * 2.0,
                },
                *clip,
            ))
        }
        SceneItem::BoxShadow {
            rect,
            blur,
            spread,
            offset,
            clip,
            ..
        } => {
            let pad = blur.max(0.0) * 1.25;
            let w = (rect.width + spread * 2.0).max(0.0);
            let h = (rect.height + spread * 2.0).max(0.0);
            Some((
                Rect {
                    x: rect.x + offset.0 - spread - pad,
                    y: rect.y + offset.1 - spread - pad,
                    width: w + pad * 2.0,
                    height: h + pad * 2.0,
                },
                *clip,
            ))
        }
        SceneItem::NativeViewSlot(slot) => Some((slot.rect, slot.clip_rect)),
        SceneItem::PushLayer { .. } | SceneItem::PopLayer => None,
    }
}

/// Analytic signed-distance coverage `[0.0, 1.0]` for a rounded rect with 1px AA transition.
pub(crate) fn rrect_coverage(px: f32, py: f32, rect: Rect, radii: [f32; 4]) -> f32 {
    let half_w = rect.width * 0.5;
    let half_h = rect.height * 0.5;
    let qx = px - (rect.x + half_w);
    let qy = py - (rect.y + half_h);
    let max_r = half_w.min(half_h).max(0.0);
    // Clockwise corner order: [tl, tr, br, bl].
    let r = match (qx >= 0.0, qy >= 0.0) {
        (false, false) => radii[0],
        (true, false) => radii[1],
        (true, true) => radii[2],
        (false, true) => radii[3],
    };
    let r = if r.is_finite() {
        r.clamp(0.0, max_r)
    } else {
        0.0
    };
    let dx = qx.abs() - (half_w - r);
    let dy = qy.abs() - (half_h - r);
    let outside = dx.max(0.0).hypot(dy.max(0.0));
    let inside = dx.max(dy).min(0.0);
    let sd = outside + inside - r;
    (0.5 - sd).clamp(0.0, 1.0)
}

/// Composite an unpremultiplied RGBA8 native-view preview into `dst` respecting `clip_rect`,
/// rounded corner `clip_radius` (anchored to `slot.rect`), and `occluding_rects` (`SPEC-V4-06-R1`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if buffer sizes overflow or do not match `width * height * 4`.
pub fn composite_native_view_preview(
    dst: &mut [u8],
    width: u32,
    height: u32,
    slot: &NativeViewSlot,
    source_rgba: &[u8],
) -> Result<(), FormaError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("native view preview dimensions overflow"),
        })?;
    if dst.len() != expected || source_rgba.len() != expected {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "native view preview buffer length mismatch: expected {expected}, dst={}, src={}",
                dst.len(),
                source_rgba.len()
            ),
        });
    }
    if width == 0 || height == 0 || !is_valid_rect(slot.rect) {
        return Ok(());
    }
    let visible = match slot.clip_rect {
        Some(clip) => {
            if !is_valid_rect(clip) {
                return Ok(());
            }
            let Some(inter) = slot.rect.intersect(clip) else {
                return Ok(());
            };
            inter
        }
        None => slot.rect,
    };
    if !is_valid_rect(visible) {
        return Ok(());
    }
    let (w, h) = (width as usize, height as usize);
    let rx0 = (visible.x.max(0.0).floor() as usize).min(w);
    let ry0 = (visible.y.max(0.0).floor() as usize).min(h);
    let rx1 = ((visible.x + visible.width).max(0.0).ceil() as usize).min(w);
    let ry1 = ((visible.y + visible.height).max(0.0).ceil() as usize).min(h);
    if rx1 <= rx0 || ry1 <= ry0 {
        return Ok(());
    }
    let radii = [slot.clip_radius; 4];
    for y in ry0..ry1 {
        let py = y as f32 + 0.5;
        for x in rx0..rx1 {
            let px = x as f32 + 0.5;
            if slot
                .occluding_rects
                .iter()
                .any(|occ| rect_contains_point(*occ, px, py))
            {
                continue;
            }
            let cov = rrect_coverage(px, py, slot.rect, radii);
            if cov <= 0.0 {
                continue;
            }
            let off = (y * w + x) * 4;
            let src = &source_rgba[off..off + 4];
            let sa = (f32::from(src[3]) / 255.0) * cov;
            if sa <= 0.0 {
                continue;
            }
            let da = f32::from(dst[off + 3]) / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            let inv = 1.0 - sa;
            for c in 0..3 {
                let s = f32::from(src[c]) * sa;
                let d = f32::from(dst[off + c]) * da * inv;
                dst[off + c] = ((s + d) / out_a).round().clamp(0.0, 255.0) as u8;
            }
            dst[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GPU 共享辅助(SPEC-03-R1.2)
// ---------------------------------------------------------------------------

#[cfg(feature = "gpu")]
pub(crate) fn create_wgpu_instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: crate::gpu::selected_backends(true, cfg!(target_arch = "wasm32")),
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
    })
}

/// Requests a headless `wgpu::Adapter` on `crate::gpu::selected_backends`, retrying with
/// `force_fallback_adapter: true` so software adapters (WARP / Lavapipe) are discovered.
/// Returns the primary `RequestAdapterError` if both attempts fail.
#[cfg(feature = "gpu")]
pub(crate) fn request_adapter_with_fallback(
    instance: &wgpu::Instance,
) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    let primary = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
    }));
    match primary {
        Ok(adapter) => Ok(adapter),
        Err(primary_err) => {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
            .map_err(|_| primary_err)
        }
    }
}

/// Strict test helper (SPEC-V4-01-R1): returns a hardware or software `wgpu::Adapter`
/// or panics with actionable diagnostics naming `test_name`.
#[cfg(all(test, feature = "gpu"))]
pub(crate) fn assert_gpu_adapter_available(test_name: &str) -> wgpu::Adapter {
    let instance = create_wgpu_instance();
    request_adapter_with_fallback(&instance).unwrap_or_else(|err| {
        panic!(
            "GPU test '{test_name}' requires a hardware or software wgpu adapter \
             (Metal/DX12+WARP/Vulkan+Lavapipe), but none was found: {err}"
        )
    })
}

/// Strict test helper (SPEC-V4-01-R1): obtains `(adapter, device, queue)` for GPU tests
/// using default features/limits or panics with adapter info diagnostics.
#[cfg(all(test, feature = "gpu"))]
pub(crate) fn require_test_device(test_name: &str) -> (wgpu::Adapter, wgpu::Device, wgpu::Queue) {
    let adapter = assert_gpu_adapter_available(test_name);
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("forma-test-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .unwrap_or_else(|err| {
        panic!("GPU test '{test_name}' failed to request device on adapter {info:?}: {err}")
    });
    (adapter, device, queue)
}

#[cfg(feature = "gpu")]
pub(crate) fn init_vello_renderer(
    device: &wgpu::Device,
    extension: &str,
) -> Result<vello::Renderer, forma_kernel::FormaError> {
    vello::Renderer::new(
        device,
        vello::RendererOptions {
            antialiasing_support: vello::AaSupport {
                area: true,
                msaa8: false,
                msaa16: false,
            },
            ..vello::RendererOptions::default()
        },
    )
    .map_err(|e| forma_kernel::FormaError::CapabilityDenied {
        extension: String::from(extension),
        reason: format!("renderer init failed: {e}"),
    })
}

/// 校验字体字节头与 TTC 索引边界,防止底层 `skrifa::FontRef::from_index` unwrap panic。
pub(crate) fn is_valid_font_bytes(bytes: &[u8], font_index: u32) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    let tag = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if &tag == b"ttcf" {
        let num_fonts = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let Some(entry_end) = 12usize.checked_add((num_fonts as usize).saturating_mul(4)) else {
            return false;
        };
        if font_index >= num_fonts || bytes.len() < entry_end {
            return false;
        }
        let off_pos = 12 + (font_index as usize) * 4;
        let sub_off = u32::from_be_bytes([
            bytes[off_pos],
            bytes[off_pos + 1],
            bytes[off_pos + 2],
            bytes[off_pos + 3],
        ]) as usize;
        return is_valid_sfnt_offset_table(bytes, sub_off);
    }
    font_index == 0 && is_valid_sfnt_offset_table(bytes, 0)
}

fn is_valid_sfnt_offset_table(file_bytes: &[u8], header_off: usize) -> bool {
    let Some(header_end) = header_off.checked_add(12) else {
        return false;
    };
    let Some(header) = file_bytes.get(header_off..header_end) else {
        return false;
    };
    let tag = [header[0], header[1], header[2], header[3]];
    let valid_sfnt = matches!(&tag, b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1");
    if !valid_sfnt {
        return false;
    }
    let num_tables = u16::from_be_bytes([header[4], header[5]]) as usize;
    let dir_end = match num_tables
        .checked_mul(16)
        .and_then(|n| n.checked_add(header_end))
    {
        Some(end) if end <= file_bytes.len() => end,
        _ => return false,
    };
    let mut i = header_end;
    while i < dir_end {
        // SFNT table offsets in a TTC are measured from the start of the TTC file.
        let off = u32::from_be_bytes([
            file_bytes[i + 8],
            file_bytes[i + 9],
            file_bytes[i + 10],
            file_bytes[i + 11],
        ]) as usize;
        let len = u32::from_be_bytes([
            file_bytes[i + 12],
            file_bytes[i + 13],
            file_bytes[i + 14],
            file_bytes[i + 15],
        ]) as usize;
        match off.checked_add(len) {
            Some(end) if end <= file_bytes.len() => {}
            _ => return false,
        }
        i += 16;
    }
    true
}

/// 将归一化浮点轴坐标转为 `glifo`/`vello` 共用的 F2Dot14 `i16`。
#[inline]
pub(crate) fn to_normalized_coords(variations: &[(u32, f32)]) -> Vec<i16> {
    if variations.is_empty() {
        return Vec::new();
    }
    variations
        .iter()
        .map(|&(_, v)| {
            let clamped = if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            (clamped * 16_384.0).round() as i16
        })
        .collect()
}

/// Shared WGSL color-space transfer & gamut conversion helpers (`SPEC-V5-06-R2`).
#[cfg(feature = "gpu")]
pub(crate) const COLOR_MATH_WGSL: &str = r#"
fn srgb_to_linear_ch(c: f32) -> f32 {
    let a = abs(c);
    let v = select(pow((a + 0.055) / 1.055, 2.4), a / 12.92, a <= 0.04045);
    return select(v, -v, c < 0.0);
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let a = abs(c);
    let v = select(1.055 * pow(a, 1.0 / 2.4) - 0.055, a * 12.92, a <= 0.0031308);
    return select(v, -v, c < 0.0);
}

fn srgb_to_linear3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(srgb_to_linear_ch(c.x), srgb_to_linear_ch(c.y), srgb_to_linear_ch(c.z));
}

fn linear_to_srgb3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(linear_to_srgb_ch(c.x), linear_to_srgb_ch(c.y), linear_to_srgb_ch(c.z));
}

fn linear_srgb_to_linear_p3(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.8224621 * rgb.x + 0.1775380 * rgb.y,
        0.0331941 * rgb.x + 0.9668058 * rgb.y,
        0.0170827 * rgb.x + 0.0723974 * rgb.y + 0.9105199 * rgb.z,
    );
}

fn linear_p3_to_linear_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.2249401 * rgb.x - 0.2249401 * rgb.y,
        -0.0420569 * rgb.x + 1.0420569 * rgb.y,
        -0.0196376 * rgb.x - 0.0786361 * rgb.y + 1.0982737 * rgb.z,
    );
}
"#;

/// Convert IEEE-754 binary16 bits to `f32` without extra crate dependencies.
#[cfg(feature = "gpu")]
#[inline]
pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x03ff);
    let f_bits = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e = 127i32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            (sign << 31) | ((e as u32) << 23) | ((m & 0x03ff) << 13)
        }
    } else if exp == 0x1f {
        (sign << 31) | (0xff << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(f_bits)
}

/// Bytes per pixel for Forma-supported color target formats.
#[cfg(feature = "gpu")]
#[inline]
pub(crate) fn texture_format_bpp(format: wgpu::TextureFormat) -> u32 {
    match format {
        wgpu::TextureFormat::Rgba16Float => 8,
        _ => 4,
    }
}

/// Overflow-safe resident byte footprint for a 2D texture of `format`.
#[cfg(feature = "gpu")]
#[inline]
pub(crate) fn texture_bytes(width: u32, height: u32, format: wgpu::TextureFormat) -> usize {
    let bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(u64::from(texture_format_bpp(format)));
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// Sample WCAG relative luminance stats from extended-linear Display P3 `f32` RGBA pixels.
#[cfg(feature = "gpu")]
pub(crate) fn sample_luminance_stats_rgba_f32(
    rgba: &[f32],
    width: u32,
    height: u32,
    region: Rect,
) -> Option<LuminanceStats> {
    let x0 = region.x.max(0.0) as u32;
    let y0 = region.y.max(0.0) as u32;
    let x1 = ((region.x + region.width).max(0.0) as u32).min(width);
    let y1 = ((region.y + region.height).max(0.0) as u32).min(height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for y in y0..y1 {
        for x in x0..x1 {
            let off = ((y * width + x) * 4) as usize;
            let px = rgba.get(off..off + 4)?;
            let a = px[3];
            let (r, g, b) = if a > 0.0 && a < 1.0 {
                (px[0] / a, px[1] / a, px[2] / a)
            } else if a <= 0.0 {
                (0.0, 0.0, 0.0)
            } else {
                (px[0], px[1], px[2])
            };
            // Display P3 D65 luminance row; clamp floor at 0.0 so negative lobes don't invert contrast.
            let lum = (0.228_974_6 * r + 0.691_738_5 * g + 0.079_286_9 * b).max(0.0);
            sum += lum;
            count += 1;
            min = min.min(lum);
            max = max.max(lum);
        }
    }
    if count == 0 {
        return None;
    }
    let mean = sum / count as f32;
    let contrast = if max > min {
        (max + 0.05) / (min + 0.05)
    } else {
        1.0
    };
    Some(LuminanceStats { mean, contrast })
}

/// 创建指定格式的离屏纹理（仅 `Rgba8Unorm` 请求 `STORAGE_BINDING` 以兼容 `vello 0.9.0`；
/// `Rgba16Float` 仅请求渲染/采样/拷贝标志以兼容受限适配器）。
#[cfg(feature = "gpu")]
pub(crate) fn create_offscreen_texture_with_format(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::Texture {
    let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    if format == wgpu::TextureFormat::Rgba8Unorm {
        usage |= wgpu::TextureUsages::STORAGE_BINDING;
    }
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// 创建离屏纹理(Rgba8Unorm,STORAGE_BINDING | TEXTURE_BINDING | RENDER_ATTACHMENT | COPY_SRC | COPY_DST)。
#[cfg(feature = "gpu")]
pub(crate) fn create_offscreen_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    label: &str,
) -> wgpu::Texture {
    create_offscreen_texture_with_format(
        device,
        width,
        height,
        wgpu::TextureFormat::Rgba8Unorm,
        label,
    )
}

#[cfg(feature = "gpu")]
pub(crate) fn create_readback_buffer_with_bpp(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    bpp: u32,
    label: &str,
) -> wgpu::Buffer {
    let bytes_per_row = (width * bpp).next_multiple_of(256);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: u64::from(bytes_per_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

#[cfg(all(test, feature = "gpu"))]
pub(crate) fn create_readback_buffer(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    label: &str,
) -> wgpu::Buffer {
    create_readback_buffer_with_bpp(device, width, height, 4, label)
}

/// 将任意 `bpp` 字节/像素纹理拷入 `staging` 并同步回读去对齐填充的原始字节。
#[cfg(feature = "gpu")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn readback_texture_raw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bpp: u32,
    staging: &wgpu::Buffer,
    extension: &str,
) -> Result<Vec<u8>, forma_kernel::FormaError> {
    use forma_kernel::FormaError;
    use std::sync::mpsc;

    let bytes_per_row = (width * bpp).next_multiple_of(256);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("forma-gpu-readback-copy"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    rx.recv()
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from(extension),
            reason: format!("map channel closed: {e}"),
        })?
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from(extension),
            reason: format!("map failed: {e}"),
        })?;

    // MappedRange 必须在 unmap 之前 drop(wgpu 29 约束)。
    let row_bytes = (width * bpp) as usize;
    let mut out = Vec::with_capacity(row_bytes * height as usize);
    {
        let data = staging.slice(..).get_mapped_range();
        for y in 0..height {
            let start = (y * bytes_per_row) as usize;
            out.extend_from_slice(&data[start..start + row_bytes]);
        }
    }
    staging.unmap();
    Ok(out)
}

/// 将 `Rgba8Unorm` 纹理拷入 `staging` 并同步回读去对齐填充的 RGBA8 像素。
#[cfg(feature = "gpu")]
pub(crate) fn readback_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    staging: &wgpu::Buffer,
    extension: &str,
) -> Result<Vec<u8>, forma_kernel::FormaError> {
    readback_texture_raw(device, queue, texture, width, height, 4, staging, extension)
}

#[cfg(test)]
mod tests {
    use super::is_valid_font_bytes;

    #[test]
    fn ttc_validation_checks_table_offsets_against_full_file_len() {
        // Layout: [0..12] ttcf header, [12..16] offset[0]=16, [16..28] sfnt header (1 table),
        // [28..44] table entry pointing at [44..48] (off=44 > file_len - sub_off = 32).
        let mut ttc = vec![0u8; 48];
        ttc[0..4].copy_from_slice(b"ttcf");
        ttc[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        ttc[8..12].copy_from_slice(&1u32.to_be_bytes());
        ttc[12..16].copy_from_slice(&16u32.to_be_bytes());
        ttc[16..20].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        ttc[20..22].copy_from_slice(&1u16.to_be_bytes());
        ttc[28..32].copy_from_slice(b"head");
        ttc[36..40].copy_from_slice(&44u32.to_be_bytes());
        ttc[40..44].copy_from_slice(&4u32.to_be_bytes());
        assert!(is_valid_font_bytes(&ttc, 0));

        // Exceeding total file length by 1 byte must be rejected.
        ttc[40..44].copy_from_slice(&5u32.to_be_bytes());
        assert!(!is_valid_font_bytes(&ttc, 0));
    }
}
