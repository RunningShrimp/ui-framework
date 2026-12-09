//! Vello CPU 无头渲染后端(ADR-003/ADR-005):`RenderBackend` §5.2 契约的
//! 纯 Rust CPU 光栅实现,产物为确定性 RGBA8 像素(CI 截图 / AI 视觉断言)。
//!
//! 只做「已录制场景帧 → 像素」一件事:不依赖窗口、GPU 或平台 API,满足
//! 总纲 §4.5「无 GPU 环境下的确定性渲染」与 ADR-005 的依赖收口。

use forma_kernel::{
    BackendKind, FormaError, FrameStats, LuminanceStats, PathCommand, PixelBuffer,
    RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities, SceneItem,
};
use vello_cpu::{
    Pixmap, RenderContext, Resources,
    kurbo::{BezPath, Rect as KurboRect},
    peniko::Color,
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

    fn draw(&mut self, frame: &RecordedSceneFrame) -> u32 {
        let mut ctx = RenderContext::new(self.width, self.height);
        let mut draw_calls = 0u32;
        for item in &frame.items {
            match item {
                SceneItem::Rect { rect, rgba, clip } => {
                    if rect.width <= 0.0
                        || rect.height <= 0.0
                        || rgba[3] == 0
                        || !rect.x.is_finite()
                        || !rect.y.is_finite()
                    {
                        continue;
                    }
                    let color = Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
                    let r = KurboRect::new(
                        f64::from(rect.x),
                        f64::from(rect.y),
                        f64::from(rect.x + rect.width),
                        f64::from(rect.y + rect.height),
                    );
                    let clip_rect = clip.map(|c| {
                        KurboRect::new(
                            f64::from(c.x),
                            f64::from(c.y),
                            f64::from(c.x + c.width),
                            f64::from(c.y + c.height),
                        )
                    });
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(color);
                    ctx.fill_rect(&r);
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    draw_calls = draw_calls.saturating_add(1);
                }
                SceneItem::Path { path, rgba, clip } => {
                    if rgba[3] == 0 {
                        continue;
                    }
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
                                bez.quad_to(
                                    (f64::from(cx), f64::from(cy)),
                                    (f64::from(x), f64::from(y)),
                                );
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
                    let color = Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
                    let clip_rect = clip.map(|c| {
                        KurboRect::new(
                            f64::from(c.x),
                            f64::from(c.y),
                            f64::from(c.x + c.width),
                            f64::from(c.y + c.height),
                        )
                    });
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(color);
                    ctx.fill_path(&bez);
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    draw_calls = draw_calls.saturating_add(1);
                }
            }
        }
        ctx.flush();
        let mut resources = Resources::new();
        ctx.render(&mut self.pixmap, &mut resources);
        draw_calls
    }
}

impl RenderBackend for CpuBackend {
    fn backend_kind(&self) -> BackendKind {
        BackendKind::VelloCpuHeadless
    }

    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities {
            supports_readback: true,
            max_layers: 1,
        }
    }

    fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
        let draw_calls = self.draw(frame);
        self.frames += 1;
        Ok(FrameStats {
            raster_time_ns: 0,
            draw_calls,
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
                    .unwrap_or(vello_cpu::color::PremulRgba8 {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 0,
                    });
                let (r, g, b) = unpremultiply(px.r, px.g, px.b, px.a);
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
        let x0 = region.x.max(0.0) as u32;
        let y0 = region.y.max(0.0) as u32;
        let x1 = (region.x + region.width).max(0.0) as u32;
        let y1 = (region.y + region.height).max(0.0) as u32;
        let x1 = x1.min(u32::from(self.width));
        let y1 = y1.min(u32::from(self.height));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut sum = 0.0f32;
        let mut count = 0u32;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for row in y0..y1 {
            for col in x0..x1 {
                let px = self
                    .pixmap
                    .data()
                    .get((row * u32::from(self.width) + col) as usize)?;
                let (r, g, b) = unpremultiply(px.r, px.g, px.b, px.a);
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
}

fn unpremultiply(r: u8, g: u8, b: u8, a: u8) -> (u8, u8, u8) {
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

fn luminance(r: u8, g: u8, b: u8) -> f32 {
    let lin = |c: u8| -> f32 {
        let s = f32::from(c) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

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
        let at = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * 32 + x) * 4) as usize;
            [
                buffer.rgba[i],
                buffer.rgba[i + 1],
                buffer.rgba[i + 2],
                buffer.rgba[i + 3],
            ]
        };
        assert_eq!(at(5, 5), [255, 0, 0, 255]);
        assert_eq!(at(20, 12)[3], 0);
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
}
