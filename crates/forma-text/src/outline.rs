//! 字形轮廓提取:把塑形后的字形展开为 kernel 中性 [`Path`](forma_kernel::Path)。
//!
//! 文本层只负责"字形 id → 轮廓命令"(ttf-parser 解析内嵌/系统字体),
//! 渲染语义(填充规则、clip、变换)留给渲染后端;坐标已换算为逻辑像素、
//! 左上原点、y 向下(与 [`PathCommand`](forma_kernel::PathCommand) 契约一致)。
//!
//! 轮廓来源是塑形所用的同一字体 blob(Parley `FontData`),不重复扫描
//! 字体库;`units_per_em` 归一后按 `font_size` 缩放,跨平台逐位一致。

use forma_kernel::{Path, PathCommand};
use ttf_parser::{
    Face, GlyphId, OutlineBuilder, RasterImageFormat, RgbaColor, Tag, Transform, colr,
};

/// 彩色字形提取载荷（保留 `COLR`/`sbix`/`CBDT` 数据，不再静默丢弃；SPEC-V3-01-R1）。
#[derive(Clone, Debug, PartialEq)]
pub enum ColorGlyphPayload {
    /// 已解码的非预乘 RGBA8 位图彩色字形（`sbix`/`CBDT`/`bdat`/`EBDT`）。
    BitmapRgba {
        /// 像素宽。
        width: u32,
        /// 像素高。
        height: u32,
        /// 非预乘 RGBA8 行主序像素字节。
        rgba: Vec<u8>,
    },
    /// `COLR` 矢量分层序列（逻辑像素路径 + 非预乘 RGBA8 层色）。
    ColrLayers(Vec<(Path, [u8; 4])>),
}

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

#[inline]
fn combine_affine(parent: Transform, child: Transform) -> Transform {
    Transform {
        a: parent.a * child.a + parent.c * child.b,
        b: parent.b * child.a + parent.d * child.b,
        c: parent.a * child.c + parent.c * child.d,
        d: parent.b * child.c + parent.d * child.d,
        e: parent.a * child.e + parent.c * child.f + parent.e,
        f: parent.b * child.e + parent.d * child.f + parent.f,
    }
}

struct ColrPathBuilder {
    path: Path,
    scale: f32,
    origin_x: f32,
    origin_y: f32,
    xform: Transform,
}

impl ColrPathBuilder {
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        let tx = self.xform.a * x + self.xform.c * y + self.xform.e;
        let ty = self.xform.b * x + self.xform.d * y + self.xform.f;
        (
            self.origin_x + tx * self.scale,
            self.origin_y - ty * self.scale,
        )
    }
}

impl OutlineBuilder for ColrPathBuilder {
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

struct ColrLayerPainter<'a> {
    face: &'a Face<'a>,
    palette: u16,
    scale: f32,
    origin_x: f32,
    origin_y: f32,
    current_path: Option<Path>,
    transforms: Vec<Transform>,
    layers: Vec<(Path, [u8; 4])>,
}

impl<'a> colr::Painter<'a> for ColrLayerPainter<'a> {
    fn outline_glyph(&mut self, glyph_id: GlyphId) {
        let xform = self.transforms.last().copied().unwrap_or_default();
        let mut builder = ColrPathBuilder {
            path: Path::new(),
            scale: self.scale,
            origin_x: self.origin_x,
            origin_y: self.origin_y,
            xform,
        };
        if self.face.outline_glyph(glyph_id, &mut builder).is_some()
            && !builder.path.is_empty()
            && path_is_finite(&builder.path)
        {
            self.current_path = Some(builder.path);
        } else {
            self.current_path = None;
        }
    }

    fn paint(&mut self, paint: colr::Paint<'a>) {
        let Some(path) = self.current_path.take() else {
            return;
        };
        let rgba = match paint {
            colr::Paint::Solid(c) => [c.red, c.green, c.blue, c.alpha],
            colr::Paint::LinearGradient(g) => g
                .stops(self.palette, self.face.variation_coordinates())
                .next()
                .map_or([0, 0, 0, 255], |s| {
                    [s.color.red, s.color.green, s.color.blue, s.color.alpha]
                }),
            colr::Paint::RadialGradient(g) => g
                .stops(self.palette, self.face.variation_coordinates())
                .next()
                .map_or([0, 0, 0, 255], |s| {
                    [s.color.red, s.color.green, s.color.blue, s.color.alpha]
                }),
            colr::Paint::SweepGradient(g) => g
                .stops(self.palette, self.face.variation_coordinates())
                .next()
                .map_or([0, 0, 0, 255], |s| {
                    [s.color.red, s.color.green, s.color.blue, s.color.alpha]
                }),
        };
        self.layers.push((path, rgba));
    }

    fn push_clip(&mut self) {}
    fn push_clip_box(&mut self, _clipbox: colr::ClipBox) {}
    fn pop_clip(&mut self) {}
    fn push_layer(&mut self, _mode: colr::CompositeMode) {}
    fn pop_layer(&mut self) {}

    fn push_transform(&mut self, transform: Transform) {
        let parent = self.transforms.last().copied().unwrap_or_default();
        self.transforms.push(combine_affine(parent, transform));
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }
}

