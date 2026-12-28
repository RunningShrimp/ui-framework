//! Parley 文本测量引擎([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03 §2](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。

use std::collections::HashMap;
use std::sync::Arc;

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily as ParleyFontFamily, FontStyle,
    GenericFamily, LayoutContext, LineHeight, StyleProperty,
    fontique::{Blob, FontWeight},
};
use ttf_parser::Tag;

use crate::cache::{CacheStats, ShapeCache, TextMeasurement};
use crate::editing::{grapheme_boundaries, snap_to_grapheme_boundary};
use crate::outline::{DEFAULT_ITALIC_SKEW, FontFaceMeta, GlyphOutline, OutlineSynthesis};
use crate::spec::{
    FontFamily, MAX_SHAPE_CACHE_ENTRIES, TextAlign, TextCacheKey, TextOverflow, TextSpanSpec,
    TextSpec, TextStyleSpec,
};

/// 单个带前景色的字形轮廓(ADR-021 多 Span 富文本)。
#[derive(Clone, Debug, PartialEq)]
pub struct StyledGlyph {
    /// 字形矢量轮廓(已平移至 `origin` 空间)。
    pub path: forma_kernel::Path,
    /// 可选前景色(RGBA8);`None` 表示回退节点默认文本色。
    pub color: Option<[u8; 4]>,
}

/// 单条已定位字形运行批次及其可选富文本色覆盖与保守包围盒（SPEC-V3-01-R2）。
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedGlyphRun {
    /// 连续字形运行批次数据（直接装入 `SceneItem::GlyphRun`）。
    pub run: forma_kernel::GlyphRunData,
    /// 保守包围盒（设备像素，左上原点）。
    pub bounds: forma_kernel::Rect,
    /// 可选富文本前景色覆盖（`None` = 渲染期取节点默认墨色）。
    pub color_override: Option<[u8; 4]>,
}

/// 多 Span 富文本字形运行输出（SPEC-V3-01-R2）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapedGlyphRuns {
    /// 已定位字形运行批次序列。
    pub runs: Vec<ShapedGlyphRun>,
    /// 连续 Span 背景高亮矩形与颜色(RGBA8)。
    pub backgrounds: Vec<(forma_kernel::Rect, [u8; 4])>,
    /// 连续 Span 下划线矩形与颜色(RGBA8)。
    pub underlines: Vec<(forma_kernel::Rect, [u8; 4])>,
}

/// 将 `fontique::Blob::id()` 映射为非零单调字体 ID。
#[inline]
fn non_zero_font_id(raw_id: u64) -> u64 {
    let id = raw_id.wrapping_add(1);
    if id == 0 { 1 } else { id }
}

/// 多 Span 富文本塑形输出:字形前景色、背景高亮与下划线矩形(ADR-021)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyledOutline {
    /// 带可选前景色的字形轮廓序列。
    pub glyphs: Vec<StyledGlyph>,
    /// 连续 Span 背景高亮矩形与颜色(RGBA8)。
    pub backgrounds: Vec<(forma_kernel::Rect, [u8; 4])>,
    /// 连续 Span 下划线矩形与颜色(RGBA8)。
    pub underlines: Vec<(forma_kernel::Rect, [u8; 4])>,
}

/// 下划线默认颜色(当 span 开启 `underline` 但未指定前景色时使用)。
const DEFAULT_UNDERLINE_RGBA: [u8; 4] = [128, 128, 128, 255];

