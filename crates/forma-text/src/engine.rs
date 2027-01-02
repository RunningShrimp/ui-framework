//! Parley 文本测量引擎([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03 §2](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。

use std::collections::VecDeque;
use std::sync::Arc;

use parley::{
    Alignment, AlignmentOptions, BaseDirection, FontContext, FontFamily as ParleyFontFamily,
    FontStyle, GenericFamily, LayoutContext, LineHeight, StyleProperty,
    fontique::{Blob, FallbackKey, FontWeight, Language, Script},
};

use crate::cache::{CacheStats, ShapeCache, TextMeasurement};
use crate::editing::{clamp_char_boundary, grapheme_boundaries, next_grapheme_boundary};
use crate::font_pack::{FontPackKind, FontPackLoadReport, SCRIPT_PROBES, validate_font_pack_bytes};
use crate::outline::FontFaceMeta;
use crate::spec::{
    FontFamily, MAX_SHAPE_CACHE_ENTRIES, TextAlign, TextCacheKey, TextDirection, TextOverflow,
    TextSpanSpec, TextSpec, TextStyleSpec,
};

const MAX_FACE_CACHE_ENTRIES: usize = 256;
const MAX_FONT_BLOBS_ENTRIES: usize = 64;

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

/// Visual caret affinity matching `parley::Affinity` (`SPEC-V5-06-R4`).
///
/// Disambiguates BiDi run boundaries where two visual cursor stops share a logical byte offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaretAffinity {
    /// Bound to the preceding logical character (visually right edge in LTR, left edge in RTL).
    Upstream,
    /// Bound to the following logical character (visually left edge in LTR, right edge in RTL).
    #[default]
    Downstream,
}

/// Visual left-to-right cursor stop on a single laid-out line (`SPEC-V5-06-R4`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualCursorStop {
    /// Line-local X position in logical dp.
    pub x_dp: f32,
    /// Safe UTF-8 byte offset snapped to a UAX #29 grapheme cluster boundary in source `text`.
    pub byte_offset: usize,
    /// Primary affinity disambiguating BiDi boundary positions sharing a byte offset.
    pub affinity: CaretAffinity,
    /// Secondary `(byte_offset, affinity)` sharing this visual boundary across a BiDi edge.
    pub alt_offset: Option<(usize, CaretAffinity)>,
    /// `true` if this cluster edge belongs to an RTL run.
    pub is_rtl: bool,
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

/// Guard `available_width` against `NaN`, infinity, and negative values.
#[inline]
fn sanitize_width(available_width: Option<f32>) -> Option<f32> {
    available_width.filter(|w| w.is_finite() && *w >= 0.0)
}

/// 下划线默认颜色(当 span 开启 `underline` 但未指定前景色时使用)。
const DEFAULT_UNDERLINE_RGBA: [u8; 4] = [128, 128, 128, 255];

/// Ordered `(line_top, line_bottom, stops)` in layout-local logical dp for IME hit-testing;
/// each stop is `(layout_x, utf16_offset)`.
pub type ImeHitTestLine = (f32, f32, Vec<(f32, usize)>);

/// `layout_with_overflow_and_widths` 的返回值,避免五元组触发 `type_complexity`。
struct OverflowLayout {
    text: String,
    layout: parley::Layout<[u8; 4]>,
    truncated: bool,
    truncated_prefix_len: Option<usize>,
    content_widths: Option<(f32, f32)>,
}

