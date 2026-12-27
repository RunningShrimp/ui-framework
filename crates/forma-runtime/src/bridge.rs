//! `TextEngine → LeafTextBridge` 适配器(详设 §4):依赖方向合规的桥组装点。
//!
//! 依赖方向禁止 `forma-text → forma-layout`,故 text→layout 的桥在本层
//! 向上闭环(ADR-005);叶子文本载荷表也在本层持有(详设 §4,等前端 DSL
//! 落地后改由组合根注入)。

use std::collections::BTreeMap;

use forma_kernel::NodeId;
use forma_layout::{LeafText, LeafTextBridge};
use forma_text::{FontStack, TextEngine, TextSpanSpec, TextStyleSpec};

/// 把 [`forma_text::TextEngine`] 适配为布局叶子测量桥(详设 §4)。
pub struct TextBridgeAdapter<'a> {
    /// 文本测量引擎(P1 后、P3 布局期独占借用)。
    text: &'a mut TextEngine,
    /// 引擎侧叶子文本载荷表(全 owned,详设 §4)。
    texts: &'a BTreeMap<NodeId, LeafText>,
    /// 动态字体倍率(platform-dlp §4.1 轴 4;AX-M17 详设 §2.3),默认 1.0。
    text_scale: f32,
}

impl<'a> TextBridgeAdapter<'a> {
    /// 组装桥:引擎 + 载荷表只读引用,倍率 1.0。
    pub fn new(text: &'a mut TextEngine, texts: &'a BTreeMap<NodeId, LeafText>) -> Self {
        Self {
            text,
            texts,
            text_scale: 1.0,
        }
    }

    /// 带动态字体倍率组装(AX-M17 详设 §2.3):测量与字形必须用同一倍率。
    #[must_use]
    pub fn with_text_scale(mut self, text_scale: f32) -> Self {
        self.text_scale = text_scale;
        self
    }
}

impl LeafTextBridge for TextBridgeAdapter<'_> {
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText> {
        self.texts.get(&node).cloned()
    }

    fn measure(&mut self, leaf: &LeafText, available: Option<f32>) -> (f32, f32) {
        // 样式与 span 只经 E-M7 唯一出口进入文本层(字号、字重、行高同源),
        // 并带上环境倍率(AX-M17)。
        let spec = text_style_at_scale(leaf, self.text_scale);
        let m = if leaf.spans.is_empty() {
            self.text.measure(&leaf.content, &spec, available)
        } else {
            let spans = text_spans_at_scale(leaf, self.text_scale);
            self.text
                .measure_rich(&leaf.content, &spec, &spans, available)
        };
        // 量宽一律向上取整再加 0.5px,吸收塑形亚像素舍入(§4.4)。
        // 否则「宽度恰好等于整行」时末字被挤到第二行,而高度仍按一行返回:
        // 嵌套自动宽列里长描述曾复现(原生窗口 demo,avail 恰等于文本宽)。
        let width = m.width.ceil() + 0.5;
        (width, m.height)
    }

    /// 最小内容宽:自然测量取 `min_content_width`(断行点最窄宽),再按该宽折行取高。
    /// row/flex 收缩以它为 flex base,避免文本把容器撑破(§4.4 两遍测量)。
    fn measure_min_content(&mut self, leaf: &LeafText) -> (f32, f32) {
        let spec = text_style_at_scale(leaf, self.text_scale);
        let spans = text_spans_at_scale(leaf, self.text_scale);
        let natural = if spans.is_empty() {
            self.text.measure(&leaf.content, &spec, None)
        } else {
            self.text.measure_rich(&leaf.content, &spec, &spans, None)
        };
        let min_width = natural.min_content_width.max(1.0);
        let wrapped = if spans.is_empty() {
            self.text.measure(&leaf.content, &spec, Some(min_width))
        } else {
            self.text
                .measure_rich(&leaf.content, &spec, &spans, Some(min_width))
        };
        (min_width, wrapped.height)
    }

    fn measure_baseline(&mut self, leaf: &LeafText, available: Option<f32>) -> Option<f32> {
        let spec = text_style_at_scale(leaf, self.text_scale);
        let m = if leaf.spans.is_empty() {
            self.text.measure(&leaf.content, &spec, available)
        } else {
            let spans = text_spans_at_scale(leaf, self.text_scale);
            self.text
                .measure_rich(&leaf.content, &spec, &spans, available)
        };
        m.first_baseline
    }
}