/// `collect_outlines` 的输出目标(私有枚举,区分富文本装饰输出与轮廓元数据输出)。
enum OutlineSink<'a> {
    Styled(&'a mut StyledOutline),
    Meta(&'a mut Vec<GlyphOutline>),
}

/// `layout_with_overflow_and_widths` 的返回值,避免四元组触发 `type_complexity`。
struct OverflowLayout {
    text: String,
    layout: parley::Layout<[u8; 4]>,
    truncated: bool,
    content_widths: Option<(f32, f32)>,
}

/// 按 UTF-8 安全字节范围查找覆盖 `byte_offset` 的活动 span(后者覆盖前者)。
#[inline]
fn active_span_at(spans: &[TextSpanSpec], text: &str, byte_offset: usize) -> Option<TextSpanSpec> {
    if spans.is_empty() || text.is_empty() {
        return None;
    }
    let clamped = byte_offset.min(text.len());
    let mut found = None;
    for &span in spans {
        let start = (span.start as usize).min(text.len());
        let end = (span.end as usize).min(text.len());
        if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if clamped >= start && clamped < end {
            found = Some(span);
        }
    }
    found
}

/// 合并同一行内相邻且同色的水平矩形(减少绘制调用数)。
#[inline]
fn push_merged_rect(
    out: &mut Vec<(forma_kernel::Rect, [u8; 4])>,
    rect: forma_kernel::Rect,
    rgba: [u8; 4],
) {
    if rect.width <= 0.0 || rect.height <= 0.0 || rgba[3] == 0 {
        return;
    }
    if let Some((last_rect, last_color)) = out.last_mut()
        && *last_color == rgba
        && (last_rect.y - rect.y).abs() < 0.01
        && (last_rect.height - rect.height).abs() < 0.01
        && rect.x >= last_rect.x
        && rect.x <= last_rect.x + last_rect.width + 1.0
    {
        let right = (last_rect.x + last_rect.width).max(rect.x + rect.width);
        last_rect.width = right - last_rect.x;
        return;
    }
    out.push((rect, rgba));
}

/// 内嵌 Noto Sans Regular 的字体族名。
const EMBEDDED_FAMILY: &str = "Noto Sans";

/// 等宽回退布局的半角步进比率(相对 `font_size`)。
const MONO_CELL_EM: f32 = 0.6;

/// 省略号字符(`U+2026`)。
const ELLIPSIS: &str = "…";

/// 判断字符是否属于东亚全宽/Emoji(等宽回退下占 2 格)。
#[inline]
fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE1F
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F000..=0x1FAFF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

/// 计算单字符在等宽回退模式下的步进格数(0=组合记号,1=半角,2=全宽/Emoji)。
#[inline]
fn mono_cell_units(text: &str) -> f32 {
    let mut max_units = 0.0_f32;
    for ch in text.chars() {
        let units = if is_wide_char(ch) {
            2.0
        } else if ch == '\n' || ch == '\r' || ch == '\u{200D}' {
            0.0
        } else {
            1.0
        };
        if units > max_units {
            max_units = units;
        }
    }
    max_units
}

/// 将 [`TextAlign`] 映射为 Parley [`Alignment`]。
#[inline]
fn to_parley_alignment(align: TextAlign) -> Alignment {
    match align {
        TextAlign::Start => Alignment::Start,
        TextAlign::Center => Alignment::Center,
        TextAlign::End => Alignment::End,
        TextAlign::Justify => Alignment::Justify,
    }
}

/// 文本测量引擎:Parley 塑形 + O(1) 有界 LRU 缓存 + 字体面元数据缓存。
///
/// `FontContext`/`LayoutContext` 为引擎内部态,不对外借用(红线 4);
/// 公共 API 只收发 owned 值。确定性契约:同输入(文本×样式×内嵌字体)
/// 必得逐位相同输出——`quantize=true` 固定量化,内嵌字体绕开系统
/// 字体差异,macOS 与 Linux 容器度量一致。
pub struct TextEngine {
    font_ctx: FontContext,
    layout_ctx: LayoutContext<[u8; 4]>,
    cache: ShapeCache,
    /// 已解析字体面元数据缓存,键为 `(font.data.id(), font.index)`。
    face_cache: HashMap<(u64, u32), FontFaceMeta>,
    /// 按非零 `font_id` 索引的字体原始字节共享句柄(仅在首次塑形命中时拷贝一次)。
    font_blobs: HashMap<u64, Arc<[u8]>>,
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
            face_cache: HashMap::new(),
            font_blobs: HashMap::new(),
        }
    }

    /// 按 `font_id` 读取已塑形字体的共享原始字节（供 CPU/GPU 渲染后端注册；SPEC-V3-01-R2）。
    #[must_use]
    pub fn font_bytes(&self, font_id: u64) -> Option<Arc<[u8]>> {
        self.font_blobs.get(&font_id).map(Arc::clone)
    }

    /// 注册内嵌 Noto Sans 拉丁字体,并把内嵌 Noto Sans SC 设为 Han 脚本
    /// 的回退族(OFL 1.1,`assets/NotoSans-Regular.ttf` 与
    /// `assets/NotoSansSC-Regular.otf`)。
    ///
    /// 受 `embedded-latin-font` 与 `embedded-cjk-font` feature 门控:
    /// 关闭对应 feature 时跳过内嵌二进制与注册,回退至系统/fontique 字体解析。
    /// 同时将内嵌 Noto Sans 追加为通用族(`SansSerif`/`Serif`/`Monospace`/`SystemUi`)
    /// 的尾部回退,确保无系统字体的最小化 Linux 容器或 wasm 宿主也能正常塑形。
    pub fn register_embedded_noto_sans(&mut self) {
        #[cfg(feature = "embedded-latin-font")]
        {
            const LATIN_TTF: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");
            let latin: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(LATIN_TTF);
            let registered = self
                .font_ctx
                .collection
                .register_fonts(Blob::new(latin), None);
            debug_assert!(!registered.is_empty(), "内嵌字体必须可注册");
            if let Some((latin_family, _)) = registered.first() {
                for generic in [
                    GenericFamily::SansSerif,
                    GenericFamily::Serif,
                    GenericFamily::Monospace,
                    GenericFamily::SystemUi,
                ] {
                    self.font_ctx
                        .collection
                        .append_generic_families(generic, core::iter::once(*latin_family));
                }
            }
        }

        #[cfg(feature = "embedded-cjk-font")]
        {
            use parley::fontique::{FallbackKey, Script};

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

    /// 当前已缓存的字体面元数据数量(可观测与测试用)。
    pub fn cached_face_count(&self) -> usize {
        self.face_cache.len()
    }

    /// 测量文本(向后兼容入口,委托给 [`Self::measure_rich`])。
    ///
    /// * `available_width = None` → 不限宽测量(自然宽/行数)。
    /// * `available_width = Some(w)` → 以 w 约束折行。
    pub fn measure(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        available_width: Option<f32>,
    ) -> TextMeasurement {
        self.measure_rich(text, spec, &[], available_width)
    }

    /// 富文本测量(文本 M4):基础样式 + span 覆盖;空 span 时复用 O(1) LRU 缓存。
    pub fn measure_rich(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> TextMeasurement {
        self.measure_spec_rich(text, &TextSpec::from(spec), spans, available_width)
    }

    /// 以完整 [`TextSpec`] 测量文本(支持字体族、对齐、最大行数、省略号、HiDPI `scale_factor`)。
    pub fn measure_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        available_width: Option<f32>,
    ) -> TextMeasurement {
        self.measure_spec_rich(text, spec, &[], available_width)
    }

    /// 完整 [`TextSpec`] 富文本测量实现。
    pub fn measure_spec_rich(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> TextMeasurement {
        if text.is_empty() {
            return TextMeasurement::EMPTY;
        }
        let width_opt = available_width.or(spec.available_width);
        let cache_key = TextCacheKey::from_spec_with_spans(text, spec, spans);
        match width_opt {
            None => {
                if let Some(m) = self.cache.unconstrained(&cache_key) {
                    return m;
                }
            }
            Some(w) => {
                if let Some(m) = self.cache.constrained(&cache_key, w) {
                    return m;
                }
            }
        }

        let (m, layout_to_store) = self.measure_uncached(text, spec, spans, width_opt);
        match width_opt {
            None => self
                .cache
                .store_unconstrained(cache_key, m, layout_to_store),
            Some(w) => self
                .cache
                .store_constrained(cache_key, w, m, layout_to_store),
        }
        m
    }

    /// 当文本超出 `available_width` / `max_lines` 且启用 [`TextOverflow::Ellipsis`] 时,
    /// 按字素簇边界截断并附加 `'…'`,返回实际显示文本。
    pub fn truncate_with_ellipsis(
        &mut self,
        text: &str,
        spec: &TextSpec,
        available_width: Option<f32>,
    ) -> String {
        let (effective, _, _) =
            self.layout_with_overflow(text, spec, &[], available_width.or(spec.available_width));
        effective
    }

    /// 无缓存度量:单次构建布局 → 计算内容宽 → 折行/行数/省略号 → 等宽修正 → 读数。
    fn measure_uncached(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> (TextMeasurement, Option<parley::Layout<[u8; 4]>>) {
        let out = self.layout_with_overflow_and_widths(text, spec, spans, available_width, true);
        let (nat_min, nat_max) = out.content_widths.unwrap_or((0.0, 0.0));
        let mono_adjusted = if spec.font_family == FontFamily::Monospace && !spec.embedded_noto {
            self.measure_monospace_fallback(&out.text, spec, &out.layout)
        } else {
            None
        };

        let (width, min_w, max_w) = match mono_adjusted {
            Some(mw) => (mw, nat_min.min(mw), mw),
            None => (out.layout.width(), nat_min, nat_max),
        };
        let height = out.layout.height();
        let line_count = out.layout.len() as u32;
        let first_baseline = out.layout.first_baseline();

        let m = TextMeasurement {
            width,
            height,
            line_count,
            min_content_width: if out.truncated {
                min_w.min(width)
            } else {
                min_w
            },
            max_content_width: max_w,
            first_baseline,
        };
        let layout_to_cache = (!out.truncated).then_some(out.layout);
        (m, layout_to_cache)
    }

    /// 若 `Monospace` 实际回退到了非等宽字体,按固定步进计算总行宽。
    fn measure_monospace_fallback(
        &mut self,
        text: &str,
        spec: &TextSpec,
        layout: &parley::Layout<[u8; 4]>,
    ) -> Option<f32> {
        let scale = spec.effective_scale();
        let cell_advance = spec.effective_font_size() * MONO_CELL_EM * scale;
        let mut any_non_mono = false;
        let mut max_line_width = 0.0_f32;
        for line in layout.lines() {
            let mut line_w = 0.0_f32;
            for run in line.runs() {
                let meta = self.face_meta_for_font(run.font());
                if !meta.is_some_and(|m| m.monospaced) {
                    any_non_mono = true;
                    for cluster in run.clusters() {
                        let range = cluster.text_range();
                        if let Some(slice) = text.get(range) {
                            line_w += mono_cell_units(slice) * cell_advance;
                        }
                    }
                } else {
                    line_w += run.advance();
                }
            }
            if line_w > max_line_width {
                max_line_width = line_w;
            }
        }
        any_non_mono.then_some(max_line_width)
    }

    /// 获取或缓存字体面元数据(避免每帧每 run 重复扫描 raw TTF 表)。
    fn face_meta_for_font(&mut self, font: &parley::FontData) -> Option<FontFaceMeta> {
        let key = (font.data.id(), font.index);
        if let Some(&meta) = self.face_cache.get(&key) {
            return Some(meta);
        }
        let face = ttf_parser::Face::parse(font.data.as_ref(), font.index).ok()?;
        let meta = FontFaceMeta::from_face(&face);
        self.face_cache.insert(key, meta);
        Some(meta)
    }

    /// 应用 `available_width`、`max_lines` 与 `TextOverflow::Ellipsis` 生成最终布局。
    fn layout_with_overflow(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> (String, parley::Layout<[u8; 4]>, bool) {
        let out = self.layout_with_overflow_and_widths(text, spec, spans, available_width, false);
        (out.text, out.layout, out.truncated)
    }

    /// 复用单次构建的 Parley 布局完成可选内容宽计算与折行/截断,避免 `measure_uncached` 双倍塑形。
    fn layout_with_overflow_and_widths(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        compute_widths: bool,
    ) -> OverflowLayout {
        let scale = spec.effective_scale();
        let scaled_width = available_width
            .filter(|w| w.is_finite() && *w >= 0.0)
            .map(|w| w * scale);

        let mut layout = self.build_layout_spec_spans(text, spec, spans);
        // 在 `break_all_lines` 前读取未折行自然内容宽,`calculate_content_widths` 为只读借用。
        let content_widths = compute_widths.then(|| {
            let widths = layout.calculate_content_widths();
            (widths.min, widths.max)
        });
        layout.set_alignment(to_parley_alignment(spec.align), AlignmentOptions::default());

        let max_lines = spec.max_lines;
        if let Some(0) = max_lines {
            let empty_layout = self.build_layout_spec_spans("", spec, &[]);
            return OverflowLayout {
                text: String::new(),
                layout: empty_layout,
                truncated: !text.is_empty(),
                content_widths,
            };
        }

        layout.break_all_lines(scaled_width);

        let exceeds_lines = max_lines.is_some_and(|limit| layout.len() > limit);
        let exceeds_width = scaled_width.is_some_and(|w| layout.width() > w + 0.5);
        let overflows = exceeds_lines || exceeds_width;

        if !overflows {
            return OverflowLayout {
                text: text.to_owned(),
                layout,
                truncated: false,
                content_widths,
            };
        }

        if spec.overflow == TextOverflow::Clip {
            if let Some(limit) = max_lines
                && layout.len() > limit
            {
                let mut clipped = self.build_layout_spec_spans(text, spec, spans);
                clipped.set_alignment(to_parley_alignment(spec.align), AlignmentOptions::default());
                let max_adv = scaled_width.unwrap_or(f32::MAX);
                let mut breaker = clipped.break_lines();
                breaker.state_mut().set_layout_max_advance(max_adv);
                breaker.state_mut().set_line_max_advance(max_adv);
                for _ in 0..limit {
                    if breaker.break_next().is_none() {
                        break;
                    }
                }
                breaker.finish();
                return OverflowLayout {
                    text: text.to_owned(),
                    layout: clipped,
                    truncated: true,
                    content_widths,
                };
            }
            return OverflowLayout {
                text: text.to_owned(),
                layout,
                truncated: true,
                content_widths,
            };
        }

        // Ellipsis 截断:二分查找能在 allowed lines 与 scaled_width 内放下 `prefix + "…"` 的最大字素边界。
        let line_limit = max_lines.unwrap_or(usize::MAX);
        let candidate_end = if exceeds_lines {
            max_lines
                .and_then(|limit| layout.get(limit.saturating_sub(1)))
                .map_or(text.len(), |line| line.text_range().end)
        } else {
            text.len()
        };
        let bounds = grapheme_boundaries(text);
        let hi_idx = bounds
            .iter()
            .position(|&b| b >= candidate_end)
            .unwrap_or(bounds.len().saturating_sub(1));

        let mut lo = 0_usize;
        let mut hi = hi_idx;
        let mut best: Option<(String, parley::Layout<[u8; 4]>)> = None;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let cut = bounds.get(mid).copied().unwrap_or(0);
            let prefix = text.get(..cut).unwrap_or("").trim_end();
            let candidate = format!("{prefix}{ELLIPSIS}");
            let mut try_layout = self.build_layout_spec_spans(&candidate, spec, &[]);
            try_layout.set_alignment(to_parley_alignment(spec.align), AlignmentOptions::default());
            try_layout.break_all_lines(scaled_width);
            let fits_lines = try_layout.len() <= line_limit;
            let fits_width = scaled_width.is_none_or(|w| try_layout.width() <= w + 0.5);
            if fits_lines && fits_width {
                best = Some((candidate, try_layout));
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }

        if let Some((truncated_text, truncated_layout)) = best {
            OverflowLayout {
                text: truncated_text,
                layout: truncated_layout,
                truncated: true,
                content_widths,
            }
        } else {
            let mut fallback_layout = self.build_layout_spec_spans(ELLIPSIS, spec, &[]);
            fallback_layout
                .set_alignment(to_parley_alignment(spec.align), AlignmentOptions::default());
            fallback_layout.break_all_lines(scaled_width);
            OverflowLayout {
                text: ELLIPSIS.to_owned(),
                layout: fallback_layout,
                truncated: true,
                content_widths,
            }
        }
    }

    /// 构建完整 [`TextSpec`] 与富文本 span 对应的 Parley 未折行布局。
    fn build_layout_spec_spans(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
    ) -> parley::Layout<[u8; 4]> {
        let scale = spec.effective_scale();
        let mut builder = self.layout_ctx.ranged_builder(
            &mut self.font_ctx,
            text,
            scale,
            true, // quantize:跨平台逐位一致
        );
        let parley_family = if spec.embedded_noto {
            ParleyFontFamily::named(EMBEDDED_FAMILY)
        } else {
            match &spec.font_family {
                FontFamily::SystemUi => ParleyFontFamily::from(GenericFamily::SystemUi),
                FontFamily::SansSerif => ParleyFontFamily::from(GenericFamily::SansSerif),
                FontFamily::Serif => ParleyFontFamily::from(GenericFamily::Serif),
                FontFamily::Monospace => ParleyFontFamily::from(GenericFamily::Monospace),
                FontFamily::Named(name) => ParleyFontFamily::named(name.as_str()),
            }
        };
        builder.push_default(StyleProperty::FontFamily(parley_family));
        builder.push_default(StyleProperty::FontSize(spec.effective_font_size()));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(f32::from(
            spec.weight,
        ))));
        builder.push_default(StyleProperty::FontStyle(if spec.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }));
        if let Some(px) = spec.effective_line_height() {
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
            if span.italic {
                builder.push(StyleProperty::FontStyle(FontStyle::Italic), start..end);
            }
            if span.underline {
                builder.push(StyleProperty::Underline(true), start..end);
            }
            if let Some(color) = span.color {
                builder.push(StyleProperty::Brush(color), start..end);
            }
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
        self.outline_spec_meta(text, &TextSpec::from(spec), spans, available_width, origin)
            .into_iter()
            .map(|g| g.path)
            .collect()
    }

    /// 提取整段文本的字形轮廓(向后兼容入口,委托给 [`Self::outline_rich`])。
    pub fn outline(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> Vec<forma_kernel::Path> {
        self.outline_rich(text, spec, &[], available_width, origin)
    }

    /// 以完整 [`TextSpec`] 提取字形轮廓(应用对齐、省略号、可变轴及合成粗/斜变换)。
    pub fn outline_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> Vec<forma_kernel::Path> {
        self.outline_spec_meta(text, spec, &[], available_width, origin)
            .into_iter()
            .map(|g| g.path)
            .collect()
    }

    /// 提取多 Span 富文本的带色字形轮廓、背景高亮与下划线矩形(ADR-021)。
    ///
    /// 使用包含 `spans` 的 [`TextCacheKey`] 命中 O(1) 布局缓存,
    /// 滚动长代码/富文本视图时避免重复塑形。
    pub fn outline_styled(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> StyledOutline {
        self.outline_styled_spec(text, &TextSpec::from(spec), spans, available_width, origin)
    }

    /// 以完整 [`TextSpec`] 提取多 Span 富文本带色字形、背景与下划线(ADR-021)。
    pub fn outline_styled_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> StyledOutline {
        let mut out = StyledOutline::default();
        self.collect_outlines(
            text,
            spec,
            spans,
            available_width,
            origin,
            OutlineSink::Styled(&mut out),
        );
        out
    }

    /// 以完整 [`TextSpec`] 提取带合成/可变轴元数据的字形轮廓列表(`SPEC-03-R2.2`)。
    pub fn outline_spec_meta(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> Vec<GlyphOutline> {
        let mut outlines = Vec::new();
        self.collect_outlines(
            text,
            spec,
            spans,
            available_width,
            origin,
            OutlineSink::Meta(&mut outlines),
        );
        outlines
    }

    /// 提取多 Span 富文本的 [`GlyphRunData`](forma_kernel::GlyphRunData) 批次与装饰矩形（SPEC-V3-01-R2）。
    ///
    /// 与 `outline_styled` 共享 `ShapeCache::layout`，但不再逐字形提取矢量 `Path`。
    pub fn shape_glyph_runs(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> ShapedGlyphRuns {
        self.shape_glyph_runs_spec(text, &TextSpec::from(spec), spans, available_width, origin)
    }

    /// 以完整 [`TextSpec`] 提取 [`GlyphRunData`](forma_kernel::GlyphRunData) 批次（SPEC-V3-01-R2）。
    pub fn shape_glyph_runs_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
    ) -> ShapedGlyphRuns {
        let mut out = ShapedGlyphRuns::default();
        if text.is_empty() {
            return out;
        }
        let width_opt = available_width.or(spec.available_width);
        let cache_key = TextCacheKey::from_spec_with_spans(text, spec, spans);
        let (effective_text, layout) =
            if let Some(cached) = self.cache.layout(&cache_key, width_opt) {
                (text.to_owned(), cached)
            } else {
                let (eff, lay, truncated) = self.layout_with_overflow(text, spec, spans, width_opt);
                if !truncated {
                    self.cache.store_layout(cache_key, width_opt, lay.clone());
                }
                (eff, lay)
            };
        let scale = spec.effective_scale();
        let force_mono = spec.font_family == FontFamily::Monospace && !spec.embedded_noto;

        for line in layout.lines() {
            let lm = line.metrics();
            let line_top = origin.1 + lm.block_min_coord;
            let line_height =
                (lm.block_max_coord - lm.block_min_coord).max(spec.effective_font_size());
            let baseline_y = origin.1 + lm.baseline;
            let y_top = line_top;
            let y_bot = line_top + line_height;
            let mut cursor_x = lm.offset + lm.inline_min_coord;

            for run in line.runs() {
                let font = run.font();
                let Some(meta) = self.face_meta_for_font(font) else {
                    cursor_x += run.advance();
                    continue;
                };
                let font_id = non_zero_font_id(font.data.id());
                self.font_blobs
                    .entry(font_id)
                    .or_insert_with(|| Arc::<[u8]>::from(font.data.as_ref()));
                let size = run.font_size();
                if !size.is_finite() || size <= 0.0 {
                    cursor_x += run.advance();
                    continue;
                }
                let variations: Vec<(u32, f32)> = {
                    let coords = run.normalized_coords();
                    if coords.is_empty() {
                        Vec::new()
                    } else {
                        coords
                            .iter()
                            .enumerate()
                            .map(|(i, &c)| (i as u32, c.to_f32()))
                            .collect()
                    }
                };

                let mut active_color: Option<[u8; 4]> = None;
                let mut cur_glyphs: Vec<forma_kernel::PositionedGlyph> = Vec::new();
                let mut min_x = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let flush_run = |out: &mut ShapedGlyphRuns,
                                 glyphs: &mut Vec<forma_kernel::PositionedGlyph>,
                                 color: Option<[u8; 4]>,
                                 lo_x: &mut f32,
                                 hi_x: &mut f32| {
                    if glyphs.is_empty() {
                        return;
                    }
                    let x0 = if lo_x.is_finite() { *lo_x } else { origin.0 };
                    let x1 = if hi_x.is_finite() { *hi_x } else { x0 };
                    out.runs.push(ShapedGlyphRun {
                        run: forma_kernel::GlyphRunData {
                            font_id,
                            font_index: font.index,
                            font_size: size,
                            rgba: color.unwrap_or([0, 0, 0, 255]),
                            is_color: meta.is_color_font,
                            variations: variations.clone(),
                            glyphs: core::mem::take(glyphs),
                        },
                        bounds: forma_kernel::Rect {
                            x: x0,
                            y: y_top,
                            width: (x1 - x0).max(0.0),
                            height: (y_bot - y_top).max(size),
                        },
                        color_override: color,
                    });
                    *lo_x = f32::INFINITY;
                    *hi_x = f32::NEG_INFINITY;
                };

                for cluster in run.visual_clusters() {
                    let span = if spans.is_empty() {
                        None
                    } else {
                        active_span_at(spans, &effective_text, cluster.text_range().start)
                    };
                    let fg_color = span.and_then(|s| s.color);
                    let (cluster_x, cluster_w, glyph_base_x) = if force_mono && !meta.monospaced {
                        let cell_advance = spec.effective_font_size() * MONO_CELL_EM * scale;
                        let units = effective_text
                            .get(cluster.text_range())
                            .map_or(1.0, mono_cell_units);
                        let cell_w = units * cell_advance;
                        let cx = cursor_x;
                        cursor_x += cell_w;
                        (cx, cell_w, cx + (cell_w - cluster.advance()) * 0.5)
                    } else {
                        let cx = cursor_x;
                        let cw = cluster.advance();
                        cursor_x += cw;
                        (cx, cw, cx)
                    };

                    if let Some(bg) = span.and_then(|s| s.background) {
                        push_merged_rect(
                            &mut out.backgrounds,
                            forma_kernel::Rect {
                                x: origin.0 + cluster_x,
                                y: line_top,
                                width: cluster_w,
                                height: line_height,
                            },
                            bg,
                        );
                    }
                    if span.is_some_and(|s| s.underline) {
                        push_merged_rect(
                            &mut out.underlines,
                            forma_kernel::Rect {
                                x: origin.0 + cluster_x,
                                y: baseline_y + 2.0,
                                width: cluster_w,
                                height: 1.25,
                            },
                            fg_color.unwrap_or(DEFAULT_UNDERLINE_RGBA),
                        );
                    }

                    if !cur_glyphs.is_empty() && fg_color != active_color {
                        flush_run(
                            &mut out,
                            &mut cur_glyphs,
                            active_color,
                            &mut min_x,
                            &mut max_x,
                        );
                    }
                    active_color = fg_color;

                    let mut gx = glyph_base_x;
                    for glyph in cluster.glyphs() {
                        let x = origin.0 + gx + glyph.x;
                        let y = baseline_y + glyph.y;
                        if x.is_finite() && y.is_finite() {
                            cur_glyphs.push(forma_kernel::PositionedGlyph {
                                glyph_id: glyph.id,
                                x,
                                y,
                            });
                            min_x = min_x.min(x);
                            max_x = max_x.max(x + glyph.advance.max(size * 0.5));
                        }
                        gx += glyph.advance;
                    }
                }
                flush_run(
                    &mut out,
                    &mut cur_glyphs,
                    active_color,
                    &mut min_x,
                    &mut max_x,
                );
            }
        }
        out
    }

    /// `outline_styled_spec` 与 `outline_spec_meta` 共享的字形轮廓提取实现。
    fn collect_outlines(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        origin: (f32, f32),
        mut sink: OutlineSink<'_>,
    ) {
        if text.is_empty() {
            return;
        }
        let width_opt = available_width.or(spec.available_width);
        let cache_key = TextCacheKey::from_spec_with_spans(text, spec, spans);
        let (effective_text, layout) =
            if let Some(cached) = self.cache.layout(&cache_key, width_opt) {
                (text.to_owned(), cached)
            } else {
                let (eff, lay, truncated) = self.layout_with_overflow(text, spec, spans, width_opt);
                if !truncated {
                    self.cache.store_layout(cache_key, width_opt, lay.clone());
                }
                (eff, lay)
            };
        let scale = spec.effective_scale();
        let force_mono = spec.font_family == FontFamily::Monospace && !spec.embedded_noto;

        for line in layout.lines() {
            let lm = line.metrics();
            let line_top = origin.1 + lm.block_min_coord;
            let line_height =
                (lm.block_max_coord - lm.block_min_coord).max(spec.effective_font_size());
            let baseline_y = origin.1 + lm.baseline;
            // Iterate `line.runs()` rather than `line.items()`: parley splits a single shaped
            // `Run` into multiple `GlyphRun` items when spans differ only in style/brush, so
            // walking `run.run().clusters()` per `GlyphRun` would re-emit the entire run once
            // per span.
            let mut cursor_x = lm.offset + lm.inline_min_coord;

            for run in line.runs() {
                let font = run.font();
                let Some(meta) = self.face_meta_for_font(font) else {
                    cursor_x += run.advance();
                    continue;
                };
                let Ok(mut face) = ttf_parser::Face::parse(font.data.as_ref(), font.index) else {
                    cursor_x += run.advance();
                    continue;
                };
                let size = run.font_size();
                let parley_synth = run.synthesis();

                let mut variable_weight_applied = false;
                let mut variable_italic_applied = false;
                if meta.is_variable {
                    if meta.has_wght_axis
                        && face
                            .set_variation(Tag::from_bytes(b"wght"), f32::from(spec.weight))
                            .is_some()
                    {
                        variable_weight_applied = true;
                    }
                    if spec.italic {
                        let applied_ital = meta.has_ital_axis
                            && face.set_variation(Tag::from_bytes(b"ital"), 1.0).is_some();
                        let applied_slnt = !applied_ital
                            && meta.has_slnt_axis
                            && face
                                .set_variation(Tag::from_bytes(b"slnt"), -12.0)
                                .is_some();
                        variable_italic_applied = applied_ital || applied_slnt;
                    }
                }

                let base_italic_skew = if let Some(deg) = parley_synth.skew() {
                    deg.to_radians().tan().abs().max(DEFAULT_ITALIC_SKEW * 0.5)
                } else if spec.italic && !meta.is_italic && !variable_italic_applied {
                    DEFAULT_ITALIC_SKEW
                } else {
                    0.0
                };
                let base_bold_offset = if parley_synth.embolden()
                    || (spec.weight >= 600 && meta.weight < 600 && !variable_weight_applied)
                {
                    (size * 0.035).max(0.4)
                } else {
                    0.0
                };

                for cluster in run.visual_clusters() {
                    let span = if matches!(sink, OutlineSink::Styled(_)) {
                        active_span_at(spans, &effective_text, cluster.text_range().start)
                    } else {
                        None
                    };
                    let fg_color = span.and_then(|s| s.color);
                    let italic_skew = if base_italic_skew > 0.0 {
                        base_italic_skew
                    } else if span.is_some_and(|s| s.italic)
                        && !meta.is_italic
                        && !variable_italic_applied
                    {
                        DEFAULT_ITALIC_SKEW
                    } else {
                        0.0
                    };
                    let bold_offset_px = if base_bold_offset > 0.0 {
                        base_bold_offset
                    } else if span.is_some_and(|s| s.weight >= 600)
                        && meta.weight < 600
                        && !variable_weight_applied
                    {
                        (size * 0.035).max(0.4)
                    } else {
                        0.0
                    };
                    let synthesis = OutlineSynthesis {
                        italic_skew,
                        bold_offset_px,
                        variable_weight_applied,
                        variable_italic_applied,
                        is_color_font: meta.is_color_font,
                    };

                    let (cluster_x, cluster_w, glyph_base_x) = if force_mono && !meta.monospaced {
                        let cell_advance = spec.effective_font_size() * MONO_CELL_EM * scale;
                        let units = effective_text
                            .get(cluster.text_range())
                            .map_or(1.0, mono_cell_units);
                        let cell_w = units * cell_advance;
                        let cx = cursor_x;
                        cursor_x += cell_w;
                        (cx, cell_w, cx + (cell_w - cluster.advance()) * 0.5)
                    } else {
                        let cx = cursor_x;
                        let cw = cluster.advance();
                        cursor_x += cw;
                        (cx, cw, cx)
                    };

                    if let OutlineSink::Styled(out) = &mut sink {
                        if let Some(bg) = span.and_then(|s| s.background) {
                            push_merged_rect(
                                &mut out.backgrounds,
                                forma_kernel::Rect {
                                    x: origin.0 + cluster_x,
                                    y: line_top,
                                    width: cluster_w,
                                    height: line_height,
                                },
                                bg,
                            );
                        }
                        if span.is_some_and(|s| s.underline) {
                            push_merged_rect(
                                &mut out.underlines,
                                forma_kernel::Rect {
                                    x: origin.0 + cluster_x,
                                    y: baseline_y + 2.0,
                                    width: cluster_w,
                                    height: 1.25,
                                },
                                fg_color.unwrap_or(DEFAULT_UNDERLINE_RGBA),
                            );
                        }
                    }

                    let mut gx = glyph_base_x;
                    for glyph in cluster.glyphs() {
                        if let Some(path) = crate::outline::glyph_path_with_synthesis(
                            &face,
                            glyph.id,
                            size,
                            origin.0 + gx + glyph.x,
                            baseline_y + glyph.y,
                            synthesis,
                        ) {
                            match &mut sink {
                                OutlineSink::Styled(out) => out.glyphs.push(StyledGlyph {
                                    path,
                                    color: fg_color,
                                }),
                                OutlineSink::Meta(outlines) => {
                                    outlines.push(GlyphOutline { path, synthesis });
                                }
                            }
                        }
                        gx += glyph.advance;
                    }
                }
            }
        }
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
        let mut layout = self.build_layout_spec_spans(text, &TextSpec::from(spec), spans);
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
    /// 光标宽度固定 2px(逻辑像素),高度取所在行高;空文本返回 `None`
    /// (空输入框请使用 [`Self::caret_rect_for_empty`])。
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
        let mut layout = self.build_layout_spec_spans(text, &TextSpec::from(spec), spans);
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

    /// 空输入框光标矩形(始终非空,`height > 0.0`, `width > 0.0`)。
    pub fn caret_rect_for_empty(&self, spec: &TextSpec) -> forma_kernel::Rect {
        let scale = spec.effective_scale();
        let font_size = spec.effective_font_size();
        let line_height = spec.effective_line_height().unwrap_or(font_size * 1.2);
        let width = 2.0 * scale;
        let x = match (spec.align, spec.available_width) {
            (TextAlign::Center, Some(w)) if w.is_finite() && w > 0.0 => (w * scale) * 0.5,
            (TextAlign::End, Some(w)) if w.is_finite() && w > 0.0 => (w * scale - width).max(0.0),
            _ => 0.0,
        };
        forma_kernel::Rect {
            x,
            y: 0.0,
            width,
            height: (line_height * scale).max(1.0),
        }
    }

    /// 按逻辑坐标 `(x, y)` 命中测试光标位置,返回合法字素簇/UTF-8 边界。
    pub fn point_to_caret(&mut self, text: &str, spec: &TextSpec, x: f32, y: f32) -> usize {
        if text.is_empty() {
            return 0;
        }
        let scale = spec.effective_scale();
        let (_, layout, _) = self.layout_with_overflow(text, spec, &[], spec.available_width);
        let cursor = parley::Cursor::from_point(&layout, x * scale, y * scale);
        snap_to_grapheme_boundary(text, cursor.index())
    }

    /// 将光标向上移动一行,可选保持 `preferred_x`(逻辑像素)。
    pub fn line_up(
        &mut self,
        text: &str,
        spec: &TextSpec,
        caret: usize,
        preferred_x: Option<f32>,
    ) -> usize {
        self.move_line_vertical(text, spec, caret, preferred_x, -1)
    }

    /// 将光标向下移动一行,可选保持 `preferred_x`(逻辑像素)。
    pub fn line_down(
        &mut self,
        text: &str,
        spec: &TextSpec,
        caret: usize,
        preferred_x: Option<f32>,
    ) -> usize {
        self.move_line_vertical(text, spec, caret, preferred_x, 1)
    }

    /// 跨行垂直光标移动共享实现。
    fn move_line_vertical(
        &mut self,
        text: &str,
        spec: &TextSpec,
        caret: usize,
        preferred_x: Option<f32>,
        delta: isize,
    ) -> usize {
        if text.is_empty() {
            return 0;
        }
        let scale = spec.effective_scale();
        let (_, layout, _) = self.layout_with_overflow(text, spec, &[], spec.available_width);
        let line_count = layout.len();
        if line_count == 0 {
            return 0;
        }
        let clamped_caret = snap_to_grapheme_boundary(text, caret);
        let cursor =
            parley::Cursor::from_byte_index(&layout, clamped_caret, parley::Affinity::Downstream);
        let geom = cursor.geometry(&layout, 0.0);
        let mid_y = ((geom.y0 + geom.y1) * 0.5) as f32;
        let current_line = layout
            .lines()
            .position(|line| {
                let m = line.metrics();
                mid_y >= m.block_min_coord && mid_y < m.block_max_coord
            })
            .unwrap_or(line_count - 1);

        let target_line = if delta < 0 {
            if current_line == 0 {
                return 0;
            }
            current_line - 1
        } else {
            if current_line + 1 >= line_count {
                return text.len();
            }
            current_line + 1
        };

        let Some(line) = layout.get(target_line) else {
            return clamped_caret;
        };
        let target_x = preferred_x.map_or(geom.x0 as f32, |px| px * scale);
        let target_y = (line.metrics().block_min_coord + line.metrics().block_max_coord) * 0.5;
        let next_cursor = parley::Cursor::from_point(&layout, target_x, target_y);
        snap_to_grapheme_boundary(text, next_cursor.index())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::editing::{next_grapheme_boundary, prev_grapheme_boundary};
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
        assert!(a.first_baseline.is_some_and(|bl| bl > 0.0));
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
            ..TextSpanSpec::default()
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
            ..TextSpanSpec::default()
        }];
        let m = e.measure_rich("富文本", &spec, &spans, None);
        assert!(m.height > 0.0);
    }

    #[test]
    fn outline_styled_propagates_colors_backgrounds_underlines_and_caches() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let text = "fn 中文()";
        let fn_color = [86, 156, 214, 255];
        let bg_color = [234, 179, 8, 96];
        let cjk_color = [206, 145, 120, 255];
        let cjk_start = text.find("中文").unwrap() as u32;
        let cjk_end = cjk_start + "中文".len() as u32;
        let spans = [
            TextSpanSpec {
                start: 0,
                end: 2,
                weight: 700,
                size: spec.font_size,
                color: Some(fn_color),
                italic: false,
                underline: true,
                background: Some(bg_color),
            },
            TextSpanSpec {
                start: cjk_start,
                end: cjk_end,
                weight: 400,
                size: spec.font_size,
                color: Some(cjk_color),
                italic: true,
                underline: false,
                background: None,
            },
        ];
        let out = e.outline_styled(text, &spec, &spans, Some(400.0), (10.0, 20.0));
        assert!(!out.glyphs.is_empty());
        assert!(out.glyphs.iter().any(|g| g.color == Some(fn_color)));
        assert!(out.glyphs.iter().any(|g| g.color == Some(cjk_color)));
        assert_eq!(out.backgrounds.len(), 1);
        assert_eq!(out.backgrounds[0].1, bg_color);
        assert_eq!(out.underlines.len(), 1);
        assert_eq!(out.underlines[0].1, fn_color);
        assert!((out.underlines[0].0.height - 1.25).abs() < 0.01);
        // Second call hits the layout cache and yields identical styled output.
        let out2 = e.outline_styled(text, &spec, &spans, Some(400.0), (10.0, 20.0));
        assert_eq!(out.glyphs.len(), out2.glyphs.len());
        assert_eq!(out.backgrounds, out2.backgrounds);
        assert_eq!(out.underlines, out2.underlines);
    }

    #[test]
    fn outline_styled_does_not_duplicate_glyphs_across_same_font_color_spans() {
        let mut e = engine();
        let spec = TextStyleSpec::body();
        let line = "pub struct SpanSummary<'a> {";
        let kw_blue = [86, 156, 214, 255];
        let type_teal = [78, 201, 176, 255];
        let punct_gray = [212, 212, 212, 255];
        let lifetime_orange = [206, 145, 120, 255];
        let brace_gold = [255, 215, 0, 255];
        let find_bg = [234, 179, 8, 96];

        let span = |needle: &str, color: [u8; 4], underline: bool, bg: Option<[u8; 4]>| {
            let start = line.find(needle).unwrap() as u32;
            let end = start + needle.len() as u32;
            TextSpanSpec {
                start,
                end,
                weight: 400,
                size: spec.font_size,
                color: Some(color),
                italic: false,
                underline,
                background: bg,
            }
        };

        let spans = [
            span("pub", kw_blue, false, None),
            span("struct", kw_blue, false, None),
            span("SpanSummary", type_teal, true, Some(find_bg)),
            span("<", punct_gray, false, None),
            span("'a", lifetime_orange, false, None),
            span(">", punct_gray, false, None),
            span("{", brace_gold, false, None),
        ];

        let plain = e.outline(line, &spec, Some(600.0), (12.0, 24.0));
        let styled = e.outline_styled(line, &spec, &spans, Some(600.0), (12.0, 24.0));

        assert_eq!(
            styled.glyphs.len(),
            plain.len(),
            "styled glyph count ({}) must match plain single-span count ({}) — zero duplicated glyphs",
            styled.glyphs.len(),
            plain.len()
        );

        let distinct_colors: std::collections::HashSet<[u8; 4]> =
            styled.glyphs.iter().filter_map(|g| g.color).collect();
        assert!(
            distinct_colors.len() >= 5,
            "expected at least 5 distinct glyph colors, got {distinct_colors:?}"
        );

        // Background and underline must cover only "SpanSummary", not duplicate across the line.
        let total_w = e.measure(line, &spec, Some(600.0)).width;
        assert_eq!(
            styled.backgrounds.len(),
            1,
            "single contiguous background rect expected"
        );
        assert_eq!(
            styled.underlines.len(),
            1,
            "single contiguous underline rect expected"
        );
        let bg = styled.backgrounds[0].0;
        let ul = styled.underlines[0].0;
        assert_eq!(styled.backgrounds[0].1, find_bg);
        assert_eq!(styled.underlines[0].1, type_teal);
        assert!(
            bg.x > 12.0,
            "background must start after 'pub struct ', got x={}",
            bg.x
        );
        assert!(
            bg.width < total_w * 0.75,
            "background width {} must cover only 'SpanSummary', not full line {}",
            bg.width,
            total_w
        );
        assert!(
            (ul.x - bg.x).abs() < 0.01 && (ul.width - bg.width).abs() < 0.01,
            "underline {ul:?} must align with background {bg:?}"
        );

        // Also ensure outline_spec_meta under Monospace fallback does not duplicate across spans.
        let mono_spec = TextSpec::from(&spec).with_family(FontFamily::Monospace);
        let mono_plain = e.outline_spec_meta(line, &mono_spec, &[], Some(600.0), (12.0, 24.0));
        let mono_styled = e.outline_spec_meta(line, &mono_spec, &spans, Some(600.0), (12.0, 24.0));
        assert_eq!(
            mono_styled.len(),
            mono_plain.len(),
            "outline_spec_meta mono glyph count ({}) must match plain count ({})",
            mono_styled.len(),
            mono_plain.len()
        );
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

    // SPEC-03-AC3: 完整验收字素簇删除、等宽/斜体/粗体、省略号、光标导航与空框光标。
    #[test]
    fn text_handles_grapheme_mono_italic_ellipsis_and_empty_caret() {
        // 1. Grapheme clusters: ZWJ emoji, combining mark, regional indicator flag.
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(prev_grapheme_boundary(family, family.len()), 0);
        assert_eq!(next_grapheme_boundary(family, 0), family.len());

        let with_prefix = format!("a{family}b");
        let after_family = 1 + family.len();
        assert_eq!(prev_grapheme_boundary(&with_prefix, after_family), 1);
        assert_eq!(next_grapheme_boundary(&with_prefix, 1), after_family);

        let accented = "e\u{0301}";
        assert_eq!(prev_grapheme_boundary(accented, accented.len()), 0);
        assert_eq!(next_grapheme_boundary(accented, 0), accented.len());

        let flag = "🇨🇳";
        assert_eq!(prev_grapheme_boundary(flag, flag.len()), 0);
        assert_eq!(next_grapheme_boundary(flag, 0), flag.len());

        let two_flags = "🇨🇳🇺🇸";
        assert_eq!(next_grapheme_boundary(two_flags, 0), flag.len());
        assert_eq!(
            prev_grapheme_boundary(two_flags, two_flags.len()),
            flag.len()
        );

        let mut e = engine();

        // 2. Monospace vs SansSerif metrics on "iiiii" vs "WWWWW".
        let sans = TextSpec::body()
            .with_family(FontFamily::SansSerif)
            .with_embedded_noto(true);
        let mono = TextSpec::body().with_family(FontFamily::Monospace);
        let sans_i = e.measure_spec("iiiii", &sans, None).width;
        let sans_w = e.measure_spec("WWWWW", &sans, None).width;
        let mono_i = e.measure_spec("iiiii", &mono, None).width;
        let mono_w = e.measure_spec("WWWWW", &mono, None).width;
        assert!(
            sans_i < sans_w * 0.6,
            "SansSerif 中 'iiiii'({sans_i}) 应明显窄于 'WWWWW'({sans_w})"
        );
        assert!(
            (mono_i - mono_w).abs() < 1.0,
            "Monospace 中 'iiiii'({mono_i}) 与 'WWWWW'({mono_w}) 应等宽"
        );
        assert!(
            (mono_i - sans_i).abs() > 1.0,
            "Monospace 与 SansSerif 度量应可区分"
        );

        // 3. Italic / Bold metadata and outline differ from Regular.
        let regular_spec = TextSpec::body();
        let italic_spec = TextSpec::body().with_italic(true);
        let bold_spec = TextSpec::body().with_weight(700);
        let reg_out = e.outline_spec_meta("H", &regular_spec, &[], None, (0.0, 20.0));
        let ita_out = e.outline_spec_meta("H", &italic_spec, &[], None, (0.0, 20.0));
        let bld_out = e.outline_spec_meta("H", &bold_spec, &[], None, (0.0, 20.0));
        assert!(!reg_out.is_empty() && !ita_out.is_empty() && !bld_out.is_empty());
        assert_ne!(
            reg_out[0].path.commands, ita_out[0].path.commands,
            "Italic 轮廓应不同于 Regular"
        );
        assert_ne!(
            reg_out[0].path.commands, bld_out[0].path.commands,
            "Bold 轮廓应不同于 Regular"
        );
        // When embedded Noto Sans Regular is absent, system fonts may supply true italic/bold faces
        // rather than triggering synthetic skew/embolden or variable-axis overrides.
        #[cfg(feature = "embedded-latin-font")]
        {
            assert!(
                ita_out[0].synthesis.italic_skew > 0.0
                    || ita_out[0].synthesis.variable_italic_applied
            );
            assert!(
                bld_out[0].synthesis.bold_offset_px > 0.0
                    || bld_out[0].synthesis.variable_weight_applied
            );
        }

        // 4. Over-wide text with TextOverflow::Ellipsis truncates cleanly with '…'.
        let ellipsis_spec = TextSpec::body()
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis);
        let long_text = "This is a very long sentence that definitely overflows a narrow box";
        let truncated = e.truncate_with_ellipsis(long_text, &ellipsis_spec, Some(100.0));
        assert!(
            truncated.ends_with('…'),
            "溢出文本必须以 '…' 截断,实际: {truncated:?}"
        );
        assert!(
            truncated.len() < long_text.len(),
            "截断后应短于原文本: {truncated:?}"
        );
        let tm = e.measure_spec(long_text, &ellipsis_spec, Some(100.0));
        assert_eq!(tm.line_count, 1);
        assert!(tm.width <= 100.5, "省略号测量宽 {} 应不超 100px", tm.width);

        // 5. point_to_caret & line_up / line_down on multiline text.
        let multi = "first line\nsecond line\nthird line";
        let multi_spec = TextSpec::body().with_available_width(Some(300.0));
        let line1_start = 0;
        let line2_start = "first line\n".len();
        let line3_start = "first line\nsecond line\n".len();
        let caret_end_l1 = e.point_to_caret(multi, &multi_spec, 250.0, 4.0);
        assert!(
            caret_end_l1 <= line2_start && multi.is_char_boundary(caret_end_l1),
            "首行点击应落在合法边界: {caret_end_l1}"
        );
        let moved_down = e.line_down(multi, &multi_spec, line1_start + 3, None);
        assert!(
            moved_down >= line2_start && moved_down < line3_start,
            "line_down 应落入第二行: {moved_down}"
        );
        let moved_down2 = e.line_down(multi, &multi_spec, moved_down, None);
        assert!(
            moved_down2 >= line3_start && moved_down2 <= multi.len(),
            "第二次 line_down 应落入第三行: {moved_down2}"
        );
        let moved_up = e.line_up(multi, &multi_spec, moved_down2, None);
        assert!(
            moved_up >= line2_start && moved_up < line3_start,
            "line_up 应回到第二行: {moved_up}"
        );

        // 6. caret_rect_for_empty always returns a non-empty positive-height rect.
        let empty_rect = e.caret_rect_for_empty(&TextSpec::body());
        assert!(empty_rect.width > 0.0 && empty_rect.height > 0.0);
        let custom_rect = e.caret_rect_for_empty(&TextSpec::body().with_line_height(Some(28.0)));
        assert!((custom_rect.height - 28.0).abs() < 0.01);
    }

    #[test]
    fn scale_factor_doubles_measured_dimensions() {
        let mut e = engine();
        let s1 = e.measure_spec("Scale", &TextSpec::body().with_scale_factor(1.0), None);
        let s2 = e.measure_spec("Scale", &TextSpec::body().with_scale_factor(2.0), None);
        assert!(
            (s2.width - s1.width * 2.0).abs() < 2.0,
            "2x scale 宽度应约为 1x 的两倍: s1={} s2={}",
            s1.width,
            s2.width
        );
        assert!(
            (s2.height - s1.height * 2.0).abs() < 2.0,
            "2x scale 高度应约为 1x 的两倍: s1={} s2={}",
            s1.height,
            s2.height
        );
    }

    #[test]
    fn face_metadata_cache_reuses_parsed_font_entry() {
        let mut e = engine();
        assert_eq!(e.cached_face_count(), 0);
        let _ = e.outline_spec("AAA", &TextSpec::body(), None, (0.0, 20.0));
        let first = e.cached_face_count();
        assert!(first >= 1);
        let _ = e.outline_spec("BBB", &TextSpec::body(), None, (0.0, 20.0));
        assert_eq!(
            e.cached_face_count(),
            first,
            "同字体第二次提取轮廓应命中面元数据缓存"
        );
    }

    #[test]
    fn alignment_offsets_carets_within_available_width() {
        let mut e = engine();
        let start_spec = TextSpec::body()
            .with_available_width(Some(200.0))
            .with_align(TextAlign::Start);
        let end_spec = TextSpec::body()
            .with_available_width(Some(200.0))
            .with_align(TextAlign::End);
        let start_out = e.outline_spec("Hi", &start_spec, None, (0.0, 20.0));
        let end_out = e.outline_spec("Hi", &end_spec, None, (0.0, 20.0));
        assert!(!start_out.is_empty() && !end_out.is_empty());
        let first_x = |paths: &[forma_kernel::Path]| -> Option<f32> {
            paths.first()?.commands.iter().find_map(|c| match c {
                forma_kernel::PathCommand::MoveTo(x, _) => Some(*x),
                _ => None,
            })
        };
        assert!(
            first_x(&end_out).unwrap() > first_x(&start_out).unwrap() + 100.0,
            "End 对齐字形 x 应显著大于 Start 对齐"
        );
    }

    #[test]
    fn shape_glyph_runs_caches_font_blobs_and_splits_color_spans() {
        let mut e = engine();
        let spec = TextSpec::body().with_font_size(16.0);
        let red = [220, 40, 40, 255];
        let blue = [40, 80, 220, 255];
        let spans = [
            TextSpanSpec {
                start: 0,
                end: 2,
                weight: 400,
                size: 16.0,
                color: Some(red),
                italic: false,
                underline: false,
                background: None,
            },
            TextSpanSpec {
                start: 2,
                end: 8,
                weight: 400,
                size: 16.0,
                color: Some(blue),
                italic: false,
                underline: false,
                background: None,
            },
        ];
        let shaped = e.shape_glyph_runs_spec("Hi中文", &spec, &spans, Some(240.0), (10.0, 20.0));
        assert!(
            shaped.runs.len() >= 2,
            "expected split runs for Latin/CJK/color spans, got {}",
            shaped.runs.len()
        );
        assert!(shaped.runs.iter().any(|r| r.color_override == Some(red)));
        assert!(shaped.runs.iter().any(|r| r.color_override == Some(blue)));
        for r in &shaped.runs {
            assert_ne!(r.run.font_id, 0);
            let bytes = e.font_bytes(r.run.font_id).expect("cached font bytes");
            assert!(!bytes.is_empty());
            assert!(!r.run.glyphs.is_empty());
            assert!(r.bounds.width > 0.0 && r.bounds.height > 0.0);
        }
    }
}
