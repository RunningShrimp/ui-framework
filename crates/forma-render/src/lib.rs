//! Vello CPU 无头渲染后端(ADR-003/ADR-005):`RenderBackend` §5.2 契约的
//! 纯 Rust CPU 光栅实现,产物为确定性 RGBA8 像素(CI 截图 / AI 视觉断言)。
//!
//! 只做「已录制场景帧 → 像素」一件事:不依赖窗口、GPU 或平台 API,满足
//! 总纲 §4.5「无 GPU 环境下的确定性渲染」与 ADR-005 的依赖收口。

pub(crate) mod common;
pub mod ladder;

// ADR-011:GPU 后端(Level 0/1 执行体),仅 `gpu` 特性编译。
#[cfg(feature = "gpu")]
pub mod gpu;

// ADR-011 M5:窗口呈现后端(vello offscreen→copy→present)。
#[cfg(feature = "gpu")]
pub mod gpu_window;

#[cfg(feature = "gpu")]
pub use gpu_window::{GpuSurfaceSource, GpuWindowBackend};

use std::sync::Arc;

use forma_kernel::{
    BackendKind, FormaError, FrameStats, ImageFit, LuminanceStats, Paint, PixelBuffer,
    RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities, SceneItem,
};
use vello_cpu::{
    ImageSource, Pixmap, RenderContext, RenderMode, Resources, TargetInit,
    color::{AlphaColor, PremulRgba8},
    kurbo::{Affine, Stroke as KurboStroke},
    peniko::{Blob, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageSampler},
};

/// Vello CPU 无头后端。
#[derive(Debug)]
pub struct CpuBackend {
    width: u16,
    height: u16,
    pixmap: Pixmap,
    frames: u64,
}