/// 将 `ttf_parser` 位图字形解码为非预乘 RGBA8（`PNG` 交给支持 PNG 的光栅后端直连）。
fn decode_raster_glyph_rgba(
    format: RasterImageFormat,
    width: usize,
    height: usize,
    data: &[u8],
) -> Option<Vec<u8>> {
    let px_count = width.checked_mul(height)?;
    let byte_len = px_count.checked_mul(4)?;
    match format {
        RasterImageFormat::BitmapPremulBgra32 => {
            if data.len() < byte_len {
                return None;
            }
            let mut rgba = Vec::with_capacity(byte_len);
            for bgra in data[..byte_len].as_chunks::<4>().0 {
                let [b, g, r, a] = *bgra;
                if a == 0 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else if a == 255 {
                    rgba.extend_from_slice(&[r, g, b, 255]);
                } else {
                    let unpremul = |c: u8| -> u8 {
                        ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
                    };
                    rgba.extend_from_slice(&[unpremul(r), unpremul(g), unpremul(b), a]);
                }
            }
            Some(rgba)
        }
        RasterImageFormat::BitmapGray8 => {
            if data.len() < px_count {
                return None;
            }
            let mut rgba = Vec::with_capacity(byte_len);
            for &g in &data[..px_count] {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            Some(rgba)
        }
        RasterImageFormat::BitmapMono => {
            let row_bytes = width.div_ceil(8);
            if data.len() < row_bytes.checked_mul(height)? {
                return None;
            }
            let mut rgba = Vec::with_capacity(byte_len);
            for y in 0..height {
                let row = &data[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..width {
                    let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
                    let v = if bit != 0 { 0 } else { 255 };
                    let a = if bit != 0 { 255 } else { 0 };
                    rgba.extend_from_slice(&[v, v, v, a]);
                }
            }
            Some(rgba)
        }
        RasterImageFormat::BitmapMonoPacked => {
            let needed = px_count.div_ceil(8);
            if data.len() < needed {
                return None;
            }
            let mut rgba = Vec::with_capacity(byte_len);
            for i in 0..px_count {
                let bit = (data[i / 8] >> (7 - (i % 8))) & 1;
                let v = if bit != 0 { 0 } else { 255 };
                let a = if bit != 0 { 255 } else { 0 };
                rgba.extend_from_slice(&[v, v, v, a]);
            }
            Some(rgba)
        }
        _ => None,
    }
}

/// 从 `COLR`/`sbix`/`CBDT` 表提取彩色字形载荷（SPEC-V3-01-R1）。
///
/// 优先解析 `COLR` 分层矢量，其次尝试位图字形表；遇到 `PNG` 压缩位图时返回 `None`，
/// 交由直连 `SceneItem::GlyphRun` 的渲染后端（`glifo`/`vello`）解码。
pub fn extract_color_glyph(
    face: &Face<'_>,
    glyph_id: u32,
    font_size: f32,
    origin_x: f32,
    origin_y: f32,
    foreground: [u8; 4],
) -> Option<ColorGlyphPayload> {
    let units = f32::from(face.units_per_em());
    if units <= 0.0
        || !font_size.is_finite()
        || font_size <= 0.0
        || !origin_x.is_finite()
        || !origin_y.is_finite()
    {
        return None;
    }
    let id = GlyphId(u16::try_from(glyph_id).ok()?);
    if face.is_color_glyph(id) {
        let mut painter = ColrLayerPainter {
            face,
            palette: 0,
            scale: font_size / units,
            origin_x,
            origin_y,
            current_path: None,
            transforms: vec![Transform::default()],
            layers: Vec::new(),
        };
        let fg = RgbaColor::new(foreground[0], foreground[1], foreground[2], foreground[3]);
        if face.paint_color_glyph(id, 0, fg, &mut painter).is_some() && !painter.layers.is_empty() {
            return Some(ColorGlyphPayload::ColrLayers(painter.layers));
        }
    }
    let ppem = font_size.round().clamp(1.0, f32::from(u16::MAX)) as u16;
    if let Some(img) = face.glyph_raster_image(id, ppem)
        && let Some(rgba) = decode_raster_glyph_rgba(
            img.format,
            usize::from(img.width),
            usize::from(img.height),
            img.data,
        )
    {
        return Some(ColorGlyphPayload::BitmapRgba {
            width: u32::from(img.width),
            height: u32::from(img.height),
            rgba,
        });
    }
    None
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

    fn push_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_i16(out: &mut Vec<u8>, v: i16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn simple_rect_glyf(x0: i16, y0: i16, x1: i16, y1: i16) -> Vec<u8> {
        let mut g = Vec::new();
        push_i16(&mut g, 1); // numberOfContours
        push_i16(&mut g, x0);
        push_i16(&mut g, y0);
        push_i16(&mut g, x1);
        push_i16(&mut g, y1);
        push_u16(&mut g, 3); // endPtsOfContours[0]
        push_u16(&mut g, 0); // instructionLength
        // Flags: ON_CURVE for 4 corners
        g.extend_from_slice(&[1, 1, 1, 1]);
        // X deltas: x0, (x1-x0), 0, (x0-x1)
        push_i16(&mut g, x0);
        push_i16(&mut g, x1 - x0);
        push_i16(&mut g, 0);
        push_i16(&mut g, x0 - x1);
        // Y deltas: y0, 0, (y1-y0), (y0-y1)
        push_i16(&mut g, y0);
        push_i16(&mut g, 0);
        push_i16(&mut g, y1 - y0);
        push_i16(&mut g, y0 - y1);
        while g.len() % 4 != 0 {
            g.push(0);
        }
        g
    }

    fn build_minimal_colr_v0_font() -> Vec<u8> {
        // Glyphs: 0 = .notdef (empty), 1 = base emoji, 2 = red left rect, 3 = blue right rect
        let g2 = simple_rect_glyf(0, 0, 500, 800);
        let g3 = simple_rect_glyf(500, 0, 1000, 800);
        let mut glyf = Vec::new();
        let o0 = 0u32;
        let o1 = 0u32;
        let o2 = 0u32;
        glyf.extend_from_slice(&g2);
        let o3 = glyf.len() as u32;
        glyf.extend_from_slice(&g3);
        let o4 = glyf.len() as u32;

        let mut loca = Vec::new();
        for off in [o0, o1, o2, o3, o4] {
            push_u32(&mut loca, off);
        }

        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
        head[40..42].copy_from_slice(&1000i16.to_be_bytes()); // xMax
        head[42..44].copy_from_slice(&800i16.to_be_bytes()); // yMax
        head[50..52].copy_from_slice(&1i16.to_be_bytes()); // indexToLocFormat = long

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes()); // ascender
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes()); // descender
        hhea[34..36].copy_from_slice(&4u16.to_be_bytes()); // numberOfHMetrics

        let mut maxp = Vec::new();
        push_u32(&mut maxp, 0x0001_0000);
        push_u16(&mut maxp, 4); // numGlyphs
        maxp.resize(32, 0);

        let mut hmtx = Vec::new();
        for lsb in [0i16, 0, 0, 500] {
            push_u16(&mut hmtx, 1000);
            push_i16(&mut hmtx, lsb);
        }

        // CPAL v0: 1 palette, 2 colors (BGRA order: red, blue)
        let mut cpal = Vec::new();
        push_u16(&mut cpal, 0); // version
        push_u16(&mut cpal, 2); // numPaletteEntries
        push_u16(&mut cpal, 1); // numPalettes
        push_u16(&mut cpal, 2); // numColorRecords
        push_u32(&mut cpal, 14); // colorRecordsArrayOffset
        push_u16(&mut cpal, 0); // colorRecordIndices[0]
        cpal.extend_from_slice(&[0, 0, 255, 255]); // red in BGRA
        cpal.extend_from_slice(&[255, 0, 0, 255]); // blue in BGRA

        // COLR v0: 1 base glyph (gid 1) -> 2 layers (gid 2 palette 0, gid 3 palette 1)
        let mut colr = Vec::new();
        push_u16(&mut colr, 0); // version
        push_u16(&mut colr, 1); // numBaseGlyphRecords
        push_u32(&mut colr, 14); // baseGlyphRecordsOffset
        push_u32(&mut colr, 20); // layerRecordsOffset
        push_u16(&mut colr, 2); // numLayerRecords
        push_u16(&mut colr, 1); // base glyphID
        push_u16(&mut colr, 0); // firstLayerIndex
        push_u16(&mut colr, 2); // numLayers
        push_u16(&mut colr, 2); // layer 0 glyphID
        push_u16(&mut colr, 0); // layer 0 paletteIndex (red)
        push_u16(&mut colr, 3); // layer 1 glyphID
        push_u16(&mut colr, 1); // layer 1 paletteIndex (blue)

        // Table directory must be sorted alphabetically by tag.
        let tables: [(&[u8; 4], &[u8]); 8] = [
            (b"COLR", &colr),
            (b"CPAL", &cpal),
            (b"glyf", &glyf),
            (b"head", &head),
            (b"hhea", &hhea),
            (b"hmtx", &hmtx),
            (b"loca", &loca),
            (b"maxp", &maxp),
        ];
        let mut font = Vec::new();
        push_u32(&mut font, 0x0001_0000);
        push_u16(&mut font, tables.len() as u16);
        push_u16(&mut font, 128);
        push_u16(&mut font, 3);
        push_u16(&mut font, 0);
        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in tables {
            font.extend_from_slice(tag);
            push_u32(&mut font, 0); // checksum
            push_u32(&mut font, offset as u32);
            push_u32(&mut font, data.len() as u32);
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            font.extend_from_slice(data);
            while font.len() % 4 != 0 {
                font.push(0);
            }
        }
        font
    }

    #[test]
    fn color_font_extracts_non_empty_color_payload() {
        let font_bytes = build_minimal_colr_v0_font();
        let face = Face::parse(&font_bytes, 0).expect("valid minimal COLR v0 font");
        assert!(FontFaceMeta::from_face(&face).is_color_font);
        let payload =
            extract_color_glyph(&face, 1, 20.0, 0.0, 16.0, [0, 0, 0, 255]).expect("color payload");
        match payload {
            ColorGlyphPayload::ColrLayers(layers) => {
                assert_eq!(layers.len(), 2);
                let mut distinct: Vec<[u8; 3]> = Vec::new();
                for (path, rgba) in layers {
                    assert!(!path.is_empty());
                    let rgb = [rgba[0], rgba[1], rgba[2]];
                    if !distinct.contains(&rgb) {
                        distinct.push(rgb);
                    }
                }
                assert!(
                    distinct.len() >= 2,
                    "expected >= 2 distinct layer colors, got {distinct:?}"
                );
            }
            other => panic!("expected ColrLayers, got {other:?}"),
        }
    }

    #[test]
    fn decode_raster_glyph_bgra_unpremultiplies_to_rgba() {
        // Half-opaque pure green in premultiplied BGRA = [0, 128, 0, 128] -> RGBA [0, 255, 0, 128]
        let bgra = [0u8, 128, 0, 128];
        let rgba = decode_raster_glyph_rgba(RasterImageFormat::BitmapPremulBgra32, 1, 1, &bgra)
            .expect("decoded");
        assert_eq!(rgba, vec![0, 255, 0, 128]);
    }
}
