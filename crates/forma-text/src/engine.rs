//! Parley 文本测量引擎([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md))。

use std::sync::Arc;

use parley::{
    FontContext, FontFamily, GenericFamily, LayoutContext, LineHeight, StyleProperty,
    fontique::{Blob, FallbackKey, FontWeight, Script},
};

use crate::cache::{CacheStats, ShapeCache, TextMeasurement};
use crate::spec::{MAX_SHAPE_CACHE_ENTRIES, ShapeKey, TextSpanSpec, TextStyleSpec};

/// 内嵌 Noto Sans Regular 的字体族名。
const EMBEDDED_FAMILY: &str = "Noto Sans";

/// 文本测量引擎:Parley 塑形 + 两级确定性缓存。
///
/// `FontContext`/`LayoutContext` 为引擎内部态,不对外借用(红线 4);
/// 公共 API 只收发 owned 值。确定性契约:同输入(文本×样式×内嵌字体)
/// 必得逐位相同输出——`quantize=true` 固定量化,内嵌字体绕开系统
/// 字体差异,macOS 与 Linux 容器度量一致。
pub struct TextEngine {
    font_ctx: FontContext,
    layout_ctx: LayoutContext<[u8; 4]>,
    cache: ShapeCache,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    /// 新引擎:系统字体扫描可用(`FontContext::new`),但确定性测量应
    /// 优先 `register_embedded_noto_sans` 内嵌字体。
    pub fn new() -> Self {
        Self::with_cache_capacity(MAX_SHAPE_CACHE_ENTRIES)
    }

    /// 以自定义 L1 容量建引擎(测试小容量用)。
    pub fn with_cache_capacity(capacity: usize) -> Self {
        Self {
            font_ctx: FontContext::new(),
            layout_ctx: LayoutContext::new(),
            cache: ShapeCache::new(capacity),
        }
    }

    /// 注册内嵌 Noto Sans 拉丁字体,并把内嵌 Noto Sans SC 设为 Han 脚本
    /// 的回退族(OFL 1.1,`assets/NotoSans-Regular.ttf` 与
    /// `assets/NotoSansSC-Regular.otf`)。
    ///
    /// 以 `FamilyId` 具名查询,macOS/Linux 均命中同一字体 blob,度量
    /// 逐位一致;容器内无系统字体时它是唯一可用面。中文经 fontique
    /// 的 Han 回退表落到内嵌 CJK 字体,与拉丁文同一次布局塑形,不依赖
    /// 系统字体扫描(wasm 无系统字体时同样成立)。
    pub fn register_embedded_noto_sans(&mut self) {
        const LATIN_TTF: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");
        let latin: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(LATIN_TTF);
        let registered = self
            .font_ctx
            .collection
            .register_fonts(Blob::new(latin), None);
        debug_assert!(!registered.is_empty(), "内嵌字体必须可注册");

        const CJK_OTF: &[u8] = include_bytes!("../assets/NotoSansSC-Regular.otf");
        let cjk: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(CJK_OTF);
        let cjk_registered = self
            .font_ctx
            .collection
            .register_fonts(Blob::new(cjk), None);
        debug_assert!(!cjk_registered.is_empty(), "内嵌 CJK 字体必须可注册");
        if let Some((family, _)) = cjk_registered.first() {
            let key = FallbackKey::new(Script::from_bytes(*b"Hani"), None);
            let _ = self
                .font_ctx
                .collection
                .set_fallbacks(key, core::iter::once(*family));
        }
    }

    /// 注册任意字体数据(生产面动态字体;测试内嵌字体优先)。
    pub fn register_font_data(&mut self, data: Vec<u8>) {
        let boxed: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(data.into_boxed_slice());
        let blob = Blob::new(boxed);
        let _ = self.font_ctx.collection.register_fonts(blob, None);
    }