impl CpuBackend {
    /// 创建指定尺寸的后端(像素为设备像素,§5.2 着色回读契约)。
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            pixmap: Pixmap::new(width, height),
            frames: 0,
        }
    }

    /// 调整画布尺寸(窗口 resize 时重录)。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.pixmap = Pixmap::new(width, height);
    }

    /// 画布宽(像素)。
    pub fn width(&self) -> u16 {
        self.width
    }

    /// 画布高(像素)。
    pub fn height(&self) -> u16 {
        self.height
    }

    /// 已渲染帧数。
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 将 `Paint` 应用到 `RenderContext`;若完全透明或无有效色标返回 `false`。
    fn apply_paint(ctx: &mut RenderContext, paint: &Paint) -> bool {
        match paint {
            Paint::Solid(rgba) => {
                if rgba[3] == 0 {
                    return false;
                }
                ctx.set_paint(common::to_color(*rgba));
                true
            }
            Paint::LinearGradient { .. } | Paint::RadialGradient { .. } => {
                let Some(gradient) = common::build_peniko_gradient(paint) else {
                    return false;
                };
                ctx.set_paint(gradient);
                true
            }
        }
    }

    /// 绘制单条非模糊/非层切换场景项;返回是否实际产生一次绘制调用。
    fn paint_item(ctx: &mut RenderContext, item: &SceneItem) -> bool {
        match item {
            SceneItem::Rect { rect, rgba, clip } => {
                if !common::is_valid_rect(*rect) || rgba[3] == 0 {
                    return false;
                }
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                ctx.set_paint(common::to_color(*rgba));
                ctx.fill_rect(&common::to_kurbo_rect(*rect));
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                true
            }
            SceneItem::Path { path, rgba, clip } => {
                if rgba[3] == 0 || path.is_empty() {
                    return false;
                }
                let bez = common::bez_path_from_commands(path);
                if bez.is_empty() {
                    return false;
                }
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                ctx.set_paint(common::to_color(*rgba));
                ctx.fill_path(&bez);
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                true
            }
            SceneItem::RoundedRect {
                rect,
                radii,
                fill,
                border,
                clip,
            } => {
                if !common::is_valid_rect(*rect) {
                    return false;
                }
                let path = common::rounded_rect_path(*rect, *radii);
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                let mut drew = false;
                if Self::apply_paint(ctx, fill) {
                    ctx.fill_path(&path);
                    drew = true;
                }
                if let Some(stroke) = border
                    && stroke.width.is_finite()
                    && stroke.width > 0.0
                    && stroke.color[3] > 0
                {
                    ctx.set_paint(common::to_color(stroke.color));
                    ctx.set_stroke(KurboStroke::new(f64::from(stroke.width)));
                    ctx.stroke_path(&path);
                    drew = true;
                }
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                drew
            }
            SceneItem::BoxShadow {
                rect,
                radii,
                color,
                blur,
                spread,
                offset,
                clip,
            } => {
                if color[3] == 0 {
                    return false;
                }
                let Some((shadow_rect, radius, std_dev)) =
                    common::shadow_geometry(*rect, *radii, *blur, *spread, *offset)
                else {
                    return false;
                };
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                ctx.set_paint(common::to_color(*color));
                if std_dev <= 0.01 {
                    let path = common::rounded_rect_path(shadow_rect, [radius as f32; 4]);
                    ctx.fill_path(&path);
                } else {
                    ctx.fill_blurred_rounded_rect(
                        &common::to_kurbo_rect(shadow_rect),
                        radius as f32,
                        std_dev,
                    );
                }
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                true
            }
            SceneItem::Image {
                rect,
                image,
                fit,
                radii,
                clip,
            } => {
                if !common::is_valid_image(image)
                    || image.width > u32::from(u16::MAX)
                    || image.height > u32::from(u16::MAX)
                {
                    return false;
                }
                let Some((draw_rect, transform)) =
                    common::compute_image_placement(*rect, image.width, image.height, *fit)
                else {
                    return false;
                };
                let img_data = ImageData {
                    data: Blob::new(Arc::new(image.rgba.clone())),
                    format: ImageFormat::Rgba8,
                    alpha_type: ImageAlphaType::Alpha,
                    width: image.width,
                    height: image.height,
                };
                let source = ImageSource::from_peniko_image_data(&img_data);
                let brush = ImageBrush {
                    image: source,
                    sampler: ImageSampler::default(),
                };
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                let rounded = common::has_nonzero_radius(*radii);
                if rounded {
                    let path = common::rounded_rect_path(*rect, *radii);
                    ctx.push_clip_path(&path);
                } else if *fit == ImageFit::Cover {
                    ctx.push_clip_rect(&common::to_kurbo_rect(*rect));
                }
                ctx.set_paint(brush);
                ctx.set_paint_transform(transform);
                ctx.fill_rect(&common::to_kurbo_rect(draw_rect));
                ctx.reset_paint_transform();
                if rounded || *fit == ImageFit::Cover {
                    ctx.pop_clip();
                }
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                true
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                tint,
                clip,
                ..
            } => {
                // 嵌套层内的回退路径:仅绘制着色圆角矩形,避免破坏开放的层栈。
                if !common::is_valid_rect(*rect) || tint[3] == 0 {
                    return false;
                }
                let clip_rect = clip.map(common::to_kurbo_rect);
                if let Some(clip_rect) = clip_rect {
                    ctx.push_clip_rect(&clip_rect);
                }
                let path = common::rounded_rect_path(*rect, *radii);
                ctx.set_paint(common::to_color(*tint));
                ctx.fill_path(&path);
                if clip_rect.is_some() {
                    ctx.pop_clip();
                }
                true
            }
            SceneItem::PushLayer { .. } | SceneItem::PopLayer => false,
        }
    }

    fn flush_segment(
        &mut self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        rendered_any: &mut bool,
    ) {
        ctx.flush();
        let target_init = if *rendered_any {
            TargetInit::SrcOver
        } else {
            TargetInit::Clear(AlphaColor::TRANSPARENT)
        };
        let settings = vello_cpu::RasterizerSettings {
            render_mode: RenderMode::OptimizeSpeed,
            target_init,
            pixel_format: vello_cpu::PixelFormat::Rgba8,
            offset: (0, 0),
        };
        ctx.render_with(&mut self.pixmap, resources, settings);
        *rendered_any = true;
    }

    fn draw(&mut self, frame: &RecordedSceneFrame) -> u32 {
        let mut ctx = RenderContext::new(self.width, self.height);
        let mut resources = Resources::new();
        let mut transform_stack: Vec<Affine> = Vec::new();
        let mut draw_calls = 0u32;
        let mut rendered_any = false;

        for item in &frame.items {
            match item {
                SceneItem::PushLayer {
                    clip,
                    opacity,
                    transform,
                } => {
                    let prev = *ctx.transform();
                    transform_stack.push(prev);
                    let next = prev * Affine::new(transform.0);
                    ctx.set_transform(next);
                    ctx.set_fill_rule(Fill::NonZero);
                    let clip_path = clip.map(|rc| common::rounded_rect_path(rc.rect, rc.radii));
                    let alpha = if opacity.is_finite() {
                        opacity.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    ctx.push_layer(clip_path.as_ref(), None, Some(alpha), None, None);
                }
                SceneItem::PopLayer => {
                    if let Some(prev) = transform_stack.pop() {
                        ctx.pop_layer();
                        ctx.set_transform(prev);
                    }
                }
                SceneItem::BackdropBlur {
                    rect,
                    radii,
                    sigma,
                    tint,
                    clip,
                } if transform_stack.is_empty() => {
                    if !common::is_valid_rect(*rect) {
                        continue;
                    }
                    self.flush_segment(&mut ctx, &mut resources, &mut rendered_any);
                    apply_backdrop_blur(&mut self.pixmap, *rect, *radii, *sigma, *tint, *clip);
                    ctx.reset();
                    draw_calls = draw_calls.saturating_add(1);
                }
                other => {
                    if Self::paint_item(&mut ctx, other) {
                        draw_calls = draw_calls.saturating_add(1);
                    }
                }
            }
        }
        // 收敛未配对的 PushLayer,避免底层断言失败。
        while transform_stack.pop().is_some() {
            ctx.pop_layer();
        }
        if !rendered_any || !frame.items.is_empty() {
            self.flush_segment(&mut ctx, &mut resources, &mut rendered_any);
        }
        draw_calls
    }

    /// 按脏矩形局部重绘(§4.5):逐区光栅化后把像素块复制回主画布。
    ///
    /// 结果必须与 [`Self::draw`] 的整帧输出逐字节一致:每个脏区重建同尺寸
    /// `RenderContext` 并施加平移变换,只绘制「包围盒∩裁剪」与脏区相交的项。
    /// 若帧含合成层或 `BackdropBlur`,直接回退整帧重绘以保持 100% 确定一致。
    fn draw_damaged(&mut self, frame: &RecordedSceneFrame, damage: &[Rect]) -> u32 {
        let has_layer_or_blur = frame.items.iter().any(|item| {
            matches!(
                item,
                SceneItem::PushLayer { .. } | SceneItem::PopLayer | SceneItem::BackdropBlur { .. }
            )
        });
        if has_layer_or_blur {
            return self.draw(frame);
        }
        let mut regions: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(damage.len());
        for r in damage {
            let x0 = (r.x.max(0.0).floor() as usize).min(usize::from(self.width));
            let y0 = (r.y.max(0.0).floor() as usize).min(usize::from(self.height));
            let x1 = ((r.x + r.width).max(0.0).ceil() as usize).min(usize::from(self.width));
            let y1 = ((r.y + r.height).max(0.0).ceil() as usize).min(usize::from(self.height));
            if x1 > x0 && y1 > y0 {
                regions.push((x0, y0, x1, y1));
            }
        }
        // 脏区覆盖面过半或块数过多时,逐块光栅化的固定开销超过收益,退化为整帧。
        let viewport_area = u64::from(self.width) * u64::from(self.height);
        let dirty_area: u64 = regions
            .iter()
            .map(|&(x0, y0, x1, y1)| (x1 - x0) as u64 * (y1 - y0) as u64)
            .sum();
        if regions.is_empty() || dirty_area * 2 >= viewport_area || regions.len() > 32 {
            return self.draw(frame);
        }
        let mut draw_calls = 0u32;
        for &(x0, y0, x1, y1) in &regions {
            let rw = (x1 - x0) as u16;
            let rh = (y1 - y0) as u16;
            let mut region = Pixmap::new(rw, rh);
            let mut ctx = RenderContext::new(rw, rh);
            ctx.set_transform(Affine::translate((
                -f64::from(x0 as u32),
                -f64::from(y0 as u32),
            )));
            for item in &frame.items {
                if !item_intersects(item, x0, y0, x1, y1) {
                    continue;
                }
                if Self::paint_item(&mut ctx, item) {
                    draw_calls = draw_calls.saturating_add(1);
                }
            }
            ctx.flush();
            let mut resources = Resources::new();
            ctx.render(&mut region, &mut resources);
            let src = region.data();
            let dst = self.pixmap.data_mut();
            let dst_width = usize::from(self.width);
            let rw = usize::from(rw);
            for row in 0..usize::from(rh) {
                let src_start = row * rw;
                let dst_start = (y0 + row) * dst_width + x0;
                dst[dst_start..dst_start + rw].copy_from_slice(&src[src_start..src_start + rw]);
            }
        }
        draw_calls
    }
}

