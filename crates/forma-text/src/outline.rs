//! 字形轮廓提取:把塑形后的字形展开为 kernel 中性 [`Path`](forma_kernel::Path)。
//!
//! 文本层只负责"字形 id → 轮廓命令"(ttf-parser 解析内嵌/系统字体),
//! 渲染语义(填充规则、clip、变换)留给渲染后端;坐标已换算为逻辑像素、
//! 左上原点、y 向下(与 [`PathCommand`](forma_kernel::PathCommand) 契约一致)。
//!
//! 轮廓来源是塑形所用的同一字体 blob(Parley `FontData`),不重复扫描
//! 字体库;`units_per_em` 归一后按 `font_size` 缩放,跨平台逐位一致。

use forma_kernel::{Path, PathCommand};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

/// 默认合成倾斜角正切值(`tan(12°) ≈ 0.2126`)。
pub const DEFAULT_ITALIC_SKEW: f32 = 0.212_556_56;

/// 缓存的字体面元数据(`SPEC-03-R2.2`),避免每帧重复扫描 raw TTF 表。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FontFaceMeta {
    /// 字体设计单位/em。
    pub units_per_em: u16,
    /// 字体自身是否声明为斜体。
    pub is_italic: bool,
    /// 字体 OS/2 字重数值(100..=900)。
    pub weight: u16,
    /// 是否包含 `fvar` 可变字体表。
    pub is_variable: bool,
    /// 是否存在 `wght` 可变轴。
    pub has_wght_axis: bool,
    /// 是否存在 `ital` 可变轴。
    pub has_ital_axis: bool,
    /// 是否存在 `slnt` 可变轴。
    pub has_slnt_axis: bool,
    /// 是否包含彩色字形表(`COLR`/`sbix`/`CBDT`)。
    pub is_color_font: bool,
    /// 字体自身是否声明等宽(`post.isFixedPitch`)。
    pub monospaced: bool,
}

impl FontFaceMeta {
    /// 从已解析的 `ttf_parser::Face` 提取可缓存元数据。
    pub fn from_face(face: &Face<'_>) -> Self {
        let mut has_wght_axis = false;
        let mut has_ital_axis = false;
        let mut has_slnt_axis = false;
        if face.is_variable() {
            for axis in face.variation_axes() {
                if axis.tag == Tag::from_bytes(b"wght") {
                    has_wght_axis = true;
                } else if axis.tag == Tag::from_bytes(b"ital") {
                    has_ital_axis = true;
                } else if axis.tag == Tag::from_bytes(b"slnt") {
                    has_slnt_axis = true;
                }
            }
        }
        let tables = face.tables();
        let is_color_font = tables.colr.is_some() || tables.sbix.is_some() || tables.cbdt.is_some();
        Self {
            units_per_em: face.units_per_em(),
            is_italic: face.is_italic(),
            weight: face.weight().to_number(),
            is_variable: face.is_variable(),
            has_wght_axis,
            has_ital_axis,
            has_slnt_axis,
            is_color_font,
            monospaced: face.is_monospaced(),
        }
    }
}

/// 单 run 合成/可变轴元数据(`SPEC-03-R2.2`)。
///
/// 当静态字体(如内嵌 Noto Sans Regular)缺少粗体/斜体面或可变轴时,
/// 显式保留倾斜与加粗变换参数,确保视觉与轮廓均可区分。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct OutlineSynthesis {
    /// 水平错切系数(`tan(angle)`):正值使字形顶部向右倾斜(约 12° = `0.2126`)。
    pub italic_skew: f32,
    /// 合成加粗水平偏移量(逻辑像素;`0.0` = 无合成加粗)。
    pub bold_offset_px: f32,
    /// 是否已在可变字体上应用 `wght` 轴。
    pub variable_weight_applied: bool,
    /// 是否已在可变字体上应用 `ital`/`slnt` 轴。
    pub variable_italic_applied: bool,
    /// 底层字体是否带彩色字形表(`COLR`/`sbix`/`CBDT`)。
    pub is_color_font: bool,
}

/// 带合成/可变轴元数据的字形轮廓。
#[derive(Clone, Debug)]
pub struct GlyphOutline {
    /// 逻辑像素空间路径(已应用倾斜/加粗变换)。
    pub path: Path,
    /// 该字形所属 run 的合成与可变轴元数据。
    pub synthesis: OutlineSynthesis,
}

/// 字形轮廓构建器:把字体单位换算为逻辑像素并累加进 [`Path`]。
struct PathBuilder {
    path: Path,
    /// 逻辑像素 / 字体单位。
    scale: f32,
    /// 原点 x(逻辑像素)。
    origin_x: f32,
    /// 原点 y(逻辑像素,基线所在行)。
    origin_y: f32,
    /// 水平错切系数(正值向右倾)。
    italic_skew: f32,
}