    /// 缓存命中统计只读快照。
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// 测量文本。
    ///
    /// * `available_width = None` → 不限宽测量(自然宽/行数)。
    /// * `available_width = Some(w)` → 以 w 约束折行。
    ///
    /// 空、纯空白文本短路返回零测量,不进 Parley。
    pub fn measure(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        available_width: Option<f32>,
    ) -> TextMeasurement {
        if text.is_empty() {
            return TextMeasurement::EMPTY;
        }

        let key = ShapeKey::of(text, spec);
        match available_width {
            None => {
                if let Some(m) = self.cache.unconstrained(key) {
                    return m;
                }
                let m = self.layout_uncached(text, spec, None);
                self.cache.store_unconstrained(key, m);
                m
            }
            Some(w) => {
                if let Some(m) = self.cache.constrained(key, w) {
                    return m;
                }
                let m = self.layout_uncached(text, spec, Some(w));
                self.cache.store_constrained(key, w, m);
                m
            }
        }
    }

    /// 富文本测量(文本 M4):基础样式 + span 覆盖;不进形态缓存(span 组合维度独立)。
    pub fn measure_rich(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> TextMeasurement {
        if text.is_empty() {
            return TextMeasurement::EMPTY;
        }
        let mut layout = self.build_layout_spans(text, spec, spans);
        let widths = layout.calculate_content_widths();
        layout.break_all_lines(available_width);
        TextMeasurement {
            width: layout.width(),
            height: layout.height(),
            line_count: layout.len() as u32,
            min_content_width: widths.min,
            max_content_width: widths.max,
        }
    }

    /// 无缓存 Parley 度量:塑形 → 内容宽 → 折行 → 读数。
    fn layout_uncached(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        available_width: Option<f32>,
    ) -> TextMeasurement {
        let mut layout = self.build_layout(text, spec);
        // 内容宽不受折行影响,先于 break 读出(§4.4:L1 塑形摘要成分)。
        let widths = layout.calculate_content_widths();
        layout.break_all_lines(available_width);

        TextMeasurement {
            width: layout.width(),
            height: layout.height(),
            line_count: layout.len() as u32,
            min_content_width: widths.min,
            max_content_width: widths.max,
        }
    }

    /// 构建未折行的 Parley 布局(塑形参数与度量路径共用,保证同源)。
    fn build_layout(&mut self, text: &str, spec: &TextStyleSpec) -> parley::Layout<[u8; 4]> {
        self.build_layout_spans(text, spec, &[])
    }

    /// 带富文本 span 的布局(文本 M4):span 按字节偏移覆盖字重/字号。
    fn build_layout_spans(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
    ) -> parley::Layout<[u8; 4]> {
        let mut builder = self.layout_ctx.ranged_builder(
            &mut self.font_ctx,
            text,
            1.0,
            true, // quantize:跨平台逐位一致
        );
        builder.push_default(StyleProperty::FontFamily(match spec.stack {
            crate::spec::FontStack::EmbeddedNotoSans => FontFamily::named(EMBEDDED_FAMILY),
            crate::spec::FontStack::SansSerif => FontFamily::from(GenericFamily::SansSerif),
        }));
        builder.push_default(StyleProperty::FontSize(spec.font_size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(f32::from(
            spec.weight,
        ))));
        if let Some(px) = spec.line_height_px {
            builder.push_default(StyleProperty::LineHeight(LineHeight::Absolute(px)));
        }
        for span in spans {
            let start = span.start as usize;
            let end = (span.end as usize).min(text.len());
            // 非 UTF-8 边界跳过,避免 parley panic(调用方负责给出合法 span)。
            if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                continue;
            }
            builder.push(
                StyleProperty::FontWeight(FontWeight::new(f32::from(span.weight))),
                start..end,
            );
            builder.push(StyleProperty::FontSize(span.size), start..end);
        }
        builder.build(text)
    }