/// 确定性三遍可分离盒式模糊 + 着色叠加(SPEC-03-R1 CPU `BackdropBlur` 实现)。
fn apply_backdrop_blur(
    pixmap: &mut Pixmap,
    rect: Rect,
    radii: [f32; 4],
    sigma: f32,
    tint: [u8; 4],
    clip: Option<Rect>,
) {
    let w = usize::from(pixmap.width());
    let h = usize::from(pixmap.height());
    if w == 0 || h == 0 {
        return;
    }
    let effective = match clip {
        Some(c) => match rect.intersect(c) {
            Some(r) => r,
            None => return,
        },
        None => rect,
    };
    let rx0 = (effective.x.max(0.0).floor() as usize).min(w);
    let ry0 = (effective.y.max(0.0).floor() as usize).min(h);
    let rx1 = ((effective.x + effective.width).max(0.0).ceil() as usize).min(w);
    let ry1 = ((effective.y + effective.height).max(0.0).ceil() as usize).min(h);
    if rx1 <= rx0 || ry1 <= ry0 {
        return;
    }
    let radius = if sigma.is_finite() && sigma > 0.0 {
        (sigma.ceil() as usize).clamp(1, 24)
    } else {
        0
    };
    let src_data = pixmap.data();
    let pad = radius.saturating_mul(3);
    let px0 = rx0.saturating_sub(pad);
    let py0 = ry0.saturating_sub(pad);
    let px1 = (rx1 + pad).min(w);
    let py1 = (ry1 + pad).min(h);
    let bw = px1 - px0;
    let bh = py1 - py0;

    let mut cur: Vec<[u8; 4]> = Vec::with_capacity(bw * bh);
    for y in py0..py1 {
        for x in px0..px1 {
            let p = src_data[y * w + x];
            cur.push([p.r, p.g, p.b, p.a]);
        }
    }
    if radius > 0 {
        let mut tmp = vec![[0u8; 4]; bw * bh];
        for _ in 0..3 {
            box_blur_h(&cur, &mut tmp, bw, bh, radius);
            box_blur_v(&tmp, &mut cur, bw, bh, radius);
        }
    }
    let tint_a = f32::from(tint[3]) / 255.0;
    let tint_pm = [
        f32::from(tint[0]) * tint_a,
        f32::from(tint[1]) * tint_a,
        f32::from(tint[2]) * tint_a,
        f32::from(tint[3]),
    ];
    let dst_data = pixmap.data_mut();
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let cov = rrect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radii);
            if cov <= 0.0 {
                continue;
            }
            let b = cur[(y - py0) * bw + (x - px0)];
            // 先将着色层 src-over 叠加到模糊像素上,再按圆角覆盖率写入目标。
            let out_r = tint_pm[0] + f32::from(b[0]) * (1.0 - tint_a);
            let out_g = tint_pm[1] + f32::from(b[1]) * (1.0 - tint_a);
            let out_b = tint_pm[2] + f32::from(b[2]) * (1.0 - tint_a);
            let out_a = tint_pm[3] + f32::from(b[3]) * (1.0 - tint_a);
            let orig = dst_data[y * w + x];
            let inv = 1.0 - cov;
            dst_data[y * w + x] = PremulRgba8 {
                r: (out_r * cov + f32::from(orig.r) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                g: (out_g * cov + f32::from(orig.g) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                b: (out_b * cov + f32::from(orig.b) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                a: (out_a * cov + f32::from(orig.a) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            };
        }
    }
}

fn box_blur_h(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
    let win = (radius * 2 + 1) as u32;
    let half = win / 2;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = [0u32; 4];
            let x_start = x.saturating_sub(radius);
            let x_end = (x + radius).min(w - 1);
            let left_pad = radius.saturating_sub(x) as u32;
            let right_pad = (x + radius).saturating_sub(w - 1) as u32;
            let p_left = src[row];
            let p_right = src[row + w - 1];
            for ch in 0..4 {
                acc[ch] += u32::from(p_left[ch]) * left_pad + u32::from(p_right[ch]) * right_pad;
            }
            for ix in x_start..=x_end {
                let p = src[row + ix];
                for ch in 0..4 {
                    acc[ch] += u32::from(p[ch]);
                }
            }
            dst[row + x] = [
                ((acc[0] + half) / win).min(255) as u8,
                ((acc[1] + half) / win).min(255) as u8,
                ((acc[2] + half) / win).min(255) as u8,
                ((acc[3] + half) / win).min(255) as u8,
            ];
        }
    }
}

