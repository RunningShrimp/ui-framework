//! `TextEngine → LeafTextBridge` 适配器(详设 §4):依赖方向合规的桥组装点。
//!
//! 依赖方向禁止 `forma-text → forma-layout`,故 text→layout 的桥在本层
//! 向上闭环(ADR-005);叶子文本载荷表也在本层持有(详设 §4,等前端 DSL
//! 落地后改由组合根注入)。

use std::collections::BTreeMap;

use forma_kernel::NodeId;
use forma_layout::{LeafText, LeafTextBridge};
use forma_text::{FontStack, TextEngine, TextStyleSpec};

/// 把 [`forma_text::TextEngine`] 适配为布局叶子测量桥(详设 §4)。
pub struct TextBridgeAdapter<'a> {
    /// 文本测量引擎(P1 后、P3 布局期独占借用)。
    text: &'a mut TextEngine,
    /// 引擎侧叶子文本载荷表(全 owned,详设 §4)。
    texts: &'a BTreeMap<NodeId, LeafText>,
}

impl<'a> TextBridgeAdapter<'a> {
    /// 组装桥:引擎 + 载荷表只读引用。
    pub fn new(text: &'a mut TextEngine, texts: &'a BTreeMap<NodeId, LeafText>) -> Self {
        Self { text, texts }
    }
}

impl LeafTextBridge for TextBridgeAdapter<'_> {
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText> {
        self.texts.get(&node).cloned()
    }

    fn measure(
        &mut self,
        text: &str,
        font_size: f32,
        weight: u16,
        available: Option<f32>,
    ) -> (f32, f32) {
        // 跨平台确定性首选内嵌 Noto Sans(forma-text spec 注释);字号即布局单位 px。
        let spec = TextStyleSpec {
            font_size,
            weight,
            stack: FontStack::EmbeddedNotoSans,
            line_height_px: None,
        };
        let m = self.text.measure(text, &spec, available);
        (m.width, m.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 详设 §7-6:适配器度量经真 TextEngine,与直调 measure 同值。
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

        let (w, h) = adapter.measure("hello", 16.0, 400, None);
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
        assert_eq!((w, h), direct);
        assert!(w > 0.0 && h > 0.0);
    }
}
