//! 文本样式规格与缓存键([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03 §2](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。

use core::hash::Hasher;

/// L1 形缓存默认条目上限(core-engine §4.4:默认 4,096 条)。
pub const MAX_SHAPE_CACHE_ENTRIES: usize = 4096;

/// 字体族选择(`SPEC-03-R2.2`)。
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub enum FontFamily {
    /// 平台默认 UI 字体。
    #[default]
    SystemUi,
    /// 无衬线比例字体栈。
    SansSerif,
    /// 衬线字体栈。
    Serif,
    /// 等宽字体栈(若回退字体非等宽,引擎自动按固定字宽步进排版)。
    Monospace,
    /// 显式具名字体族。
    Named(String),
}

/// 段落水平对齐(`SPEC-03-R2.3`)。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextAlign {
    /// 逻辑起始对齐(LTR 为左对齐,RTL 为右对齐)。
    #[default]
    Start,
    /// 居中对齐。
    Center,
    /// 逻辑末尾对齐(LTR 为右对齐,RTL 为左对齐)。
    End,
    /// 两端对齐(末行按 Start 处理)。
    Justify,
}

/// 段落基础书写方向（`SPEC-V4-04-R4`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextDirection {
    /// 按文本首强方向字符自动推断（默认）。
    #[default]
    Auto,
    /// 强制从左到右基方向。
    Ltr,
    /// 强制从右到左基方向。
    Rtl,
}

/// 溢出策略(`SPEC-03-R2.3`)。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextOverflow {
    /// 直接裁剪超出 `max_lines` 或宽度的部分。
    #[default]
    Clip,
    /// 溢出时在最后一个可见字素簇前截断并附加 `'…'`(`U+2026`)。
    Ellipsis,
}

/// 文本样式规格:L1 缓存键的样式成分(向后兼容 `Copy` 契约)。
///
/// `Copy` 代际值,公共 API 不返回借用(总纲红线 4)。新排版属性(对齐、
/// 省略号、斜体、HiDPI 倍率等)请使用 [`TextSpec`],二者可经 `From` 互转。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextStyleSpec {
    /// 字号,布局单位 px。
    pub font_size: f32,
    /// CSS 字重 100..=900。
    pub weight: u16,
    /// 字体栈选择。
    pub stack: FontStack,
    /// 行高(px);`None` 用字体度量默认。DLP 行高百分比由适配层折算。
    pub line_height_px: Option<f32>,
}

impl TextStyleSpec {
    /// 默认正文样式:16px、常规字重、内嵌 Noto Sans(跨平台确定性首选)。
    pub const fn body() -> Self {
        Self {
            font_size: 16.0,
            weight: 400,
            stack: FontStack::EmbeddedNotoSans,
            line_height_px: None,
        }
    }
}

/// DSL-facing glyph cache prewarm settings (`SPEC-V4-05-R1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphRenderConfig {
    /// Reserved no-op in the current CPU/shape-cache backend (kept for API stability).
    pub antialias: bool,
    /// Reserved no-op in the current CPU/shape-cache backend (kept for API stability).
    pub subpixel_positioning: bool,
    /// Prewarm printable ASCII (`0x20..=0x7E`) into the shape cache.
    pub prewarm_ascii: bool,
    /// Effective backing scale factor (normalized to `> 0.0` finite; default `1.0`).
    pub scale_factor: f32,
}

impl Default for GlyphRenderConfig {
    fn default() -> Self {
        Self {
            antialias: true,
            subpixel_positioning: true,
            prewarm_ascii: false,
            scale_factor: 1.0,
        }
    }
}

/// 字体栈(向后兼容枚举;新代码推荐使用 [`FontFamily`])。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FontStack {
    /// 内嵌 Noto Sans Regular(OFL 1.1,`assets/NotoSans-Regular.ttf`)。
    ///
    /// 不依赖系统字体扫描,macOS/Linux 容器逐位一致,是 Phase 1 跨平台
    /// 门禁下的确定性首选。
    EmbeddedNotoSans,
    /// CSS 通用族 sans-serif,走系统字体扫描与回退。
    SansSerif,
    /// CSS 通用族 serif,走系统字体扫描与回退。
    Serif,
    /// CSS 通用族 monospace,等宽字宽步进。
    Monospace,
    /// CSS 通用族 system-ui,走平台默认 UI 字体。
    SystemUi,
}