fn box_blur_v(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
    let win = (radius * 2 + 1) as u32;
    let half = win / 2;
    for y in 0..h {
        let y_start = y.saturating_sub(radius);
        let y_end = (y + radius).min(h - 1);
        let top_pad = radius.saturating_sub(y) as u32;
        let bot_pad = (y + radius).saturating_sub(h - 1) as u32;
        for x in 0..w {
            let mut acc = [0u32; 4];
            let p_top = src[x];
            let p_bot = src[(h - 1) * w + x];
            for ch in 0..4 {
                acc[ch] += u32::from(p_top[ch]) * top_pad + u32::from(p_bot[ch]) * bot_pad;
            }
            for iy in y_start..=y_end {
                let p = src[iy * w + x];
                for ch in 0..4 {
                    acc[ch] += u32::from(p[ch]);
                }
            }
            dst[y * w + x] = [
                ((acc[0] + half) / win).min(255) as u8,
                ((acc[1] + half) / win).min(255) as u8,
                ((acc[2] + half) / win).min(255) as u8,
                ((acc[3] + half) / win).min(255) as u8,
            ];
        }
    }
}

/// 圆角矩形解析符号距离覆盖率 `[0.0, 1.0]`(带 1px 抗锯齿过渡)。
fn rrect_coverage(px: f32, py: f32, rect: Rect, radii: [f32; 4]) -> f32 {
    let half_w = rect.width * 0.5;
    let half_h = rect.height * 0.5;
    let qx = px - (rect.x + half_w);
    let qy = py - (rect.y + half_h);
    let max_r = half_w.min(half_h).max(0.0);
    // 顺时针: [tl, tr, br, bl]。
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

/// 场景项是否与给定像素区域相交(R-M5:局部重绘的项筛选)。
fn item_intersects(item: &SceneItem, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
    let Some((rect, clip)) = common::scene_item_region(item) else {
        return true;
    };
    let Some(bounds) = clip.map_or(Some(rect), |c| rect.intersect(c)) else {
        return false;
    };
    let (x0f, y0f, x1f, y1f) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    bounds.x < x1f
        && bounds.x + bounds.width > x0f
        && bounds.y < y1f
        && bounds.y + bounds.height > y0f
}

impl RenderBackend for CpuBackend {
    fn backend_kind(&self) -> BackendKind {
        BackendKind::VelloCpuHeadless
    }

    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities {
            supports_readback: true,
            max_layers: 32,
        }
    }

    fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
        self.submit_frame_damaged(frame, &[])
    }

    fn submit_frame_damaged(
        &mut self,
        frame: &RecordedSceneFrame,
        damage: &[Rect],
    ) -> Result<FrameStats, FormaError> {
        // 浏览器裸 wasm 没有 std 单调时钟，光栅耗时不可测时记 0。
        let start = (!cfg!(all(target_family = "wasm", target_os = "unknown")))
            .then(std::time::Instant::now);
        let draw_calls = if damage.is_empty() {
            self.draw(frame)
        } else {
            self.draw_damaged(frame, damage)
        };
        self.frames += 1;
        Ok(FrameStats {
            raster_time_ns: start.map_or(0, |t| {
                u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX)
            }),
            draw_calls,
            gpu_time_ns: 0,
        })
    }

    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        let (x0, y0, x1, y1) = match region {
            None => (0u32, 0u32, u32::from(self.width), u32::from(self.height)),
            Some(r) => {
                let x0 = r.x.max(0.0) as u32;
                let y0 = r.y.max(0.0) as u32;
                let x1 = (r.x + r.width).max(0.0) as u32;
                let y1 = (r.y + r.height).max(0.0) as u32;
                (
                    x0.min(u32::from(self.width)),
                    y0.min(u32::from(self.height)),
                    x1.min(u32::from(self.width)),
                    y1.min(u32::from(self.height)),
                )
            }
        };
        let width = x1.saturating_sub(x0);
        let height = y1.saturating_sub(y0);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            for col in 0..width {
                let px = self
                    .pixmap
                    .data()
                    .get(((y0 + row) * u32::from(self.width) + x0 + col) as usize)
                    .copied()
                    .unwrap_or(PremulRgba8 {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 0,
                    });
                let (r, g, b) = common::unpremultiply(px.r, px.g, px.b, px.a);
                rgba.extend_from_slice(&[r, g, b, px.a]);
            }
        }
        Ok(PixelBuffer {
            width,
            height,
            rgba,
        })
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        self.resize(width, height);
    }

    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats> {
        let w = u32::from(self.width);
        let h = u32::from(self.height);
        let mut rgba = Vec::with_capacity(self.pixmap.data().len() * 4);
        for px in self.pixmap.data() {
            let (r, g, b) = common::unpremultiply(px.r, px.g, px.b, px.a);
            rgba.extend_from_slice(&[r, g, b, px.a]);
        }
        common::sample_luminance_stats_rgba(&rgba, w, h, region)
    }
}