/// 叶子文本 → 文本层样式规格的唯一出口(E-M7 详设 §2.1)。
///
/// 字号、字重、行高都取自叶子载荷:行高必须有限且 > 0,否则按 `None`
/// (字体度量默认)处理——非法行高在这里统一兜底,调用点不再各自判断。
/// 生效倍率:有限且 > 0 才采用,否则按 1.0(非法环境值不应把文本量成 0)。
fn effective_scale(text_scale: f32) -> f32 {
    if text_scale.is_finite() && text_scale > 0.0 {
        text_scale
    } else {
        1.0
    }
}

/// [`text_style`] 的带倍率版本:字号与行高同乘 `text_scale`(AX-M17 详设 §2.3)。
///
/// 叶子字号是「已含角色字号的最终字号」,环境倍率直接在其上相乘;
/// 行高缩放后仍须有限且 > 0,否则退回字体度量默认。
pub(crate) fn text_style_at_scale(leaf: &LeafText, text_scale: f32) -> TextStyleSpec {
    let scale = effective_scale(text_scale);
    TextStyleSpec {
        font_size: leaf.font_size * scale,
        weight: leaf.weight,
        stack: FontStack::EmbeddedNotoSans,
        line_height_px: leaf
            .line_height_px
            .map(|px| px * scale)
            .filter(|px| px.is_finite() && *px > 0.0),
    }
}

