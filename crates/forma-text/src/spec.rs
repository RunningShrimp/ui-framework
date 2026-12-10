//! 文本样式规格与缓存键([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md))。

use core::hash::Hasher;

/// L1 形缓存默认条目上限(core-engine §4.4:默认 4,096 条)。
pub const MAX_SHAPE_CACHE_ENTRIES: usize = 4096;

/// 文本样式规格:L1 缓存键的样式成分。
///
/// `Copy` 代际值,公共 API 不返回借用(总纲红线 4)。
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

/// 字体栈。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FontStack {
    /// 内嵌 Noto Sans Regular(OFL 1.1,`assets/NotoSans-Regular.ttf`)。
    ///
    /// 不依赖系统字体扫描,macOS/Linux 容器逐位一致,是 Phase 1 跨平台
    /// 门禁下的确定性首选。
    EmbeddedNotoSans,
    /// CSS 通用族 sans-serif,走系统字体扫描与回退。
    SansSerif,
}

impl FontStack {
    /// 栈指纹:L1 键的样式成分之一。
    pub const fn fingerprint(self) -> u64 {
        match self {
            Self::EmbeddedNotoSans => 0x45_4d_42_45_44, // "EMBED"
            Self::SansSerif => 0x53_41_4e_53_00,
        }
    }
}

/// 文本布局缓存键:`(TextHash, FontStackHash, FontSize, Weight, LineHeight)` 的
/// FNV-1a 64 组合(core-engine §4.4 键面;scale 固定 1.0、quantize 固定
/// true,故 FontSizeQ16/TextScaleQ16 两个分量在当前实现面退化为常量,
/// 不参与区分)。
///
/// 行高是布局参数而非塑形参数,但同一份已排版布局同时服务于度量与
/// 字形轮廓,故键里必须带行高(E-M7):否则同字号同字重、只改行高的
/// 文本会命中旧行高的缓存布局。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ShapeKey(u64);

/// 富文本 span:对基础样式做局部覆盖(字重/字号)。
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
}

impl ShapeKey {
    /// 组合文本与样式指纹为缓存键。FNV-1a 保证同进程内逐字节确定。
    pub fn of(text: &str, spec: &TextStyleSpec) -> Self {
        let mut h = Fnv1a::new();
        h.write(text.as_bytes());
        h.write_u8(0);
        h.write_u64(spec.stack.fingerprint());
        h.write_u32(spec.font_size.to_bits());
        h.write_u32(u32::from(spec.weight));
        // 行高位模式;`None` 记 0(正有限浮点数的位模式不会是 0,无碰撞)。
        h.write_u32(spec.line_height_px.map_or(0, f32::to_bits));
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
    }

    #[test]
    fn different_size_yields_different_key() {
        let a = TextStyleSpec::body();
        let b = TextStyleSpec {
            font_size: 20.0,
            ..TextStyleSpec::body()
        };
        assert_ne!(ShapeKey::of("hello", &a), ShapeKey::of("hello", &b));
    }

    #[test]
    fn different_text_yields_different_key() {
        let spec = TextStyleSpec::body();
        assert_ne!(ShapeKey::of("hello", &spec), ShapeKey::of("hellp", &spec));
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
    }
}