impl FontStack {
    /// 栈指纹:L1 键的样式成分之一。
    pub const fn fingerprint(self) -> u64 {
        match self {
            Self::EmbeddedNotoSans => 0x45_4d_42_45_44, // "EMBED"
            Self::SansSerif => 0x53_41_4e_53_00,
            Self::Serif => 0x53_45_52_49_46,
            Self::Monospace => 0x4d_4f_4e_4f_00,
            Self::SystemUi => 0x53_59_53_55_49,
        }
    }
}

/// 完整排版规格(`SPEC-03-R2.2` / `SPEC-03-R2.3`)。
///
/// 覆盖字体族、斜体、对齐、最大行数、省略号溢出、HiDPI `scale_factor`
/// 与可选布局宽度;提供向后兼容的 `From<&TextStyleSpec>` 与链式构建器。
#[derive(Clone, PartialEq, Debug)]
pub struct TextSpec {
    /// 字体族选择。
    pub font_family: FontFamily,
    /// 强制使用内嵌 Noto Sans(保持跨平台逐位确定度量)。
    pub embedded_noto: bool,
    /// 字号(逻辑像素)。
    pub font_size: f32,
    /// CSS 字重 100..=900。
    pub weight: u16,
    /// 是否斜体(无斜体可变轴的静态字体输出合成倾斜元数据与变换)。
    pub italic: bool,
    /// 行高(逻辑像素);`None` 用字体度量默认。
    pub line_height_px: Option<f32>,
    /// 段落水平对齐。
    pub align: TextAlign,
    /// 最大行数;`None` 表示不限行数。
    pub max_lines: Option<usize>,
    /// 溢出截断策略。
    pub overflow: TextOverflow,
    /// HiDPI 缩放倍率(默认 `1.0`,非有限或 `<= 0` 自动兜底为 `1.0`)。
    pub scale_factor: f32,
    /// 可选布局约束宽度(逻辑像素),供编辑光标命中与换行使用。
    pub available_width: Option<f32>,
    /// 段落基础书写方向(`SPEC-V4-04-R4`)。
    pub direction: TextDirection,
    /// 可选 BCP 47 塑形语言标签(`SPEC-V4-04-R4`)。
    pub locale: Option<String>,
}

impl Default for TextSpec {
    fn default() -> Self {
        Self::body()
    }
}

impl TextSpec {
    /// 默认正文规格:16px、常规字重、内嵌 Noto Sans、scale 1.0。
    pub fn body() -> Self {
        Self {
            font_family: FontFamily::SansSerif,
            embedded_noto: true,
            font_size: 16.0,
            weight: 400,
            italic: false,
            line_height_px: None,
            align: TextAlign::Start,
            max_lines: None,
            overflow: TextOverflow::Clip,
            scale_factor: 1.0,
            available_width: None,
            direction: TextDirection::Auto,
            locale: None,
        }
    }

    /// 设置字体族(选择非 `EmbeddedNotoSans` 时自动关闭 `embedded_noto` 强制)。
    #[must_use]
    pub fn with_family(mut self, family: FontFamily) -> Self {
        self.font_family = family;
        self.embedded_noto = false;
        self
    }

    /// 设置是否强制内嵌 Noto Sans(适合需要跨平台逐位一致的测量)。
    #[must_use]
    pub fn with_embedded_noto(mut self, embedded: bool) -> Self {
        self.embedded_noto = embedded;
        self
    }

    /// 设置字号(逻辑像素)。
    #[must_use]
    pub fn with_font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    /// 设置字重(100..=900)。
    #[must_use]
    pub fn with_weight(mut self, weight: u16) -> Self {
        self.weight = weight;
        self
    }