/// 把 RGBA8 像素缓冲编码为 PNG 字节(CI 截图/视觉断言共用出口)。
///
/// 编码参数固定(无滤波、非隔行),保证同一样本输出确定性字节。
pub fn encode_png(pixels: &PixelBuffer) -> Result<Vec<u8>, FormaError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, pixels.width, pixels.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| FormaError::InvalidOperation {
            reason: format!("png header: {e}"),
        })?;
    writer
        .write_image_data(&pixels.rgba)
        .map_err(|e| FormaError::InvalidOperation {
            reason: format!("png data: {e}"),
        })?;
    drop(writer);
    Ok(out)
}

/// 环境变量 opt-in 通道:`FORMA_GPU=1`(或 `true`,大小写不敏感)请求 GPU 后端。
/// 其余值与未设置均返回 `false`(ADR-011 M4:默认恒 CPU,保产物逐字节确定性)。
#[must_use]
pub fn gpu_env_requested() -> bool {
    match std::env::var("FORMA_GPU") {
        Ok(v) => parse_gpu_flag(&v),
        Err(_) => false,
    }
}

/// `FORMA_GPU` 值解析(纯函数):`1`/`true`(大小写不敏感)为真,其余为假。
#[must_use]
pub fn parse_gpu_flag(value: &str) -> bool {
    value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true")
}