/// 叶子文本 → 文本层 span 覆盖的唯一出口(E-M7 详设 §2.2;字节偏移原样传递)。
/// [`text_spans`] 的带倍率版本:span 字号同乘 `text_scale`,偏移与字重不变。
pub(crate) fn text_spans_at_scale(leaf: &LeafText, text_scale: f32) -> Vec<TextSpanSpec> {
    let scale = effective_scale(text_scale);
    leaf.spans
        .iter()
        .map(|s| TextSpanSpec {
            start: s.start,
            end: s.end,
            weight: s.weight,
            size: s.size * scale,
            color: s.color,
            italic: s.italic,
            underline: s.underline,
            background: s.background,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(text: &str, size: f32, weight: u16) -> LeafText {
        LeafText {
            content: text.to_owned(),
            font_size: size,
            weight,
            line_height_px: None,
            spans: Vec::new(),
            multiline: false,
        }
    }

    // 详设 §7-6:适配器度量经真 TextEngine,与直调 measure 同值。
    // CJK 定宽叶子的回归:量宽后按同宽塑形必须仍是一行(否则末字折行、高度失配重叠)。
    #[test]
    fn unconstrained_measure_keeps_mixed_text_on_single_line() {
        let mut engine = TextEngine::new();
        let texts = BTreeMap::new();
        let mut adapter = TextBridgeAdapter::new(&mut engine, &texts);
        let text = "FormaUI 网页端到端";
        let (w, _) = adapter.measure(&leaf(text, 20.0, 600), None);
        let spec = TextStyleSpec {
            font_size: 20.0,
            weight: 600,
            stack: FontStack::EmbeddedNotoSans,
            line_height_px: None,
        };
        let m = TextEngine::new().measure(text, &spec, Some(w));
        assert_eq!(
            m.line_count, 1,
            "measured width {w} must hold the whole line"
        );
    }

    // §4.4 两遍测量:定宽约束下量宽留 0.5px 余量,按该宽再塑形仍是一行;
    // 否则「可用宽恰等于文本宽」时末字折行、高度失配(原生窗口 demo 复现)。
    #[test]
    fn constrained_measure_pads_width_so_last_glyph_does_not_wrap() {
        let mut engine = TextEngine::new();
        let texts = BTreeMap::new();
        let mut adapter = TextBridgeAdapter::new(&mut engine, &texts);
        let text = "NSApplication event loop -> P0..P7 -> NSImageView";
        let (w, _) = adapter.measure(&leaf(text, 14.0, 400), Some(440.0));
        let spec = TextStyleSpec {
            font_size: 14.0,
            weight: 400,
            stack: FontStack::EmbeddedNotoSans,
            line_height_px: None,
        };
        let m = TextEngine::new().measure(text, &spec, Some(w));
        assert_eq!(m.line_count, 1, "padded width {w} must hold the line");
    }

    // §4.4:最小内容宽必须比自然宽窄,且按最窄断行宽折行后高度变大。
    #[test]
    fn min_content_measure_is_narrower_and_wraps() {
        let mut engine = TextEngine::new();
        let texts = BTreeMap::new();
        let mut adapter = TextBridgeAdapter::new(&mut engine, &texts);
        let text = "这是一段很长的中文说明文字用来验证最小内容宽度与折行高度";
        let (natural_w, natural_h) = adapter.measure(&leaf(text, 14.0, 400), None);
        let (min_w, min_h) = adapter.measure_min_content(&leaf(text, 14.0, 400));
        assert!(min_w < natural_w, "min {min_w} 应小于 natural {natural_w}");
        assert!(min_h > natural_h, "min 高度 {min_h} 应大于单行 {natural_h}");
    }

    #[test]
    fn text_bridge_adapter_measures_via_text_engine() {
        let mut engine = TextEngine::new();
        let mut texts = BTreeMap::new();
        texts.insert(
            NodeId {
                index: 1,
                generation: 0,
            },
            LeafText {
                content: "hello".to_string(),
                font_size: 16.0,
                weight: 400,
                line_height_px: None,
                spans: Vec::new(),
                multiline: false,
            },
        );
        let mut adapter = TextBridgeAdapter::new(&mut engine, &texts);

        assert!(
            adapter
                .leaf_text(NodeId {
                    index: 1,
                    generation: 0
                })
                .is_some()
        );
        assert!(
            adapter
                .leaf_text(NodeId {
                    index: 2,
                    generation: 0
                })
                .is_none()
        );

        let (w, h) = adapter.measure(&leaf("hello", 16.0, 400), None);
        let direct = {
            let spec = TextStyleSpec {
                font_size: 16.0,
                weight: 400,
                stack: FontStack::EmbeddedNotoSans,
                line_height_px: None,
            };
            let m = engine.measure("hello", &spec, None);
            (m.width, m.height)
        };
        // 桥对定宽叶子加舍入余量(见 `measure` 注释),宽度不小于直调值,高度一致。
        assert!(w >= direct.0 && w - direct.0 < 1.0);
        assert_eq!(h, direct.1);
        assert!(w > 0.0 && h > 0.0);
    }

    // E-M7 §2.1:非法行高(0、负数、NaN、无穷)在出口处退回字体度量默认。
    #[test]
    fn invalid_line_height_falls_back_to_default() {
        for bad in [0.0, -4.0, f32::NAN, f32::INFINITY] {
            let mut item = leaf("x", 14.0, 400);
            item.line_height_px = Some(bad);
            assert_eq!(
                text_style_at_scale(&item, 1.0).line_height_px,
                None,
                "line height {bad}"
            );
        }
        let mut item = leaf("x", 14.0, 400);
        item.line_height_px = Some(30.0);
        assert_eq!(text_style_at_scale(&item, 1.0).line_height_px, Some(30.0));
    }

    // AX-M17 §2.3:倍率同时作用于字号、行高与 span 字号;偏移与字重不变。
    #[test]
    fn text_scale_scales_font_line_height_and_spans_together() {
        let mut item = leaf("x", 14.0, 400);
        item.line_height_px = Some(20.0);
        item.spans
            .push(forma_layout::LeafSpan::plain(0, 1, 700, 28.0));
        let spec = text_style_at_scale(&item, 1.5);
        assert_eq!(spec.font_size, 21.0);
        assert_eq!(spec.line_height_px, Some(30.0));
        let spans = text_spans_at_scale(&item, 1.5);
        assert_eq!(spans[0].size, 42.0);
        assert_eq!((spans[0].start, spans[0].end, spans[0].weight), (0, 1, 700));
    }

    // AX-M17 §2.3:非法倍率按 1.0 处理,不得把文本量成 0。
    #[test]
    fn invalid_text_scale_falls_back_to_one() {
        let item = leaf("x", 14.0, 400);
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(text_style_at_scale(&item, bad).font_size, 14.0);
        }
    }

    // AX-M17 §2.3:带倍率的桥测出的行高与字号同步放大。
    #[test]
    fn adapter_measure_follows_text_scale() {
        let mut engine = TextEngine::new();
        engine.register_embedded_noto_sans();
        let mut item = leaf("hello", 16.0, 400);
        item.line_height_px = Some(20.0);
        let texts = BTreeMap::new();
        let (_, base_height) =
            TextBridgeAdapter::new(&mut engine, &texts).measure(&item, Some(400.0));
        let (width, height) = TextBridgeAdapter::new(&mut engine, &texts)
            .with_text_scale(2.0)
            .measure(&item, Some(400.0));
        assert_eq!(height, base_height * 2.0);
        assert!(width > 60.0, "倍率放大后量宽应同步变宽,实际 {width}");
    }
}