    /// 设置是否斜体。
    #[must_use]
    pub fn with_italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    /// 设置行高(逻辑像素)。
    #[must_use]
    pub fn with_line_height(mut self, line_height_px: Option<f32>) -> Self {
        self.line_height_px = line_height_px;
        self
    }

    /// 设置段落水平对齐。
    #[must_use]
    pub fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// 设置最大行数。
    #[must_use]
    pub fn with_max_lines(mut self, max_lines: Option<usize>) -> Self {
        self.max_lines = max_lines;
        self
    }

    /// 设置溢出策略。
    #[must_use]
    pub fn with_overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// 设置 HiDPI 缩放倍率。
    #[must_use]
    pub fn with_scale_factor(mut self, scale_factor: f32) -> Self {
        self.scale_factor = scale_factor;
        self
    }

    /// 设置布局约束宽度(逻辑像素)。
    #[must_use]
    pub fn with_available_width(mut self, available_width: Option<f32>) -> Self {
        self.available_width = available_width;
        self
    }

    /// 设置段落基础书写方向(`SPEC-V4-04-R4`)。
    #[must_use]
    pub fn with_direction(mut self, direction: TextDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 设置可选 BCP 47 塑形语言标签(`SPEC-V4-04-R4`)。
    #[must_use]
    pub fn with_locale(mut self, locale: Option<String>) -> Self {
        self.locale = locale;
        self
    }

    /// 归一化 HiDPI 缩放倍率(非有限或 `<= 0` 回退 `1.0`)。
    pub(crate) fn effective_scale(&self) -> f32 {
        if self.scale_factor.is_finite() && self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        }
    }

    /// 归一化字号(非有限或 `<= 0` 回退 `16.0`)。
    pub(crate) fn effective_font_size(&self) -> f32 {
        if self.font_size.is_finite() && self.font_size > 0.0 {
            self.font_size
        } else {
            16.0
        }
    }

    /// 归一化行高(仅保留有限且 `> 0` 的值)。
    pub(crate) fn effective_line_height(&self) -> Option<f32> {
        self.line_height_px.filter(|h| h.is_finite() && *h > 0.0)
    }
}

impl From<&TextStyleSpec> for TextSpec {
    fn from(style: &TextStyleSpec) -> Self {
        let (font_family, embedded_noto) = match style.stack {
            FontStack::EmbeddedNotoSans => (FontFamily::SansSerif, true),
            FontStack::SansSerif => (FontFamily::SansSerif, false),
            FontStack::Serif => (FontFamily::Serif, false),
            FontStack::Monospace => (FontFamily::Monospace, false),
            FontStack::SystemUi => (FontFamily::SystemUi, false),
        };
        Self {
            font_family,
            embedded_noto,
            font_size: style.font_size,
            weight: style.weight,
            italic: false,
            line_height_px: style.line_height_px,
            align: TextAlign::Start,
            max_lines: None,
            overflow: TextOverflow::Clip,
            scale_factor: 1.0,
            available_width: None,
            direction: TextDirection::Auto,
            locale: None,
        }
    }
}

impl From<TextStyleSpec> for TextSpec {
    fn from(style: TextStyleSpec) -> Self {
        Self::from(&style)
    }
}

/// 归一化浮点位模式:把 `-0.0` 归零、NaN 归规范位模式,确保 `Eq`/`Hash` 自反且一致。
#[inline]
fn canonical_f32_bits(value: f32) -> u32 {
    if value.is_nan() {
        f32::NAN.to_bits()
    } else if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

/// 完整值相等的富文本 span 缓存键项(零哈希碰撞,ADR-021)。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct TextSpanKey {
    start: u32,
    end: u32,
    weight: u16,
    size_bits: u32,
    color: Option<[u8; 4]>,
    italic: bool,
    underline: bool,
    background: Option<[u8; 4]>,
}

impl From<&TextSpanSpec> for TextSpanKey {
    fn from(span: &TextSpanSpec) -> Self {
        Self {
            start: span.start,
            end: span.end,
            weight: span.weight,
            size_bits: canonical_f32_bits(span.size),
            color: span.color,
            italic: span.italic,
            underline: span.underline,
            background: span.background,
        }
    }
}