impl PathBuilder {
    /// 单位坐标 → 逻辑像素(翻转 y:字体 y 向上,画布 y 向下;支持斜体错切)。
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        let sheared_x = x + y * self.italic_skew;
        (
            self.origin_x + sheared_x * self.scale,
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

/// 校验路径所有端点及贝塞尔控制点均为有限浮点数(`SPEC-03-R2.4`)。
pub fn path_is_finite(path: &Path) -> bool {
    for command in &path.commands {
        match command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return false;
                }
            }
            PathCommand::QuadTo(x1, y1, x, y) => {
                if !x1.is_finite() || !y1.is_finite() || !x.is_finite() || !y.is_finite() {
                    return false;
                }
            }
            PathCommand::CubicTo(x1, y1, x2, y2, x, y) => {
                if !x1.is_finite()
                    || !y1.is_finite()
                    || !x2.is_finite()
                    || !y2.is_finite()
                    || !x.is_finite()
                    || !y.is_finite()
                {
                    return false;
                }
            }
            PathCommand::Close => {}
        }
    }
    true
}

/// 提取单字形轮廓(`glyph_id` 来自同一字体 blob 的塑形结果)。
///
/// `origin_x/origin_y` 是字形基线起点(逻辑像素);返回 `None` 表示
/// 该 id 在字体中无轮廓(空白字形/缺字),调用方跳过即可。
/// 轮廓命令为空(如纯空白)或含非有限控制点/端点时也返回 `None`。
pub fn glyph_path(
    face: &Face<'_>,
    glyph_id: u32,
    font_size: f32,
    origin_x: f32,
    origin_y: f32,
) -> Option<Path> {
    glyph_path_with_synthesis(
        face,
        glyph_id,
        font_size,
        origin_x,
        origin_y,
        OutlineSynthesis::default(),
    )
}

/// 提取应用了合成斜体/加粗变换的单字形轮廓(`SPEC-03-R2.2`)。
pub fn glyph_path_with_synthesis(
    face: &Face<'_>,
    glyph_id: u32,
    font_size: f32,
    origin_x: f32,
    origin_y: f32,
    synthesis: OutlineSynthesis,
) -> Option<Path> {
    let units = f32::from(face.units_per_em());
    if units <= 0.0 || !font_size.is_finite() || font_size <= 0.0 {
        return None;
    }
    if !origin_x.is_finite()
        || !origin_y.is_finite()
        || !synthesis.italic_skew.is_finite()
        || !synthesis.bold_offset_px.is_finite()
    {
        return None;
    }
    let mut builder = PathBuilder {
        path: Path::new(),
        scale: font_size / units,
        origin_x,
        origin_y,
        italic_skew: synthesis.italic_skew,
    };
    let id = u16::try_from(glyph_id).ok()?;
    face.outline_glyph(GlyphId(id), &mut builder)?;
    if builder.path.is_empty() {
        return None;
    }
    if synthesis.bold_offset_px > 0.0 {
        let mut bold_builder = PathBuilder {
            path: Path::new(),
            scale: font_size / units,
            origin_x: origin_x + synthesis.bold_offset_px,
            origin_y,
            italic_skew: synthesis.italic_skew,
        };
        if face.outline_glyph(GlyphId(id), &mut bold_builder).is_some() {
            builder.path.commands.extend(bold_builder.path.commands);
        }
    }
    // 防御:轮廓里若出现非有限控制点或端点(损坏字体),整条丢弃。
    if !path_is_finite(&builder.path) {
        return None;
    }
    Some(builder.path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn path_is_finite_rejects_non_finite_bezier_control_points() {
        let mut bad_quad = Path::new();
        bad_quad.move_to(0.0, 0.0);
        bad_quad.quad_to(f32::NAN, 1.0, 2.0, 2.0);
        assert!(!path_is_finite(&bad_quad));

        let mut bad_quad_y = Path::new();
        bad_quad_y.move_to(0.0, 0.0);
        bad_quad_y.quad_to(1.0, f32::INFINITY, 2.0, 2.0);
        assert!(!path_is_finite(&bad_quad_y));

        let mut bad_cubic_c1 = Path::new();
        bad_cubic_c1.move_to(0.0, 0.0);
        bad_cubic_c1.cubic_to(f32::NEG_INFINITY, 1.0, 2.0, 2.0, 3.0, 3.0);
        assert!(!path_is_finite(&bad_cubic_c1));

        let mut bad_cubic_c2 = Path::new();
        bad_cubic_c2.move_to(0.0, 0.0);
        bad_cubic_c2.cubic_to(1.0, 1.0, 2.0, f32::NAN, 3.0, 3.0);
        assert!(!path_is_finite(&bad_cubic_c2));

        let mut good = Path::new();
        good.move_to(0.0, 0.0);
        good.quad_to(1.0, 2.0, 3.0, 4.0);
        good.cubic_to(1.0, 2.0, 3.0, 4.0, 5.0, 6.0);
        good.close();
        assert!(path_is_finite(&good));
    }
}