/// 裁剪富文本 span 至截断前缀 `[0, prefix_len)`,防止后缀 span 渗漏到 `"…"`。
fn clip_spans_to_prefix(spans: &[TextSpanSpec], prefix_len: usize) -> Vec<TextSpanSpec> {
    spans
        .iter()
        .filter_map(|span| {
            let start = span.start as usize;
            let end = (span.end as usize).min(prefix_len);
            (start < end).then_some(TextSpanSpec {
                start: start as u32,
                end: end as u32,
                ..*span
            })
        })
        .collect()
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
    // Retained so `register_font_data` can reset `cache` without modifying `cache.rs`.
    cache_capacity: usize,
    /// 已解析字体面元数据缓存,键为 `(font.data.id(), font.index)`。
    face_cache: Vec<((u64, u32), FontFaceMeta)>,
    face_cache_order: VecDeque<(u64, u32)>,
    /// 按非零 `font_id` 索引的字体原始字节共享句柄(仅在首次塑形命中时拷贝一次)。
    font_blobs: Vec<(u64, Arc<[u8]>)>,
    font_blob_order: VecDeque<u64>,
    embedded_noto_registered: bool,
    loaded_packs: Vec<FontPackKind>,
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
        let cache_capacity = capacity.max(1);
        Self {
            font_ctx: FontContext::new(),
            layout_ctx: LayoutContext::new(),
            cache: ShapeCache::new(cache_capacity),
            cache_capacity,
            face_cache: Vec::new(),
            face_cache_order: VecDeque::new(),
            font_blobs: Vec::new(),
            font_blob_order: VecDeque::new(),
            embedded_noto_registered: false,
            loaded_packs: Vec::new(),
        }
    }

    /// 按 `font_id` 读取已塑形字体的共享原始字节（供 CPU/GPU 渲染后端注册；SPEC-V3-01-R2）。
    #[must_use]
    pub fn font_bytes(&self, font_id: u64) -> Option<Arc<[u8]>> {
        self.font_blobs
            .iter()
            .find(|(id, _)| *id == font_id)
            .map(|(_, bytes)| Arc::clone(bytes))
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
        if self.embedded_noto_registered {
            return;
        }
        self.embedded_noto_registered = true;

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
                    .append_fallbacks(key, core::iter::once(*family));
            }
        }
    }

    /// 注册任意字体数据(生产面动态字体;测试内嵌字体优先)。
    ///
    /// 注册成功后将该字体族追加到通用字体族以及探测匹配的脚本/`Emoji` 回退链尾部,
    /// 并驱逐字体加载前的 `ShapeCache` 过期度量与布局条目。
    pub fn register_font_data(&mut self, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        let boxed: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(data.into_boxed_slice());
        let _ = self.register_font_bytes_internal(boxed);
    }

    /// 校验并按需挂载可选脚本/彩色表情字体包（`SPEC-V4-04-R4`）。
    ///
    /// 拒绝空载荷、过短切片、超限载荷、非法 SFNT/TTC 魔数或无法解析的字体容器。
    ///
    /// # Errors
    /// 输入为空、超限、魔数非法或 `ttf_parser` 校验失败时返回 [`forma_kernel::FormaError::InvalidOperation`]。
    pub fn register_optional_font_pack(
        &mut self,
        bytes: &[u8],
    ) -> Result<usize, forma_kernel::FormaError> {
        let _ = validate_font_pack_bytes(bytes)?;
        let owned: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes.to_vec().into_boxed_slice());
        let (registered, _, _) = self.register_font_bytes_internal(owned);
        if registered == 0 {
            return Err(forma_kernel::FormaError::InvalidOperation {
                reason: "optional font pack registered zero faces".to_owned(),
            });
        }
        Ok(registered)
    }

    /// Return deduplicated [`FontPackKind`] categories mounted via [`Self::register_font_pack`].
    #[must_use]
    pub fn loaded_font_packs(&self) -> &[FontPackKind] {
        &self.loaded_packs
    }

    /// Validate and mount a packable SFNT/TTC font pack (`SPEC-V5-06-R4`).
    ///
    /// # Errors
    /// Returns [`forma_kernel::FormaError::InvalidOperation`] for empty, oversized
    /// (`> MAX_FONT_PACK_BYTES`), or invalid SFNT/TTC payloads.
    pub fn register_font_pack(
        &mut self,
        kind: FontPackKind,
        bytes: Arc<[u8]>,
    ) -> Result<FontPackLoadReport, forma_kernel::FormaError> {
        let _ = validate_font_pack_bytes(&bytes)?;
        let owned: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        let (faces_registered, has_color_emoji, matched_scripts) =
            self.register_font_bytes_internal(owned);
        if faces_registered == 0 {
            return Err(forma_kernel::FormaError::InvalidOperation {
                reason: "font pack registered zero faces".to_owned(),
            });
        }
        if !self.loaded_packs.contains(&kind) {
            self.loaded_packs.push(kind);
        }
        Ok(FontPackLoadReport {
            kind,
            faces_registered,
            has_color_emoji,
            matched_scripts,
        })
    }

    /// Check whether any currently loaded font family can map `ch` to a non-`.notdef` glyph.
    #[must_use]
    pub fn has_glyph_for_char(&mut self, ch: char) -> bool {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let spec = TextSpec::body().with_embedded_noto(false);
        self.missing_glyph_count(s, &spec) == 0
    }

    /// Count non-control, non-whitespace scalar values in `text` that shape to `.notdef` (`glyph_id == 0`).
    #[must_use]
    pub fn missing_glyph_count(&mut self, text: &str, spec: &TextSpec) -> usize {
        if text.is_empty() {
            return 0;
        }
        let (effective_text, layout, _) = self.cached_layout(text, spec, &[], None);
        let mut missing = 0usize;
        for line in layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let slice = effective_text.get(cluster.text_range()).unwrap_or("");
                    let visible = slice
                        .chars()
                        .filter(|c| !c.is_control() && !c.is_whitespace())
                        .count();
                    if visible == 0 {
                        continue;
                    }
                    let has_missing =
                        cluster.glyphs().next().is_none() || cluster.glyphs().any(|g| g.id == 0);
                    if has_missing {
                        missing = missing.saturating_add(visible);
                    }
                }
            }
        }
        missing
    }

    fn register_font_bytes_internal(
        &mut self,
        data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    ) -> (usize, bool, [bool; 8]) {
        let blob = Blob::new(Arc::clone(&data));
        let registered = self.font_ctx.collection.register_fonts(blob, None);
        let raw_bytes = (*data).as_ref();
        let mut total_faces = 0usize;
        let mut any_emoji = false;
        let mut any_scripts = [false; 8];

        for (family, fonts) in registered {
            if fonts.is_empty() {
                continue;
            }
            total_faces = total_faces.saturating_add(fonts.len());
            for generic in [
                GenericFamily::SansSerif,
                GenericFamily::Serif,
                GenericFamily::Monospace,
                GenericFamily::SystemUi,
            ] {
                self.font_ctx
                    .collection
                    .append_generic_families(generic, core::iter::once(family));
            }
            let mut has_emoji = false;
            let mut script_seen = [false; 8];
            for info in fonts {
                let Some(meta) = FontFaceMeta::from_sfnt_bytes(raw_bytes, info.index()) else {
                    continue;
                };
                if meta.is_color_font {
                    has_emoji = true;
                }
                for (slot, (_, probes)) in SCRIPT_PROBES.iter().enumerate() {
                    if !script_seen[slot]
                        && probes.iter().any(|&ch| {
                            crate::outline::sfnt_has_codepoint(raw_bytes, info.index(), ch)
                        })
                    {
                        script_seen[slot] = true;
                    }
                }
            }
            if has_emoji {
                any_emoji = true;
                self.font_ctx
                    .collection
                    .append_generic_families(GenericFamily::Emoji, core::iter::once(family));
            }
            for (slot, (tag, _)) in SCRIPT_PROBES.iter().enumerate() {
                if script_seen[slot] {
                    any_scripts[slot] = true;
                    let key = FallbackKey::new(Script::from_bytes(*tag), None);
                    let _ = self
                        .font_ctx
                        .collection
                        .append_fallbacks(key, core::iter::once(family));
                }
            }
        }

        if total_faces > 0 {
            // Evict stale pre-font entries; preserves capacity while staying within `engine.rs`.
            self.cache = ShapeCache::new(self.cache_capacity);
        }
        (total_faces, any_emoji, any_scripts)
    }

    /// 缓存命中统计只读快照。
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// 当前已缓存的字体面元数据数量(可观测与测试用)。
    pub fn cached_face_count(&self) -> usize {
        self.face_cache.len()
    }

    /// Prewarm printable ASCII (`0x20..=0x7E`) entries into the shape cache (`SPEC-V4-05-R1`).
    ///
    /// Normalizes non-finite or non-positive `config.scale_factor` to `1.0` with zero format
    /// strings. `config.antialias` and `config.subpixel_positioning` are reserved no-ops in the
    /// current CPU/shape-cache backend. Returns the number of entries warmed (`0` when
    /// `config.prewarm_ascii` is `false`).
    pub fn prewarm_ascii(&mut self, config: &crate::spec::GlyphRenderConfig) -> usize {
        if !config.prewarm_ascii {
            return 0;
        }
        let scale_factor = if config.scale_factor.is_finite() && config.scale_factor > 0.0 {
            config.scale_factor
        } else {
            1.0
        };
        let spec = TextSpec {
            scale_factor,
            ..TextSpec::body()
        };
        let mut buf = [0u8; 1];
        let mut warmed = 0usize;
        for byte in 0x20u8..=0x7Eu8 {
            buf[0] = byte;
            if let Ok(ch) = core::str::from_utf8(&buf) {
                let _ = self.measure_spec_rich(ch, &spec, &[], None);
                warmed += 1;
            }
        }
        warmed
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
        let width_opt = sanitize_width(available_width.or(spec.available_width));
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

    /// 无缓存度量:单次构建布局 → 计算内容宽 → 折行/行数/省略号 → 等宽修正 → 读数。
    fn measure_uncached(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> (TextMeasurement, Option<Arc<parley::Layout<[u8; 4]>>>) {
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
        let layout_to_cache = (!out.truncated).then(|| Arc::new(out.layout));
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

    /// 获取或缓存字体面元数据(避免每帧每 run 重复扫描 raw TTF 表),容量有界。
    fn face_meta_for_font(&mut self, font: &parley::FontData) -> Option<FontFaceMeta> {
        let key = (font.data.id(), font.index);
        if let Some(&(_, meta)) = self.face_cache.iter().find(|(k, _)| *k == key) {
            return Some(meta);
        }
        let meta = FontFaceMeta::from_sfnt_bytes(font.data.as_ref(), font.index)?;
        while self.face_cache.len() >= MAX_FACE_CACHE_ENTRIES {
            let Some(oldest) = self.face_cache_order.pop_front() else {
                break;
            };
            self.face_cache.retain(|(k, _)| *k != oldest);
        }
        self.face_cache.push((key, meta));
        self.face_cache_order.push_back(key);
        Some(meta)
    }

    fn cache_font_blob(&mut self, font_id: u64, data: &[u8]) {
        if self.font_blobs.iter().any(|(id, _)| *id == font_id) {
            return;
        }
        while self.font_blobs.len() >= MAX_FONT_BLOBS_ENTRIES {
            let Some(oldest) = self.font_blob_order.pop_front() else {
                break;
            };
            self.font_blobs.retain(|(id, _)| *id != oldest);
        }
        self.font_blobs.push((font_id, Arc::<[u8]>::from(data)));
        self.font_blob_order.push_back(font_id);
    }

    fn cached_layout(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> (String, Arc<parley::Layout<[u8; 4]>>, Option<usize>) {
        let width_opt = sanitize_width(available_width.or(spec.available_width));
        let cache_key = TextCacheKey::from_spec_with_spans(text, spec, spans);
        if let Some(cached) = self.cache.layout(&cache_key, width_opt) {
            (text.to_owned(), cached, None)
        } else {
            let out = self.layout_with_overflow_and_widths(text, spec, spans, width_opt, false);
            let lay = Arc::new(out.layout);
            if !out.truncated {
                self.cache
                    .store_layout(cache_key, width_opt, Arc::clone(&lay));
            }
            (out.text, lay, out.truncated_prefix_len)
        }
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
                truncated_prefix_len: (!text.is_empty()).then_some(0),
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
                truncated_prefix_len: None,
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
                    truncated_prefix_len: None,
                    content_widths,
                };
            }
            return OverflowLayout {
                text: text.to_owned(),
                layout,
                truncated: true,
                truncated_prefix_len: None,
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
        let scan_end = if candidate_end < text.len() {
            next_grapheme_boundary(text, candidate_end)
        } else {
            text.len()
        };
        let bounds = grapheme_boundaries(text.get(..scan_end).unwrap_or(text));
        let hi_idx = bounds
            .iter()
            .position(|&b| b >= candidate_end)
            .unwrap_or(bounds.len().saturating_sub(1));

        let mut lo = 0_usize;
        let mut hi = hi_idx;
        let mut best: Option<(String, parley::Layout<[u8; 4]>, usize)> = None;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let cut = bounds.get(mid).copied().unwrap_or(0);
            let prefix = text.get(..cut).unwrap_or("").trim_end();
            let candidate = format!("{prefix}{ELLIPSIS}");
            let clipped_spans = if prefix.is_empty() || spans.is_empty() {
                Vec::new()
            } else {
                clip_spans_to_prefix(spans, prefix.len())
            };
            let mut try_layout = self.build_layout_spec_spans(&candidate, spec, &clipped_spans);
            try_layout.set_alignment(to_parley_alignment(spec.align), AlignmentOptions::default());
            try_layout.break_all_lines(scaled_width);
            let fits_lines = try_layout.len() <= line_limit;
            let fits_width = scaled_width.is_none_or(|w| try_layout.width() <= w + 0.5);
            if fits_lines && fits_width {
                best = Some((candidate, try_layout, prefix.len()));
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }

        if let Some((truncated_text, truncated_layout, prefix_len)) = best {
            OverflowLayout {
                text: truncated_text,
                layout: truncated_layout,
                truncated: true,
                truncated_prefix_len: Some(prefix_len),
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
                truncated_prefix_len: Some(0),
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
        builder.set_base_direction(match spec.direction {
            TextDirection::Auto => BaseDirection::Auto,
            TextDirection::Ltr => BaseDirection::Ltr,
            TextDirection::Rtl => BaseDirection::Rtl,
        });
        if let Some(loc) = spec.locale.as_deref() {
            builder.push_default(StyleProperty::Locale(Language::parse(loc).ok()));
        }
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

    /// 提取多 Span 富文本的 [`GlyphRunData`](forma_kernel::GlyphRunData) 批次与装饰矩形（SPEC-V3-01-R2）。
    ///
    /// 与 `ShapeCache::layout` 共享缓存,不再逐字形提取矢量 `Path`。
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
        let (effective_text, layout, truncated_prefix_len) =
            self.cached_layout(text, spec, spans, available_width);
        let clipped_buf = truncated_prefix_len.map(|plen| clip_spans_to_prefix(spans, plen));
        let active_spans: &[TextSpanSpec] = clipped_buf.as_deref().unwrap_or(spans);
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
                self.cache_font_blob(font_id, font.data.as_ref());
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
                    let span = if active_spans.is_empty() {
                        None
                    } else {
                        active_span_at(active_spans, &effective_text, cluster.text_range().start)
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
        self.selection_rects_spec(
            text,
            &TextSpec::from(spec),
            spans,
            available_width,
            start,
            end,
        )
    }

    /// 以完整 [`TextSpec`] 计算选中字节区间的矩形(物理布局 px,由调用方除回 DPR)。
    pub fn selection_rects_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        start: usize,
        end: usize,
    ) -> Vec<forma_kernel::Rect> {
        if text.is_empty() || start >= end || start >= text.len() {
            return Vec::new();
        }
        let (effective_text, layout, _) = self.cached_layout(text, spec, spans, available_width);
        let start = clamp_char_boundary(&effective_text, start);
        let end = clamp_char_boundary(&effective_text, end);
        if start >= end {
            return Vec::new();
        }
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
    /// `byte_index` 越界钳制到文本尾;非 UTF-8 边界向下钳制到合法字符边界。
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
        self.caret_rect_spec(
            text,
            &TextSpec::from(spec),
            spans,
            available_width,
            byte_index,
        )
    }

    /// 以完整 [`TextSpec`] 计算光标矩形(物理布局 px,由调用方除回 DPR)。
    pub fn caret_rect_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        byte_index: usize,
    ) -> Option<forma_kernel::Rect> {
        self.caret_rect_spec_with_affinity(
            text,
            spec,
            spans,
            available_width,
            byte_index,
            CaretAffinity::Downstream,
        )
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

    /// Hit-test a layout-local point `(x, y)` and return the nearest UTF-8 byte boundary in `text`.
    /// Returns `None` for empty text or non-finite coordinates.
    pub fn closest_byte_index(
        &mut self,
        text: &str,
        spec: &TextStyleSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        x: f32,
        y: f32,
    ) -> Option<usize> {
        self.closest_byte_index_spec(text, &TextSpec::from(spec), spans, available_width, x, y)
    }

    /// Hit-test a physical layout-local point `(x, y)` using full [`TextSpec`].
    pub fn closest_byte_index_spec(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        x: f32,
        y: f32,
    ) -> Option<usize> {
        if text.is_empty() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let (_effective_text, layout, _) = self.cached_layout(text, spec, spans, available_width);
        let raw = parley::Cursor::from_point(&layout, x, y).index();
        Some(clamp_char_boundary(text, raw))
    }

    /// Single linear pass over cached `parley::Layout` returning `(line_top, line_bottom, [(x, utf16_offset)])`
    /// in layout-local logical dp for AppKit `NSTextInputClient::characterIndexForPoint:`.
    pub fn ime_hit_test_lines(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> Vec<ImeHitTestLine> {
        if text.is_empty() {
            return Vec::new();
        }
        let dpr = spec.effective_scale();
        let (effective_text, layout, _) = self.cached_layout(text, spec, spans, available_width);
        let mut cursor_byte = 0usize;
        let mut cursor_u16 = 0usize;
        let mut utf16_at = |byte_idx: usize| -> usize {
            let clamped = clamp_char_boundary(&effective_text, byte_idx);
            if clamped >= cursor_byte {
                if let Some(slice) = effective_text.get(cursor_byte..clamped) {
                    cursor_u16 = cursor_u16.saturating_add(slice.encode_utf16().count());
                }
                cursor_byte = clamped;
                cursor_u16
            } else {
                effective_text
                    .get(..clamped)
                    .map_or(0, |s| s.encode_utf16().count())
            }
        };
        let mut out = Vec::with_capacity(layout.len());
        for line in layout.lines() {
            let lm = line.metrics();
            let top = lm.block_min_coord / dpr;
            let bottom = lm.block_max_coord / dpr;
            let mut x = (lm.offset + lm.inline_min_coord) / dpr;
            let mut stops = Vec::new();
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let r = cluster.text_range();
                    let start_u16 = utf16_at(r.start);
                    let end_u16 = utf16_at(r.end);
                    let (left_u16, right_u16) = if cluster.is_rtl() {
                        (end_u16, start_u16)
                    } else {
                        (start_u16, end_u16)
                    };
                    stops.push((x, left_u16));
                    x += cluster.advance() / dpr;
                    stops.push((x, right_u16));
                }
            }
            if stops.is_empty() {
                stops.push((x, utf16_at(line.text_range().start)));
            }
            out.push((top, bottom, stops));
        }
        out
    }

    /// Return visual left-to-right grapheme-safe cursor stops for each laid-out line (`SPEC-V5-06-R4`).
    pub fn visual_cursor_lines(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
    ) -> Vec<Vec<VisualCursorStop>> {
        if text.is_empty() {
            return Vec::new();
        }
        let dpr = spec.effective_scale();
        let (_effective_text, layout, truncated_prefix_len) =
            self.cached_layout(text, spec, spans, available_width);
        let bounds = grapheme_boundaries(text);
        let snap_down = |raw: usize| -> usize {
            let clamped = raw.min(text.len());
            bounds
                .iter()
                .copied()
                .take_while(|&b| b <= clamped)
                .last()
                .unwrap_or(0)
        };
        let snap_up = |raw: usize| -> usize {
            let clamped = raw.min(text.len());
            bounds
                .iter()
                .copied()
                .find(|&b| b >= clamped)
                .unwrap_or(text.len())
        };
        let map_range = |start: usize, end: usize| -> (usize, usize) {
            if let Some(prefix_len) = truncated_prefix_len {
                if start >= prefix_len {
                    return (snap_down(prefix_len), text.len());
                }
                let lo = snap_down(start);
                let hi = if end > prefix_len {
                    text.len()
                } else {
                    snap_up(end)
                };
                (lo, hi.max(lo))
            } else {
                let lo = snap_down(start);
                let hi = snap_up(end);
                (lo, hi.max(lo))
            }
        };

        let mut out = Vec::with_capacity(layout.len());
        for line in layout.lines() {
            let lm = line.metrics();
            let mut x = (lm.offset + lm.inline_min_coord) / dpr;
            let mut clusters: Vec<(f32, f32, usize, usize, bool)> = Vec::new();
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let r = cluster.text_range();
                    let (lo, hi) = map_range(r.start, r.end);
                    let adv = cluster.advance() / dpr;
                    let x_left = x;
                    let x_right = x + adv;
                    x = x_right;
                    let is_rtl = cluster.is_rtl();
                    if lo == hi {
                        continue;
                    }
                    // Collapse split sub-clusters belonging to the same UAX #29 grapheme cluster
                    // (e.g., ZWJ emoji sequences split by fallback fonts).
                    if let Some(last) = clusters.last_mut()
                        && last.2 == lo
                        && last.3 == hi
                    {
                        last.1 = last.1.max(x_right);
                        continue;
                    }
                    clusters.push((x_left, x_right, lo, hi, is_rtl));
                }
            }
            if clusters.is_empty() {
                let line_start = map_range(line.text_range().start, line.text_range().start).0;
                out.push(vec![VisualCursorStop {
                    x_dp: x,
                    byte_offset: line_start,
                    affinity: CaretAffinity::Downstream,
                    alt_offset: None,
                    is_rtl: false,
                }]);
                continue;
            }
            let edge_pair = |lo: usize, hi: usize, is_rtl: bool| {
                if is_rtl {
                    (
                        (hi, CaretAffinity::Upstream),
                        (lo, CaretAffinity::Downstream),
                    )
                } else {
                    (
                        (lo, CaretAffinity::Downstream),
                        (hi, CaretAffinity::Upstream),
                    )
                }
            };
            let mut stops = Vec::with_capacity(clusters.len() + 1);
            let (first_left, _) = edge_pair(clusters[0].2, clusters[0].3, clusters[0].4);
            let mut prev_x = clusters[0].0;
            stops.push(VisualCursorStop {
                x_dp: prev_x,
                byte_offset: first_left.0,
                affinity: first_left.1,
                alt_offset: None,
                is_rtl: clusters[0].4,
            });
            for idx in 0..clusters.len() {
                let (_, right_pos) = edge_pair(clusters[idx].2, clusters[idx].3, clusters[idx].4);
                let next_left = clusters.get(idx + 1).map(|c| edge_pair(c.2, c.3, c.4).0);
                let alt_offset = next_left.filter(|&nl| nl != right_pos);
                let stop_x = clusters[idx].1.max(prev_x);
                prev_x = stop_x;
                stops.push(VisualCursorStop {
                    x_dp: stop_x,
                    byte_offset: right_pos.0,
                    affinity: right_pos.1,
                    alt_offset,
                    is_rtl: clusters[idx].4,
                });
            }
            out.push(stops);
        }
        out
    }

    /// Step the caret visually left (`move_right = false`) or right (`move_right = true`)
    /// using [`CaretAffinity`] to prevent BiDi boundary oscillation (`SPEC-V5-06-R4`).
    #[allow(clippy::too_many_arguments)]
    pub fn move_visual_cursor_with_affinity(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        current_byte: usize,
        current_affinity: CaretAffinity,
        move_right: bool,
    ) -> (usize, CaretAffinity) {
        if text.is_empty() {
            return (0, CaretAffinity::Downstream);
        }
        let lines = self.visual_cursor_lines(text, spec, spans, available_width);
        if lines.is_empty() {
            let next = if move_right {
                next_grapheme_boundary(text, current_byte)
            } else {
                crate::editing::prev_grapheme_boundary(text, current_byte)
            };
            return (next, CaretAffinity::Downstream);
        }
        let find_stop = |needle_byte: usize, exact_affinity: Option<CaretAffinity>| {
            for (li, stops) in lines.iter().enumerate() {
                for (si, s) in stops.iter().enumerate() {
                    let hit = match exact_affinity {
                        Some(aff) => {
                            (s.byte_offset == needle_byte && s.affinity == aff)
                                || s.alt_offset == Some((needle_byte, aff))
                        }
                        None => {
                            s.byte_offset == needle_byte
                                || s.alt_offset.is_some_and(|(b, _)| b == needle_byte)
                        }
                    };
                    if hit {
                        return Some((li, si));
                    }
                }
            }
            None
        };
        let snapped = crate::editing::prev_grapheme_boundary(
            text,
            clamp_char_boundary(text, current_byte).min(text.len()),
        );
        let found = find_stop(current_byte, Some(current_affinity))
            .or_else(|| find_stop(current_byte, None))
            .or_else(|| find_stop(snapped, None))
            .unwrap_or_else(|| {
                let mut best = (0usize, 0usize, usize::MAX);
                for (li, stops) in lines.iter().enumerate() {
                    for (si, s) in stops.iter().enumerate() {
                        let d = s.byte_offset.abs_diff(current_byte);
                        if d < best.2 {
                            best = (li, si, d);
                        }
                    }
                }
                (best.0, best.1)
            });

        let (li, si) = found;
        let line = &lines[li];
        if move_right {
            if si + 1 < line.len() {
                let s = line[si + 1];
                (s.byte_offset, s.affinity)
            } else if li + 1 < lines.len()
                && let Some(s) = lines[li + 1].first()
            {
                (s.byte_offset, s.affinity)
            } else {
                let s = line[si];
                (s.byte_offset, s.affinity)
            }
        } else if si > 0 {
            let s = line[si - 1];
            (s.byte_offset, s.affinity)
        } else if li > 0
            && let Some(s) = lines[li - 1].last()
        {
            (s.byte_offset, s.affinity)
        } else {
            let s = line[si];
            (s.byte_offset, s.affinity)
        }
    }

    /// Compute a caret rectangle in physical layout px respecting [`CaretAffinity`] at BiDi edges.
    pub fn caret_rect_spec_with_affinity(
        &mut self,
        text: &str,
        spec: &TextSpec,
        spans: &[TextSpanSpec],
        available_width: Option<f32>,
        byte_index: usize,
        affinity: CaretAffinity,
    ) -> Option<forma_kernel::Rect> {
        if text.is_empty() {
            return None;
        }
        let (effective_text, layout, _) = self.cached_layout(text, spec, spans, available_width);
        let index = clamp_char_boundary(&effective_text, byte_index);
        let p_affinity = match affinity {
            CaretAffinity::Upstream => parley::Affinity::Upstream,
            CaretAffinity::Downstream => parley::Affinity::Downstream,
        };
        let cursor = parley::Cursor::from_byte_index(&layout, index, p_affinity);
        let b = cursor.geometry(&layout, 2.0 * spec.effective_scale());
        Some(forma_kernel::Rect {
            x: b.x0 as f32,
            y: b.y0 as f32,
            width: (b.x1 - b.x0) as f32,
            height: (b.y1 - b.y0) as f32,
        })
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
    fn visual_bidi_cursor_traverses_ltr_rtl_and_zwj_without_splitting_clusters() {
        let mut e = engine();
        let spec = TextSpec::body().with_available_width(Some(600.0));

        // Mixed LTR + RTL + ZWJ family + flag + combining accent + trailing LTR.
        let mixed = "ab مرحبا 👨‍👩‍👧‍👦 🇨🇳 e\u{0301} cd";
        let valid_bounds = grapheme_boundaries(mixed);
        let lines = e.visual_cursor_lines(mixed, &spec, &[], Some(600.0));
        assert_eq!(lines.len(), 1, "expected single line for mixed sample");
        let stops = &lines[0];
        assert!(stops.len() > 2, "expected multiple visual stops");
        for stop in stops {
            assert!(
                valid_bounds.contains(&stop.byte_offset),
                "stop {} landed inside grapheme cluster",
                stop.byte_offset
            );
        }
        for pair in stops.windows(2) {
            assert!(
                pair[1].x_dp >= pair[0].x_dp,
                "visual stops must be monotonic left-to-right"
            );
        }

        // Forward traversal visits every stop strictly without oscillating across BiDi edges.
        let mut pos = (stops[0].byte_offset, stops[0].affinity);
        let mut visited_fwd = vec![pos];
        for _ in 0..(stops.len() * 2) {
            let next = e.move_visual_cursor_with_affinity(
                mixed,
                &spec,
                &[],
                Some(600.0),
                pos.0,
                pos.1,
                true,
            );
            assert!(
                valid_bounds.contains(&next.0),
                "forward step landed mid-cluster at {}",
                next.0
            );
            if next == pos {
                break;
            }
            pos = next;
            visited_fwd.push(pos);
        }
        assert_eq!(
            visited_fwd.len(),
            stops.len(),
            "forward traversal must hit every visual stop once (no oscillation)"
        );

        // Reverse traversal returns all the way back to the leftmost stop.
        let mut visited_rev = vec![pos];
        for _ in 0..(stops.len() * 2) {
            let prev = e.move_visual_cursor_with_affinity(
                mixed,
                &spec,
                &[],
                Some(600.0),
                pos.0,
                pos.1,
                false,
            );
            assert!(valid_bounds.contains(&prev.0));
            if prev == pos {
                break;
            }
            pos = prev;
            visited_rev.push(pos);
        }
        assert_eq!(visited_rev.len(), stops.len());
        assert_eq!(pos.0, stops[0].byte_offset);

        // Pure RTL: visual left edge is byte `len`, visual right edge is byte `0`.
        let rtl = "مرحبا";
        let rtl_lines = e.visual_cursor_lines(rtl, &spec, &[], Some(600.0));
        assert_eq!(rtl_lines.len(), 1);
        let rstops = &rtl_lines[0];
        assert_eq!(rstops[0].byte_offset, rtl.len());
        assert_eq!(rstops.last().unwrap().byte_offset, 0);
        let step_right = e.move_visual_cursor_with_affinity(
            rtl,
            &spec,
            &[],
            Some(600.0),
            rstops[0].byte_offset,
            rstops[0].affinity,
            true,
        );
        assert!(
            step_right.0 < rtl.len(),
            "ArrowRight on pure RTL must decrease byte offset toward 0"
        );
        let step_left = e.move_visual_cursor_with_affinity(
            rtl,
            &spec,
            &[],
            Some(600.0),
            step_right.0,
            step_right.1,
            false,
        );
        assert_eq!(step_left.0, rtl.len());

        // Ellipsis truncation maps effective_text offsets back into source `text`.
        let long = "abcdefghijklmno";
        let ell_spec = TextSpec::body()
            .with_overflow(TextOverflow::Ellipsis)
            .with_max_lines(Some(1))
            .with_available_width(Some(45.0));
        let ell_lines = e.visual_cursor_lines(long, &ell_spec, &[], Some(45.0));
        assert_eq!(ell_lines.len(), 1);
        assert_eq!(ell_lines[0].last().unwrap().byte_offset, long.len());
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
        let shaped = e.shape_glyph_runs(text, &spec, &spans, None, (0.0, 0.0));
        let glyph_count: usize = shaped.runs.iter().map(|r| r.run.glyphs.len()).sum();
        assert_eq!(glyph_count, 3, "三个汉字各一个字形");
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
    fn shape_glyph_runs_propagates_colors_backgrounds_underlines_and_caches() {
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
        let out = e.shape_glyph_runs(text, &spec, &spans, Some(400.0), (10.0, 20.0));
        assert!(!out.runs.is_empty());
        assert!(out.runs.iter().any(|r| r.color_override == Some(fn_color)));
        assert!(out.runs.iter().any(|r| r.color_override == Some(cjk_color)));
        assert_eq!(out.backgrounds.len(), 1);
        assert_eq!(out.backgrounds[0].1, bg_color);
        assert_eq!(out.underlines.len(), 1);
        assert_eq!(out.underlines[0].1, fn_color);
        assert!((out.underlines[0].0.height - 1.25).abs() < 0.01);
        let out2 = e.shape_glyph_runs(text, &spec, &spans, Some(400.0), (10.0, 20.0));
        assert_eq!(out.runs.len(), out2.runs.len());
        assert_eq!(out.backgrounds, out2.backgrounds);
        assert_eq!(out.underlines, out2.underlines);
    }

    #[test]
    fn shape_glyph_runs_does_not_duplicate_glyphs_across_color_spans() {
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

        let plain = e.shape_glyph_runs(line, &spec, &[], Some(600.0), (12.0, 24.0));
        let styled = e.shape_glyph_runs(line, &spec, &spans, Some(600.0), (12.0, 24.0));
        let plain_count: usize = plain.runs.iter().map(|r| r.run.glyphs.len()).sum();
        let styled_count: usize = styled.runs.iter().map(|r| r.run.glyphs.len()).sum();
        assert_eq!(styled_count, plain_count);

        let distinct_colors: std::collections::HashSet<[u8; 4]> = styled
            .runs
            .iter()
            .filter_map(|r| r.color_override)
            .collect();
        assert!(distinct_colors.len() >= 5);
        assert_eq!(styled.backgrounds.len(), 1);
        assert_eq!(styled.underlines.len(), 1);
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
    fn small_capacity_engine_still_measures_correctly() {
        let mut e = TextEngine::with_cache_capacity(1);
        e.register_embedded_noto_sans();
        let spec = TextStyleSpec::body();
        let a = e.measure("x", &spec, None);
        let b = e.measure("yy", &spec, None);
        assert_ne!(a, b);
    }

    #[test]
    fn text_handles_grapheme_mono_ellipsis_and_empty_caret() {
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(prev_grapheme_boundary(family, family.len()), 0);
        assert_eq!(next_grapheme_boundary(family, 0), family.len());

        let mut e = engine();

        let sans = TextSpec::body()
            .with_family(FontFamily::SansSerif)
            .with_embedded_noto(true);
        let mono = TextSpec::body().with_family(FontFamily::Monospace);
        let sans_i = e.measure_spec_rich("iiiii", &sans, &[], None).width;
        let sans_w = e.measure_spec_rich("WWWWW", &sans, &[], None).width;
        let mono_i = e.measure_spec_rich("iiiii", &mono, &[], None).width;
        let mono_w = e.measure_spec_rich("WWWWW", &mono, &[], None).width;
        assert!(sans_i < sans_w * 0.6);
        assert!((mono_i - mono_w).abs() < 1.0);
        assert!((mono_i - sans_i).abs() > 1.0);

        let ellipsis_spec = TextSpec::body()
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis);
        let long_text = "This is a very long sentence that definitely overflows a narrow box";
        let tm = e.measure_spec_rich(long_text, &ellipsis_spec, &[], Some(100.0));
        assert_eq!(tm.line_count, 1);
        assert!(tm.width <= 100.5);

        let empty_rect = e.caret_rect_for_empty(&TextSpec::body());
        assert!(empty_rect.width > 0.0 && empty_rect.height > 0.0);
        let custom_rect = e.caret_rect_for_empty(&TextSpec::body().with_line_height(Some(28.0)));
        assert!((custom_rect.height - 28.0).abs() < 0.01);
    }

    #[test]
    fn scale_factor_doubles_measured_dimensions() {
        let mut e = engine();
        let s1 = e.measure_spec_rich("Scale", &TextSpec::body().with_scale_factor(1.0), &[], None);
        let s2 = e.measure_spec_rich("Scale", &TextSpec::body().with_scale_factor(2.0), &[], None);
        assert!((s2.width - s1.width * 2.0).abs() < 2.0);
        assert!((s2.height - s1.height * 2.0).abs() < 2.0);
    }

    #[test]
    fn face_metadata_cache_reuses_parsed_font_entry() {
        let mut e = engine();
        assert_eq!(e.cached_face_count(), 0);
        let _ = e.shape_glyph_runs("AAA", &TextStyleSpec::body(), &[], None, (0.0, 20.0));
        let first = e.cached_face_count();
        assert!(first >= 1);
        let _ = e.shape_glyph_runs("BBB", &TextStyleSpec::body(), &[], None, (0.0, 20.0));
        assert_eq!(e.cached_face_count(), first);
    }

    #[test]
    fn register_embedded_noto_sans_is_idempotent_and_selection_guards_inputs() {
        let mut e = engine();
        e.register_embedded_noto_sans();
        e.register_embedded_noto_sans();
        let spec = TextStyleSpec::body();
        let text = "中文ab";
        assert!(
            e.selection_rects(text, &spec, &[], Some(f32::NAN), 1, 5)
                .len()
                <= 1
        );
        assert!(e.caret_rect(text, &spec, &[], Some(-20.0), 1).is_some());
        assert!(
            e.caret_rect(text, &spec, &[], Some(f32::INFINITY), 999)
                .is_some()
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

    #[test]
    fn register_font_data_evicts_cache_and_shapes_generic_sans_serif() {
        let mut e = TextEngine::new();
        let spec = TextSpec::body()
            .with_family(FontFamily::SansSerif)
            .with_embedded_noto(false);
        let _ = e.measure_spec_rich("Dynamic font", &spec, &[], None);
        let _ = e.measure_spec_rich("Dynamic font", &spec, &[], None);
        let before = e.cache_stats();
        assert_eq!(before.shape_misses, 1);
        assert_eq!(before.shape_hits, 1);

        // Empty data is a no-op and must not evict cached entries.
        e.register_font_data(Vec::new());
        let _ = e.measure_spec_rich("Dynamic font", &spec, &[], None);
        assert_eq!(e.cache_stats().shape_hits, 2);

        let latin_ttf = include_bytes!("../assets/NotoSans-Regular.ttf").to_vec();
        e.register_font_data(latin_ttf);
        assert_eq!(e.cache_stats(), CacheStats::default());

        let _ = e.measure_spec_rich("Dynamic font", &spec, &[], None);
        let after = e.cache_stats();
        assert_eq!(after.shape_misses, 1);
        assert_eq!(after.shape_hits, 0);

        let shaped = e.shape_glyph_runs_spec("Dynamic font", &spec, &[], None, (0.0, 20.0));
        assert!(!shaped.runs.is_empty());
        assert!(
            shaped.runs.iter().any(|r| !r.run.glyphs.is_empty()),
            "generic SansSerif must shape non-empty glyphs after register_font_data"
        );
    }

    #[test]
    fn closest_byte_index_tracks_point_and_rejects_empty_or_non_finite() {
        let mut e = engine();
        let spec = TextStyleSpec::body();

        // Empty text and non-finite coordinates return None.
        assert_eq!(e.closest_byte_index("", &spec, &[], None, 10.0, 4.0), None);
        assert_eq!(
            e.closest_byte_index("Hello", &spec, &[], None, f32::NAN, 4.0),
            None
        );
        assert_eq!(
            e.closest_byte_index("Hello", &spec, &[], None, 4.0, f32::INFINITY),
            None
        );
        assert_eq!(
            e.closest_byte_index("Hello", &spec, &[], None, f32::NEG_INFINITY, 0.0),
            None
        );

        let text = "Hello world";
        let start = e.closest_byte_index(text, &spec, &[], None, 0.0, 4.0);
        let end = e.closest_byte_index(text, &spec, &[], None, 1000.0, 4.0);
        let caret_mid = e
            .caret_rect(text, &spec, &[], None, 5)
            .expect("mid caret rect");
        let mid =
            e.closest_byte_index(text, &spec, &[], None, caret_mid.x + 0.5, caret_mid.y + 4.0);

        assert_eq!(start, Some(0));
        assert_eq!(end, Some(text.len()));
        assert_eq!(mid, Some(5));

        // CJK / emoji UTF-8 boundary safety.
        let utf8 = "a😀b你好";
        for x in [0.0_f32, 8.0, 24.0, 40.0, 64.0, 500.0] {
            let idx = e
                .closest_byte_index(utf8, &spec, &[], None, x, 4.0)
                .expect("finite hit");
            assert!(
                utf8.is_char_boundary(idx),
                "index {idx} not on char boundary"
            );
            assert!(idx <= utf8.len());
        }
    }

    #[test]
    fn shape_cache_hit_shares_arc_without_clone() {
        let mut e = engine();
        let spec = TextSpec::body();
        let key = TextCacheKey::from_spec_with_spans("Arc zero clone", &spec, &[]);

        let (t1, l1, _) = e.cached_layout("Arc zero clone", &spec, &[], Some(200.0));
        let (t2, l2, _) = e.cached_layout("Arc zero clone", &spec, &[], Some(200.0));
        assert_eq!(t1, t2);
        assert!(Arc::ptr_eq(&l1, &l2));
        assert_eq!(Arc::strong_count(&l1), 3);

        assert!(e.cache.layout(&key, Some(100.0)).is_none());
        let hit = e.cache.layout(&key, Some(200.0)).expect("cached layout");
        assert!(Arc::ptr_eq(&hit, &l1));
    }

    #[test]
    fn rich_editor_multiline_and_span_preserving_ellipsis() {
        let mut e = engine();
        let multi = e.measure_spec_rich("line1\nline2", &TextSpec::body(), &[], Some(200.0));
        assert!(
            multi.line_count >= 2,
            "newline must yield >= 2 lines, got {}",
            multi.line_count
        );

        let family = "👨\u{200d}👩\u{200d}👧\u{200d}👦";
        let red = [220, 30, 30, 255];
        let blue = [30, 90, 230, 255];
        let text = format!("Hi{family} world suffix");
        let suffix_start = format!("Hi{family} ").len();
        let spans = [
            TextSpanSpec {
                start: 0,
                end: 2,
                weight: 700,
                size: 16.0,
                color: Some(red),
                italic: false,
                underline: false,
                background: None,
            },
            TextSpanSpec {
                start: suffix_start as u32,
                end: text.len() as u32,
                weight: 400,
                size: 16.0,
                color: Some(blue),
                italic: false,
                underline: true,
                background: Some([255, 240, 120, 255]),
            },
        ];
        let spec = TextSpec::body()
            .with_font_size(16.0)
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::Ellipsis);
        let narrow = e
            .measure_spec_rich(&format!("Hi{family}…"), &spec, &[], None)
            .width
            + 2.0;
        let out = e.layout_with_overflow_and_widths(&text, &spec, &spans, Some(narrow), false);
        assert!(out.truncated, "narrow width must truncate");
        assert!(
            out.text.ends_with(ELLIPSIS),
            "truncated text must end with ellipsis, got {:?}",
            out.text
        );
        let prefix = out.text.strip_suffix(ELLIPSIS).unwrap();
        assert!(
            text.is_char_boundary(prefix.len()),
            "ellipsis must not split UTF-8"
        );
        assert!(
            prefix.ends_with(family) || !prefix.contains('👨'),
            "ellipsis must not split ZWJ grapheme cluster, got {:?}",
            prefix
        );
        let shaped = e.shape_glyph_runs_spec(&text, &spec, &spans, Some(narrow), (0.0, 0.0));
        assert!(
            shaped.runs.iter().any(|r| r.color_override == Some(red)),
            "prefix bold/red span must be retained after ellipsis truncation"
        );
        assert!(
            !shaped.runs.iter().any(|r| r.color_override == Some(blue)),
            "suffix-only span must not bleed onto ellipsis glyph"
        );
        assert!(
            shaped.underlines.is_empty() && shaped.backgrounds.is_empty(),
            "suffix-only underline/background must not bleed onto ellipsis"
        );
    }

    #[cfg(feature = "embedded-cjk-font")]
    #[test]
    fn set_fallbacks_preserves_system_hani_chain() {
        use parley::fontique::{FallbackKey, Script};

        let mut e = TextEngine::new();
        let sentinel_bytes = include_bytes!("../assets/NotoSans-Regular.ttf");
        let sentinel_blob = Blob::new(Arc::new(sentinel_bytes.to_vec().into_boxed_slice())
            as Arc<dyn AsRef<[u8]> + Send + Sync>);
        let sentinel_reg = e.font_ctx.collection.register_fonts(sentinel_blob, None);
        let sentinel_family = sentinel_reg.first().expect("sentinel font").0;
        let hani_key = FallbackKey::new(Script::from_bytes(*b"Hani"), None);
        let _ = e
            .font_ctx
            .collection
            .append_fallbacks(hani_key, core::iter::once(sentinel_family));
        let before: Vec<_> = e.font_ctx.collection.fallback_families(hani_key).collect();
        assert!(
            before.contains(&sentinel_family),
            "pre-existing sentinel must be in Hani fallback chain"
        );

        e.register_embedded_noto_sans();
        e.register_embedded_noto_sans();
        let after: Vec<_> = e.font_ctx.collection.fallback_families(hani_key).collect();
        assert!(
            after.len() >= before.len(),
            "register_embedded_noto_sans must append, not shrink Hani fallback chain"
        );
        assert_eq!(
            &after[..before.len()],
            before.as_slice(),
            "pre-existing Hani fallback families must remain ahead of embedded Noto Sans SC"
        );
    }

    #[test]
    fn optional_font_pack_rejects_invalid_headers() {
        let mut e = TextEngine::new();
        for bad in [
            b"".as_slice(),
            b"OT".as_slice(),
            b"garbage".as_slice(),
            b"ttcf\x00\x01\x00\x00\x00\x00\x00\x00".as_slice(),
        ] {
            assert!(
                matches!(
                    e.register_optional_font_pack(bad),
                    Err(forma_kernel::FormaError::InvalidOperation { .. })
                ),
                "expected InvalidOperation for {bad:?}"
            );
        }
    }

    /// Minimal deterministic in-memory TTF covering Latin + Arabic code points for BiDi hit-tests.
    fn build_test_arabic_latin_ttf() -> Vec<u8> {
        let push_u16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
        let push_i16 = |out: &mut Vec<u8>, v: i16| out.extend_from_slice(&v.to_be_bytes());
        let push_u32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_be_bytes());
        let pad4 = |out: &mut Vec<u8>| {
            while !out.len().is_multiple_of(4) {
                out.push(0);
            }
        };

        let chars = [' ', 'a', 'b', 'ا', 'ب', 'ح', 'ر', 'م'];
        let mut mappings = Vec::new();
        let mut glyf = Vec::new();
        let mut loca = vec![0u32];
        let mut hmtx = Vec::new();
        push_u16(&mut hmtx, 500);
        push_i16(&mut hmtx, 0);

        for (i, ch) in chars.into_iter().enumerate() {
            let gid = (i + 1) as u16;
            mappings.push((ch as u32, u32::from(gid)));
            loca.push(glyf.len() as u32);
            if ch == ' ' {
                push_u16(&mut hmtx, 300);
                push_i16(&mut hmtx, 0);
            } else {
                let w: i16 = if ch.is_ascii() { 500 } else { 800 };
                let x0: i16 = 40;
                let x1: i16 = w - 40;
                let mut g = Vec::new();
                push_i16(&mut g, 1);
                push_i16(&mut g, x0);
                push_i16(&mut g, 0);
                push_i16(&mut g, x1);
                push_i16(&mut g, 700);
                push_u16(&mut g, 3);
                push_u16(&mut g, 0);
                g.extend_from_slice(&[1, 1, 1, 1]);
                push_i16(&mut g, x0);
                push_i16(&mut g, x1 - x0);
                push_i16(&mut g, 0);
                push_i16(&mut g, x0 - x1);
                push_i16(&mut g, 0);
                push_i16(&mut g, 0);
                push_i16(&mut g, 700);
                push_i16(&mut g, 0);
                pad4(&mut g);
                glyf.extend_from_slice(&g);
                push_u16(&mut hmtx, w as u16);
                push_i16(&mut hmtx, x0);
            }
        }
        loca.push(glyf.len() as u32);
        let num_glyphs = (chars.len() + 1) as u16;

        let mut loca_bytes = Vec::new();
        for off in loca {
            push_u32(&mut loca_bytes, off);
        }
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        head[40..42].copy_from_slice(&1000i16.to_be_bytes());
        head[42..44].copy_from_slice(&800i16.to_be_bytes());
        head[50..52].copy_from_slice(&1i16.to_be_bytes());

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

        let mut maxp = Vec::new();
        push_u32(&mut maxp, 0x0001_0000);
        push_u16(&mut maxp, num_glyphs);
        maxp.resize(32, 0);

        let mut post = Vec::new();
        push_u32(&mut post, 0x0003_0000);
        post.resize(32, 0);

        let mut os2 = vec![0u8; 96];
        os2[0..2].copy_from_slice(&3u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        os2[42..46].copy_from_slice(&(1u32 | (1 << 13)).to_be_bytes());
        os2[62..64].copy_from_slice(&0x0040u16.to_be_bytes());
        os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes());
        os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes());
        os2[68..70].copy_from_slice(&800i16.to_be_bytes());
        os2[70..72].copy_from_slice(&(-200i16).to_be_bytes());
        os2[74..76].copy_from_slice(&800u16.to_be_bytes());
        os2[76..78].copy_from_slice(&200u16.to_be_bytes());

        let mut cmap_sub = Vec::new();
        push_u16(&mut cmap_sub, 12);
        push_u16(&mut cmap_sub, 0);
        push_u32(&mut cmap_sub, (16 + mappings.len() * 12) as u32);
        push_u32(&mut cmap_sub, 0);
        push_u32(&mut cmap_sub, mappings.len() as u32);
        for (cp, gid) in mappings {
            push_u32(&mut cmap_sub, cp);
            push_u32(&mut cmap_sub, cp);
            push_u32(&mut cmap_sub, gid);
        }
        let mut cmap = Vec::new();
        push_u16(&mut cmap, 0);
        push_u16(&mut cmap, 2);
        let sub_off = 20u32;
        push_u16(&mut cmap, 0);
        push_u16(&mut cmap, 4);
        push_u32(&mut cmap, sub_off);
        push_u16(&mut cmap, 3);
        push_u16(&mut cmap, 10);
        push_u32(&mut cmap, sub_off);
        cmap.extend_from_slice(&cmap_sub);

        let family = "FormaTestArabic";
        let records = [
            (1u16, family),
            (2, "Regular"),
            (4, "FormaTestArabic Regular"),
            (6, "FormaTestArabic-Regular"),
            (16, family),
        ];
        let mut strings = Vec::new();
        let mut meta = Vec::new();
        for (id, text) in records {
            let off = strings.len() as u16;
            for u in text.encode_utf16() {
                push_u16(&mut strings, u);
            }
            meta.push((id, strings.len() as u16 - off, off));
        }
        let mut name = Vec::new();
        push_u16(&mut name, 0);
        push_u16(&mut name, meta.len() as u16);
        push_u16(&mut name, (6 + meta.len() * 12) as u16);
        for (id, len, off) in meta {
            push_u16(&mut name, 3);
            push_u16(&mut name, 1);
            push_u16(&mut name, 0x0409);
            push_u16(&mut name, id);
            push_u16(&mut name, len);
            push_u16(&mut name, off);
        }
        name.extend_from_slice(&strings);

        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"OS/2", os2),
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca_bytes),
            (b"maxp", maxp),
            (b"name", name),
            (b"post", post),
        ];
        tables.sort_by_key(|(tag, _)| **tag);
        let num_tables = tables.len() as u16;
        let mut entry_selector = 0u16;
        let mut max_pow2 = 1u16;
        while max_pow2 * 2 <= num_tables {
            max_pow2 *= 2;
            entry_selector += 1;
        }
        let mut font = Vec::new();
        push_u32(&mut font, 0x0001_0000);
        push_u16(&mut font, num_tables);
        push_u16(&mut font, max_pow2 * 16);
        push_u16(&mut font, entry_selector);
        push_u16(&mut font, num_tables * 16 - max_pow2 * 16);
        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in &tables {
            font.extend_from_slice(*tag);
            push_u32(&mut font, 0);
            push_u32(&mut font, offset as u32);
            push_u32(&mut font, data.len() as u32);
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            font.extend_from_slice(&data);
            pad4(&mut font);
        }
        font
    }

    #[test]
    fn ime_hit_test_lines_orders_rtl_and_bidi_stops_visually() {
        use crate::spec::TextDirection;

        let mut e = TextEngine::new();
        e.register_font_data(build_test_arabic_latin_ttf());
        let rtl_spec = TextSpec::body()
            .with_family(FontFamily::Named("FormaTestArabic".into()))
            .with_font_size(20.0)
            .with_direction(TextDirection::Rtl);

        let rtl_text = "مرحبا";
        let rtl_lines = e.ime_hit_test_lines(rtl_text, &rtl_spec, &[], Some(200.0));
        assert_eq!(rtl_lines.len(), 1);
        let rtl_stops = &rtl_lines[0].2;
        assert!(
            rtl_stops.len() >= 10,
            "expected per-cluster stops, got {rtl_stops:?}"
        );
        for pair in rtl_stops.windows(2) {
            assert!(
                pair[0].0 <= pair[1].0 + 1e-4,
                "x must progress monotonically left-to-right: {rtl_stops:?}"
            );
            assert!(
                pair[0].1 >= pair[1].1,
                "RTL UTF-16 offsets must descend left-to-right: {rtl_stops:?}"
            );
        }
        assert_eq!(
            rtl_stops.first().unwrap().1,
            5,
            "left edge of RTL line must be end offset 5: {rtl_stops:?}"
        );
        assert_eq!(
            rtl_stops.last().unwrap().1,
            0,
            "right edge of RTL line must be start offset 0: {rtl_stops:?}"
        );

        let bidi_spec = rtl_spec.with_direction(TextDirection::Ltr);
        let bidi_text = "ab مرحبا";
        let bidi_lines = e.ime_hit_test_lines(bidi_text, &bidi_spec, &[], Some(200.0));
        assert_eq!(bidi_lines.len(), 1);
        let bidi_stops = &bidi_lines[0].2;
        for pair in bidi_stops.windows(2) {
            assert!(
                pair[0].0 <= pair[1].0 + 1e-4,
                "BiDi x must progress monotonically left-to-right: {bidi_stops:?}"
            );
        }
        let ltr_offsets: Vec<usize> = bidi_stops.iter().filter(|s| s.1 < 3).map(|s| s.1).collect();
        let rtl_offsets: Vec<usize> = bidi_stops.iter().filter(|s| s.1 > 3).map(|s| s.1).collect();
        assert_eq!(
            ltr_offsets,
            vec![0, 1, 1, 2, 2],
            "LTR prefix stops: {bidi_stops:?}"
        );
        assert_eq!(
            rtl_offsets,
            vec![8, 7, 7, 6, 6, 5, 5, 4, 4],
            "RTL suffix must descend visually: {bidi_stops:?}"
        );
    }
}
