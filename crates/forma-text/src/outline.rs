//! 字形轮廓提取:把塑形后的字形展开为 kernel 中性 [`Path`](forma_kernel::Path)。
//!
//! 文本层只负责"字形 id → 轮廓命令"(ttf-parser 解析内嵌/系统字体),
//! 渲染语义(填充规则、clip、变换)留给渲染后端;坐标已换算为逻辑像素、
//! 左上原点、y 向下(与 [`PathCommand`](forma_kernel::PathCommand) 契约一致)。
//!
//! 轮廓来源是塑形所用的同一字体 blob(Parley `FontData`),不重复扫描
//! 字体库;`units_per_em` 归一后按 `font_size` 缩放,跨平台逐位一致。

use forma_kernel::{Path, PathCommand};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// 字形轮廓构建器:把字体单位换算为逻辑像素并累加进 [`Path`]。
struct PathBuilder {
    path: Path,
    /// 逻辑像素 / 字体单位。
    scale: f32,
    /// 原点 x(逻辑像素)。
    origin_x: f32,
    /// 原点 y(逻辑像素,基线所在行)。
    origin_y: f32,
}

impl PathBuilder {
    /// 单位坐标 → 逻辑像素(翻转 y:字体 y 向上,画布 y 向下)。
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin_x + x * self.scale,
            self.origin_y - y * self.scale,
        )
    }
}

impl OutlineBuilder for PathBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.px(x, y);
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.px(x, y);
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c1x, c1y) = self.px(x1, y1);
        let (x, y) = self.px(x, y);
        self.path.quad_to(c1x, c1y, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1x, c1y) = self.px(x1, y1);
        let (c2x, c2y) = self.px(x2, y2);
        let (x, y) = self.px(x, y);
        self.path.cubic_to(c1x, c1y, c2x, c2y, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }
}

/// 提取单字形轮廓(`glyph_id` 来自同一字体 blob 的塑形结果)。
///
/// `origin_x/origin_y` 是字形基线起点(逻辑像素);返回 `None` 表示
/// 该 id 在字体中无轮廓(空白字形/缺字),调用方跳过即可。
/// 轮廓命令为空(如纯空白)时也返回 `None`。
pub fn glyph_path(
    face: &Face<'_>,
    glyph_id: u32,
    font_size: f32,
    origin_x: f32,
    origin_y: f32,
) -> Option<Path> {
    let units = f32::from(face.units_per_em());
    if units <= 0.0 || !font_size.is_finite() || font_size <= 0.0 {
        return None;
    }
    let mut builder = PathBuilder {
        path: Path::new(),
        scale: font_size / units,
        origin_x,
        origin_y,
    };
    let id = u16::try_from(glyph_id).ok()?;
    face.outline_glyph(GlyphId(id), &mut builder)?;
    if builder.path.is_empty() {
        return None;
    }
    // 防御:轮廓里若出现非有限坐标(损坏字体),整条丢弃。
    for command in &builder.path.commands {
        match command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return None;
                }
            }
            PathCommand::QuadTo(_, _, x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return None;
                }
            }
            PathCommand::CubicTo(_, _, _, _, x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return None;
                }
            }
            PathCommand::Close => {}
        }
    }
    Some(builder.path)
}