/// 后端工厂(ADR-011 M4):`prefer_gpu` 且探针可用时尝试 GPU 后端,
/// 无 `gpu` 特性、无适配器或构造失败一律回退 CPU(§6.2 阶梯:尽力上升,失败落 CPU)。
#[must_use]
pub fn make_backend(
    width: u16,
    height: u16,
    prefer_gpu: bool,
) -> Box<dyn forma_kernel::RenderBackend> {
    make_backend_named(width, height, prefer_gpu).0
}

/// `make_backend` 的命名化版本:连同实际使用的后端名一起返回,
/// 供诊断信封如实上报(适配器不可用即落 CPU 名,不谎报 GPU)。
#[must_use]
pub fn make_backend_named(
    width: u16,
    height: u16,
    prefer_gpu: bool,
) -> (Box<dyn forma_kernel::RenderBackend>, &'static str) {
    if cfg!(feature = "gpu") && prefer_gpu {
        #[cfg(feature = "gpu")]
        if let Ok(gpu) = gpu::GpuBackend::new(width, height) {
            return (Box::new(gpu), "vello_gpu_headless");
        }
    }
    (
        Box::new(CpuBackend::new(width, height)),
        "vello_cpu_headless",
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::{Affine2D, ImageBuffer, RoundedClip, Stroke};

    fn pixel_at(buf: &PixelBuffer, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * buf.width + x) * 4) as usize;
        [
            buf.rgba[i],
            buf.rgba[i + 1],
            buf.rgba[i + 2],
            buf.rgba[i + 3],
        ]
    }

    #[test]
    fn submit_frame_reports_positive_cpu_raster_time() {
        let mut backend = super::CpuBackend::new(8, 8);
        let frame = super::RecordedSceneFrame {
            items: Vec::new(),
            frame_index: 0,
        };
        let stats = super::RenderBackend::submit_frame(&mut backend, &frame).unwrap();
        assert!(stats.raster_time_ns > 0, "CPU 光栅计时应为正(墙钟)");
        assert_eq!(stats.draw_calls, 0);
    }

    // 详设 §7-7:提交一帧红块,回读命中像素为纯红、未绘制区域透明。
    #[test]
    fn submit_frame_paints_rect_deterministically() {
        let mut backend = CpuBackend::new(32, 16);
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                rgba: [255, 0, 0, 255],
                clip: None,
            }],
        };
        let stats = backend.submit_frame(&frame).unwrap();
        assert_eq!(stats.draw_calls, 1);
        let buffer = backend.readback_rgba(None).unwrap();
        assert_eq!((buffer.width, buffer.height), (32, 16));
        assert_eq!(pixel_at(&buffer, 5, 5), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&buffer, 20, 12)[3], 0);
        assert_eq!(backend.frames(), 1);
    }

    // 区域回读裁剪与边界钳制。
    #[test]
    fn readback_region_is_clamped_and_cropped() {
        let mut backend = CpuBackend::new(20, 20);
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 20.0,
                    height: 20.0,
                },
                rgba: [0, 255, 0, 255],
                clip: None,
            }],
        };
        backend.submit_frame(&frame).unwrap();
        let crop = backend
            .readback_rgba(Some(Rect {
                x: 5.0,
                y: 5.0,
                width: 30.0,
                height: 30.0,
            }))
            .unwrap();
        assert_eq!((crop.width, crop.height), (15, 15));
        assert_eq!(crop.rgba[3], 255);
    }

    #[test]
    fn luminance_of_white_is_high_and_of_black_is_low() {
        let mut backend = CpuBackend::new(8, 8);
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 8.0,
                    height: 8.0,
                },
                rgba: [255, 255, 255, 255],
                clip: None,
            }],
        };
        backend.submit_frame(&frame).unwrap();
        let stats = backend
            .sample_luminance_stats(Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 8.0,
            })
            .unwrap();
        assert!(stats.mean > 0.5);
        assert_eq!(stats.contrast, 1.0);
    }

    /// R-M5:按脏区局部重绘与整帧重绘逐字节一致。
    #[test]
    fn damaged_repaint_matches_full_repaint_bytes() {
        let frame = |right: [u8; 4]| RecordedSceneFrame {
            frame_index: 0,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 100.0,
                        height: 100.0,
                    },
                    rgba: [10, 10, 10, 255],
                    clip: None,
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: 50.0,
                        y: 0.0,
                        width: 50.0,
                        height: 100.0,
                    },
                    rgba: right,
                    clip: None,
                },
            ],
        };
        let v1 = frame([0, 255, 0, 255]);
        let v2 = frame([0, 0, 255, 255]);
        let damage = [Rect {
            x: 50.0,
            y: 0.0,
            width: 50.0,
            height: 100.0,
        }];

        let mut incremental = CpuBackend::new(100, 100);
        incremental.submit_frame(&v1).unwrap();
        incremental.submit_frame_damaged(&v2, &damage).unwrap();
        let got = incremental.readback_rgba(None).unwrap();

        let mut full = CpuBackend::new(100, 100);
        full.submit_frame(&v2).unwrap();
        let want = full.readback_rgba(None).unwrap();
        assert_eq!(got, want, "局部重绘结果必须与整帧重绘一致");
    }

    /// SPEC-03-AC1: 每个新 Paint IR 变体在 CpuBackend 中产生非平凡且可区分的像素。
    #[test]
    fn paint_ir_renders_rrect_border_shadow_gradient_image_blur_and_layers() {
        let mut backend = CpuBackend::new(256, 192);

        // 2x2 棋盘图:红、绿、蓝、黄。
        let img = ImageBuffer {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };

        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![
                // 深灰背景,便于观察阴影/模糊/透明度。
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 256.0,
                        height: 192.0,
                    },
                    rgba: [240, 240, 245, 255],
                    clip: None,
                },
                // 1) 圆角矩形 + 线性渐变 + 描边。
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 16.0,
                        y: 16.0,
                        width: 64.0,
                        height: 48.0,
                    },
                    radii: [12.0, 12.0, 12.0, 12.0],
                    fill: Paint::LinearGradient {
                        start: (16.0, 16.0),
                        end: (80.0, 64.0),
                        stops: vec![(0.0, [255, 64, 64, 255]), (1.0, [64, 64, 255, 255])],
                    },
                    border: Some(Stroke {
                        width: 2.0,
                        color: [20, 20, 20, 255],
                    }),
                    clip: None,
                },
                // 2) 圆角矩形 + 径向渐变。
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 96.0,
                        y: 16.0,
                        width: 64.0,
                        height: 48.0,
                    },
                    radii: [10.0, 10.0, 10.0, 10.0],
                    fill: Paint::RadialGradient {
                        center: (128.0, 40.0),
                        radius: 28.0,
                        stops: vec![(0.0, [255, 255, 0, 255]), (1.0, [0, 128, 255, 255])],
                    },
                    border: None,
                    clip: None,
                },
                // 3) 盒阴影。
                SceneItem::BoxShadow {
                    rect: Rect {
                        x: 180.0,
                        y: 20.0,
                        width: 52.0,
                        height: 36.0,
                    },
                    radii: [8.0, 8.0, 8.0, 8.0],
                    color: [0, 0, 0, 160],
                    blur: 10.0,
                    spread: 2.0,
                    offset: (4.0, 4.0),
                    clip: None,
                },
                // 4) 图片(Fill + 圆角裁剪)。
                SceneItem::Image {
                    rect: Rect {
                        x: 16.0,
                        y: 88.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    image: img,
                    fit: ImageFit::Fill,
                    radii: [8.0, 8.0, 8.0, 8.0],
                    clip: None,
                },
                // 5) 背景模糊:先在下方画黑白条纹,再叠加磨砂玻璃。
                SceneItem::Rect {
                    rect: Rect {
                        x: 96.0,
                        y: 88.0,
                        width: 32.0,
                        height: 64.0,
                    },
                    rgba: [0, 0, 0, 255],
                    clip: None,
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: 128.0,
                        y: 88.0,
                        width: 32.0,
                        height: 64.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                },
                SceneItem::BackdropBlur {
                    rect: Rect {
                        x: 104.0,
                        y: 96.0,
                        width: 48.0,
                        height: 48.0,
                    },
                    radii: [8.0, 8.0, 8.0, 8.0],
                    sigma: 4.0,
                    tint: [220, 230, 255, 64],
                    clip: None,
                },
                // 6) 合成层:圆角裁剪 + 0.5 透明度 + 平移变换。
                SceneItem::PushLayer {
                    clip: Some(RoundedClip {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 48.0,
                            height: 48.0,
                        },
                        radii: [16.0, 16.0, 16.0, 16.0],
                    }),
                    opacity: 0.5,
                    transform: Affine2D([1.0, 0.0, 0.0, 1.0, 180.0, 96.0]),
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    rgba: [0, 200, 0, 255],
                    clip: None,
                },
                SceneItem::PopLayer,
            ],
        };
        let stats = backend.submit_frame(&frame).unwrap();
        assert!(stats.draw_calls >= 8);
        let buf = backend.readback_rgba(None).unwrap();

        // 圆角外角仍是背景色,说明圆角真实生效。
        assert_eq!(pixel_at(&buf, 17, 17), [240, 240, 245, 255]);
        // 线性渐变两端颜色明显不同。
        let g_start = pixel_at(&buf, 28, 28);
        let g_end = pixel_at(&buf, 68, 52);
        assert!(g_start[0] > g_start[2] + 80, "start={g_start:?}");
        assert!(g_end[2] > g_end[0] + 80, "end={g_end:?}");
        // 描边像素比内部暗。
        let border_px = pixel_at(&buf, 48, 16);
        assert!(
            border_px[0] < 80 && border_px[2] < 80,
            "border={border_px:?}"
        );

        // 径向渐变中心偏黄,外缘偏蓝。
        let r_center = pixel_at(&buf, 128, 40);
        let r_edge = pixel_at(&buf, 104, 40);
        assert!(
            r_center[0] > 180 && r_center[1] > 180,
            "center={r_center:?}"
        );
        assert!(r_edge[2] > r_edge[0] + 60, "edge={r_edge:?}");

        // 阴影明显暗于背景。
        let shadow_px = pixel_at(&buf, 210, 42);
        assert!(shadow_px[0] < 200, "shadow={shadow_px:?}");

        // 图片四象限正确映射到目标矩形(左上红、右上绿、左下蓝、右下黄)。
        let tl = pixel_at(&buf, 30, 102);
        let tr = pixel_at(&buf, 66, 102);
        let bl = pixel_at(&buf, 30, 138);
        let br = pixel_at(&buf, 66, 138);
        assert!(tl[0] > 200 && tl[1] < 40, "tl={tl:?}");
        assert!(tr[1] > 200 && tr[0] < 40, "tr={tr:?}");
        assert!(bl[2] > 200 && bl[0] < 40, "bl={bl:?}");
        assert!(br[0] > 200 && br[1] > 200 && br[2] < 40, "br={br:?}");

        // 背景模糊边界 x=128 附近应被平滑成中间灰,而非硬跳 0->255。
        let blur_mid = pixel_at(&buf, 128, 120);
        assert!(
            blur_mid[0] > 60 && blur_mid[0] < 230,
            "blur edge should mix black and white, got {blur_mid:?}"
        );

        // 合成层:平移到 (180, 96),中心被 0.5 透明绿混合(介于背景 240 和纯绿之间)。
        let layer_center = pixel_at(&buf, 204, 120);
        assert!(
            layer_center[0] > 80 && layer_center[0] < 160 && layer_center[1] > 180,
            "layer_center={layer_center:?}"
        );
        // 裁剪外(右缘 x=235)未被绿色覆盖,圆角左上角 (181, 97) 也未被覆盖。
        assert_eq!(pixel_at(&buf, 235, 120), [240, 240, 245, 255]);
        assert_eq!(pixel_at(&buf, 181, 97), [240, 240, 245, 255]);
    }

    /// SPEC-03-AC2: 非零原点 `(120, 80, 64, 32)` 局部脏区重绘与全帧字节一致。
    #[test]
    fn cpu_and_gpu_damage_copy_nonzero_origin_matches_full_frame() {
        let make_frame = |accent: [u8; 4]| RecordedSceneFrame {
            frame_index: 0,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 240.0,
                        height: 160.0,
                    },
                    rgba: [24, 30, 40, 255],
                    clip: None,
                },
                // 左上角放一个鲜亮参照块,若误从 (0,0) 拷贝会被复制进脏区。
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 32.0,
                    },
                    rgba: [255, 0, 128, 255],
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 120.0,
                        y: 80.0,
                        width: 64.0,
                        height: 32.0,
                    },
                    radii: [6.0, 6.0, 6.0, 6.0],
                    fill: Paint::Solid(accent),
                    border: Some(Stroke {
                        width: 1.5,
                        color: [255, 255, 255, 255],
                    }),
                    clip: None,
                },
            ],
        };
        let damage = [Rect {
            x: 120.0,
            y: 80.0,
            width: 64.0,
            height: 32.0,
        }];
        let v1 = make_frame([40, 160, 80, 255]);
        let v2 = make_frame([40, 120, 240, 255]);

        let mut inc = CpuBackend::new(240, 160);
        inc.submit_frame(&v1).unwrap();
        inc.submit_frame_damaged(&v2, &damage).unwrap();
        let got = inc.readback_rgba(None).unwrap();

        let mut full = CpuBackend::new(240, 160);
        full.submit_frame(&v2).unwrap();
        let want = full.readback_rgba(None).unwrap();
        assert_eq!(got, want, "非零原点局部脏区必须与全帧重绘逐字节一致");

        #[cfg(feature = "gpu")]
        {
            assert_eq!(
                gpu_window::damage_copy_origins(damage[0], 240, 160),
                Some((120, 80, 64, 32))
            );
            let mut scene = vello::Scene::new();
            let draws = gpu::encode_items(&mut scene, &v2.items);
            assert_eq!(draws, 3);
        }
    }
}