/// 完整值相等的 O(1) LRU 文本缓存键(`SPEC-03-R2.1`)。
///
/// 直接持有文本与全部样式字段(零 64-bit 裸哈希碰撞风险)。
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TextCacheKey {
    text: String,
    font_family: FontFamily,
    embedded_noto: bool,
    font_size_bits: u32,
    weight: u16,
    italic: bool,
    line_height_bits: u32,
    align: TextAlign,
    max_lines: Option<usize>,
    overflow: TextOverflow,
    scale_factor_bits: u32,
    direction: TextDirection,
    locale: Option<String>,
    spans_hash: u64,
    spans: Vec<TextSpanKey>,
}

impl TextCacheKey {
    /// 从文本与 [`TextSpec`] 构造完整值相等缓存键。
    pub fn from_spec(text: &str, spec: &TextSpec) -> Self {
        Self::from_spec_with_spans(text, spec, &[])
    }

    /// 从文本、[`TextSpec`] 与富文本 span 切片构造完整值相等缓存键(ADR-021)。
    ///
    /// `spans` 为空时零堆分配;非空时确定性计算 `spans_hash` 并保留精确值比较。
    pub fn from_spec_with_spans(text: &str, spec: &TextSpec, spans: &[TextSpanSpec]) -> Self {
        let (spans_hash, span_keys) = if spans.is_empty() {
            (0, Vec::new())
        } else {
            let mut h = Fnv1a::new();
            let mut keys = Vec::with_capacity(spans.len());
            for span in spans {
                let k = TextSpanKey::from(span);
                h.write_u32(k.start);
                h.write_u32(k.end);
                h.write_u32(u32::from(k.weight));
                h.write_u32(k.size_bits);
                match k.color {
                    Some(c) => {
                        h.write_u8(1);
                        h.write(&c);
                    }
                    None => h.write_u8(0),
                }
                h.write_u8(u8::from(k.italic));
                h.write_u8(u8::from(k.underline));
                match k.background {
                    Some(b) => {
                        h.write_u8(1);
                        h.write(&b);
                    }
                    None => h.write_u8(0),
                }
                keys.push(k);
            }
            (h.finish(), keys)
        };
        Self {
            text: text.to_owned(),
            font_family: spec.font_family.clone(),
            embedded_noto: spec.embedded_noto,
            font_size_bits: canonical_f32_bits(spec.font_size),
            weight: spec.weight,
            italic: spec.italic,
            line_height_bits: spec.effective_line_height().map_or(0, canonical_f32_bits),
            align: spec.align,
            max_lines: spec.max_lines,
            overflow: spec.overflow,
            scale_factor_bits: canonical_f32_bits(spec.effective_scale()),
            direction: spec.direction,
            locale: spec.locale.clone(),
            spans_hash,
            spans: span_keys,
        }
    }

    /// 从文本与向后兼容 [`TextStyleSpec`] 构造缓存键。
    pub fn of(text: &str, spec: &TextStyleSpec) -> Self {
        Self::from_spec(text, &TextSpec::from(spec))
    }

    /// 键内持有的源文本切片。
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// 兼容指纹类型:供外部观测/日志使用(内部 LRU 已切换至 [`TextCacheKey`])。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ShapeKey(u64);

/// 富文本 span:对基础样式做局部覆盖(字重/字号/颜色/斜体/下划线/背景,ADR-021)。
///
/// 字节偏移闭开区间,与 `&str` 的 UTF-8 边界对齐(文本 M4)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSpanSpec {
    /// 起点字节偏移。
    pub start: u32,
    /// 终点字节偏移(不含)。
    pub end: u32,
    /// 覆盖字重(100–900)。
    pub weight: u16,
    /// 覆盖字号(px)。
    pub size: f32,
    /// 可选前景色(RGBA8,ADR-021)。
    pub color: Option<[u8; 4]>,
    /// 是否斜体(ADR-021)。
    pub italic: bool,
    /// 是否带下划线(ADR-021)。
    pub underline: bool,
    /// 可选文本背景高亮色(RGBA8,ADR-021)。
    pub background: Option<[u8; 4]>,
}