    /// 富文本字形轮廓(文本 M4):逐 span 应用字重/字号,run 级字号由 parley 解析。
    pub fn outline_rich(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> Vec<forma_kernel::Path> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut layout = self.build_layout_spans(text, spec, spans);
        layout.break_all_lines(available_width);
        let mut paths = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                let parley::layout::PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let font = run.run().font();
                let Ok(face) = ttf_parser::Face::parse(font.data.as_ref(), font.index) else {
                    continue;
                };
                let size = run.run().font_size();
                for glyph in run.positioned_glyphs() {
                    if let Some(path) = crate::outline::glyph_path(
                        &face,
                        glyph.id,
                        size,
                        origin.0 + glyph.x,
                        origin.1 + glyph.y,
                    ) {
                        paths.push(path);
                    }
                }
            }
        }
        paths
    }

    /// 计算选中字节区间的矩形(文本 M4b,布局空间)。
    ///
    /// 与 parley 编辑器同源使用 `Selection::geometry`:返回逐行矩形
    /// `(x0,y0,x1,y1)` 已折算为 [`forma_kernel::Rect`];调用方按叶节点
    /// 布局位姿平移。区间越界/空选区返回空列表。
    pub fn selection_rects(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        start: usize,
        end: usize,
    ) -> Vec<forma_kernel::Rect> {
        if text.is_empty() || start >= end || start >= text.len() {
            return Vec::new();
        }
        let end = end.min(text.len());
        let mut layout = self.build_layout_spans(text, spec, spans);
        layout.break_all_lines(available_width);
        let anchor = parley::Cursor::from_byte_index(&layout, start, parley::Affinity::Downstream);
        let focus = parley::Cursor::from_byte_index(&layout, end, parley::Affinity::Upstream);
        parley::Selection::new(anchor, focus)
            .geometry(&layout)
            .into_iter()
            .map(|(b, _line)| forma_kernel::Rect {
                x: b.x0 as f32,
                y: b.y0 as f32,
                width: (b.x1 - b.x0) as f32,
                height: (b.y1 - b.y0) as f32,
            })
            .collect()
    }

    /// 计算光标矩形(文本 M4c,布局空间)。
    ///
    /// `byte_index` 越界钳制到文本尾;非 UTF-8 边界由 parley 游标吸附到最近簇。
    /// 光标宽度固定 2px(逻辑像素),高度取所在行高;空文本返回 `None`。
    pub fn caret_rect(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        byte_index: usize,
    ) -> Option<forma_kernel::Rect> {
        if text.is_empty() {
            return None;
        }
        let mut layout = self.build_layout_spans(text, spec, spans);
        layout.break_all_lines(available_width);
        let index = byte_index.min(text.len());
        let cursor = parley::Cursor::from_byte_index(&layout, index, parley::Affinity::Downstream);
        let b = cursor.geometry(&layout, 2.0);
        Some(forma_kernel::Rect {
            x: b.x0 as f32,
            y: b.y0 as f32,
            width: (b.x1 - b.x0) as f32,
            height: (b.y1 - b.y0) as f32,
        })
    }

    /// 提取整段文本的字形轮廓(逻辑像素,原点平移到 `origin`)。
    ///
    /// 与 [`TextEngine::measure`] 同源塑形:`available_width` 约束折行后
    /// 逐字形展开(ttf-parser),返回每条字形轮廓独立成 [`Path`] 的列表,
    /// 顺序即绘制序。空白字形/无轮廓字形跳过;不缓存(演示级开销)。
    pub fn outline(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> Vec<forma_kernel::Path> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut layout = self.build_layout(text, spec);
        layout.break_all_lines(available_width);

        let mut paths = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                let parley::layout::PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let font = run.run().font();
                let Ok(face) = ttf_parser::Face::parse(font.data.as_ref(), font.index) else {
                    continue;
                };
                for glyph in run.positioned_glyphs() {
                    if let Some(path) = crate::outline::glyph_path(
                        &face,
                        glyph.id,
                        spec.font_size,
                        origin.0 + glyph.x,
                        origin.1 + glyph.y,
                    ) {
                        paths.push(path);
                    }
                }
            }
        }
        paths
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::spec::TextStyleSpec;

    fn engine() -> TextEngine {
        let mut e = TextEngine::new();
        e.register_embedded_noto_sans();
        e
    }

    #[test]
    fn embedded_font_measures_deterministically() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let a = e.measure("FormaUI measure", &spec, None);
        let b = e.measure("FormaUI measure", &spec, None);
        assert_eq!(a, b, "同输入两次测量必须逐位一致");
        assert!(a.width > 0.0);
        assert!(a.height > 0.0);
    }

    // E-M7:同一引擎内同文本同字号、只改行高,不得命中旧行高的缓存布局。
    #[test]
    fn line_height_change_is_not_hidden_by_layout_cache() {
        let mut e = engine();
        let plain = TextStyleSpec::body();
        let text = "FormaUI line height must be part of the layout cache key";
        let a = e.measure(text, &plain, Some(160.0));
        let spaced = TextStyleSpec {
            line_height_px: Some(30.0),
            ..TextStyleSpec::body()
        };
        let b = e.measure(text, &spaced, Some(160.0));
        assert!(a.line_count > 1, "夹具应折成多行,实际 {}", a.line_count);
        assert_ne!(a.height, b.height, "行高 30 的布局不得复用默认行高的缓存");
        assert!(
            (b.height - 30.0 * a.line_count as f32).abs() < 1.0,
            "行高 30 时高 {}(行数 {})",
            b.height,
            a.line_count
        );
    }

    // 文本 M4b:选区矩形覆盖选中字符;空选区/越界不产生矩形。
    #[test]
    fn selection_rects_cover_selected_portion() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "hello world";
        let rects = e.selection_rects(text, &spec, &[], Some(400.0), 0, 5);
        assert_eq!(rects.len(), 1, "单行选区一条矩形: {rects:?}");
        let r = rects[0];
        assert!(r.width > 0.0 && r.height > 0.0);
        let total = e.measure(text, &spec, Some(400.0)).width;
        assert!(r.width < total, "选中前 5 字符不应覆盖全宽");
    }

    #[test]
    fn collapsed_selection_yields_no_rects() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "hello";
        assert!(e.selection_rects(text, &spec, &[], None, 2, 2).is_empty());
        let rects = e.selection_rects(text, &spec, &[], None, 3, 99);
        assert!(rects.len() <= 1, "越界 end 钳制到文本末尾: {rects:?}");
    }

    // 文本 M4c:光标矩形落在字节索引处,前缀越长 x 越大;空文本无光标。
    #[test]
    fn caret_rect_tracks_byte_index() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "hello world";
        let start = e
            .caret_rect(text, &spec, &[], Some(400.0), 0)
            .expect("光标");
        let later = e
            .caret_rect(text, &spec, &[], Some(400.0), 6)
            .expect("光标");
        assert!(start.height > 0.0 && later.height > 0.0);
        assert!(later.x > start.x, "字节索引越大光标越靠右");
        let total = e.measure(text, &spec, Some(400.0)).width;
        assert!(later.x < total, "光标不应越过行尾");
        assert!(e.caret_rect("", &spec, &[], Some(400.0), 0).is_none());
    }

    #[test]
    fn empty_text_measures_zero() {
        let mut e = engine();
        let m = e.measure("", &TextStyleSpec::body(), None);
        assert_eq!(m, TextMeasurement::EMPTY);
    }

    #[test]
    fn narrower_constraint_yields_more_lines() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "the quick brown fox jumps over the lazy dog";
        let wide = e.measure(text, &spec, Some(400.0));
        let narrow = e.measure(text, &spec, Some(80.0));
        assert!(narrow.line_count > wide.line_count);
        assert!(narrow.width <= 80.0 + 1.0, "折行后不得显著超约束");
    }

    #[test]
    fn min_content_is_at_most_max_content() {
        let mut e = engine();
        let m = e.measure("aa bb cc", &TextStyleSpec::body(), None);
        assert!(m.min_content_width <= m.max_content_width);
        assert!(m.min_content_width > 0.0);
    }

    #[test]
    fn second_measure_within_two_widths_hits_cache() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "cache hit path";
        let _ = e.measure(text, &spec, Some(120.0));
        let stats_after_first = e.cache_stats();
        let _ = e.measure(text, &spec, Some(120.0));
        let stats_after_second = e.cache_stats();
        assert!(
            stats_after_second.break_hits > stats_after_first.break_hits,
            "同键同宽第二次必须 L2 命中"
        );
    }

    #[test]
    fn rich_span_overrides_size_and_weight_for_the_run() {
        let mut e = TextEngine::new();
        let spec = TextStyleSpec::body();
        let text = "富文本";
        let base = e.measure(text, &spec, None);
        let spans = [TextSpanSpec {
            start: 0,
            end: text.len() as u32,
            weight: 700,
            size: 28.0,
        }];
        let rich = e.measure_rich(text, &spec, &spans, None);
        assert!(
            rich.height > base.height,
            "span 字号 28 的行高应高于基础 14:base={} rich={}",
            base.height,
            rich.height
        );
        assert!(rich.width > 0.0);
        let paths = e.outline_rich(text, &spec, &spans, None, (0.0, 0.0));
        assert_eq!(paths.len(), 3, "三个汉字各一条轮廓");
    }

    #[test]
    fn invalid_span_boundaries_are_skipped_without_panic() {
        let mut e = TextEngine::new();
        let spec = TextStyleSpec::body();
        // 字节 1 处于「富」的 UTF-8 序列中间,非法边界必须被跳过。
        let spans = [TextSpanSpec {
            start: 1,
            end: 3,
            weight: 700,
            size: 28.0,
        }];
        let m = e.measure_rich("富文本", &spec, &spans, None);
        assert!(m.height > 0.0);
    }

    #[test]
    fn cjk_text_measures_with_embedded_fallback_font() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let m = e.measure("布局引擎", &spec, None);
        assert!(m.width > 0.0);
        assert!(m.height > 0.0);
        assert_eq!(m, e.measure("布局引擎", &spec, None), "CJK 度量必须确定");
    }

    #[test]
    fn cjk_outlines_use_embedded_fallback_font() {
        let mut e = engine();
        let paths = e.outline("布局引擎", &TextStyleSpec::body(), None, (0.0, 0.0));
        assert_eq!(paths.len(), 4, "四个汉字应各产生一条轮廓");
        assert!(
            paths.iter().all(|p| !p.commands.is_empty()),
            "CJK 字形必须由内嵌回退字体给出真实轮廓"
        );
    }

    #[test]
    fn mixed_latin_and_cjk_outlines_both_runs() {
        let mut e = engine();
        let paths = e.outline("A中", &TextStyleSpec::body(), None, (0.0, 0.0));
        assert_eq!(paths.len(), 2, "拉丁与 Han 两个塑形 run 各出一个轮廓");
        assert!(paths.iter().all(|p| !p.commands.is_empty()));
    }

    #[test]
    fn outlines_ascii_glyphs_as_paths() {
        let mut e = engine();
        let paths = e.outline("A", &TextStyleSpec::body(), None, (10.0, 20.0));
        assert!(!paths.is_empty(), "ASCII 字形必须产生轮廓");
        assert!(paths.iter().all(|p| !p.commands.is_empty()));
    }

    #[test]
    fn outlines_empty_text_yields_no_paths() {
        let mut e = engine();
        assert!(
            e.outline("", &TextStyleSpec::body(), None, (0.0, 0.0))
                .is_empty()
        );
    }

    #[test]
    fn small_capacity_engine_still_measures_correctly() {
        let mut e = TextEngine::with_cache_capacity(1);
        e.register_embedded_noto_sans();
        let spec = TextStyleSpec::body();
        let a = e.measure("x", &spec, None);
        let b = e.measure("yy", &spec, None);
        assert_ne!(a, b);
    }
}