impl Default for TextSpanSpec {
    fn default() -> Self {
        Self {
            start: 0,
            end: 0,
            weight: 400,
            size: 14.0,
            color: None,
            italic: false,
            underline: false,
            background: None,
        }
    }
}

impl ShapeKey {
    /// 组合文本与样式指纹为 64 位 FNV-1a 摘要(向后兼容导出)。
    pub fn of(text: &str, spec: &TextStyleSpec) -> Self {
        let mut h = Fnv1a::new();
        h.write(text.as_bytes());
        h.write_u8(0);
        h.write_u64(spec.stack.fingerprint());
        h.write_u32(canonical_f32_bits(spec.font_size));
        h.write_u32(u32::from(spec.weight));
        h.write_u32(spec.line_height_px.map_or(0, canonical_f32_bits));
        Self(h.finish())
    }
}

/// FNV-1a 64 位哈希(core::hash::Hasher)。
pub(crate) struct Fnv1a(u64);

impl Fnv1a {
    /// 偏移基数 0xcbf29ce484222325。
    pub const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    pub(crate) fn write_u8(&mut self, v: u8) {
        self.write(&[v]);
    }

    pub(crate) fn write_u32(&mut self, v: u32) {
        self.write(&v.to_le_bytes());
    }

    pub(crate) fn write_u64(&mut self, v: u64) {
        self.write(&v.to_le_bytes());
    }

    pub(crate) const fn finish(self) -> u64 {
        self.0
    }
}

impl Hasher for Fnv1a {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        Fnv1a::write(self, bytes);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn same_text_and_style_yields_same_key() {
        let spec = TextStyleSpec::body();
        assert_eq!(ShapeKey::of("hello", &spec), ShapeKey::of("hello", &spec));
        assert_eq!(
            TextCacheKey::of("hello", &spec),
            TextCacheKey::of("hello", &spec)
        );
    }

    #[test]
    fn different_size_yields_different_key() {
        let a = TextStyleSpec::body();
        let b = TextStyleSpec {
            font_size: 20.0,
            ..TextStyleSpec::body()
        };
        assert_ne!(ShapeKey::of("hello", &a), ShapeKey::of("hello", &b));
        assert_ne!(TextCacheKey::of("hello", &a), TextCacheKey::of("hello", &b));
    }

    #[test]
    fn different_text_yields_different_key() {
        let spec = TextStyleSpec::body();
        assert_ne!(ShapeKey::of("hello", &spec), ShapeKey::of("hellp", &spec));
        assert_ne!(
            TextCacheKey::of("hello", &spec),
            TextCacheKey::of("hellp", &spec)
        );
    }

    // E-M7:只改行高也必须换键,否则命中旧行高的缓存布局。
    #[test]
    fn different_line_height_yields_different_key() {
        let none = TextStyleSpec::body();
        let some = TextStyleSpec {
            line_height_px: Some(30.0),
            ..TextStyleSpec::body()
        };
        assert_ne!(ShapeKey::of("hello", &none), ShapeKey::of("hello", &some));
        assert_ne!(
            TextCacheKey::of("hello", &none),
            TextCacheKey::of("hello", &some)
        );
    }

    #[test]
    fn cache_key_distinguishes_all_typography_fields() {
        let base = TextSpec::body();
        let k_base = TextCacheKey::from_spec("hi", &base);
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_italic(true))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_family(FontFamily::Monospace))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_align(TextAlign::Center))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_max_lines(Some(2)))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_overflow(TextOverflow::Ellipsis))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_scale_factor(2.0))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_direction(TextDirection::Rtl))
        );
        assert_ne!(
            k_base,
            TextCacheKey::from_spec("hi", &base.clone().with_locale(Some("ar-SA".to_owned())))
        );
    }
}
