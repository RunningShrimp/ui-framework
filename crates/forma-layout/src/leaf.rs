//! 叶子文本测量桥([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md) L318)。
//!
//! 红线 2:layout 与 text 彼此禁依赖。协同点是**调度层 Trait 注入**——
//! 调度层同时持有 `forma-layout` 与 `forma-text`,实现本桥并把
//! `&mut dyn LeafTextBridge` 交给 [`crate::run_layout_with_text`];
//! 本 crate 对桥的实现一无所知,只消费 (宽, 高) 数值。

use alloc::string::String;
use alloc::vec::Vec;
use forma_kernel::NodeId;

/// 叶子文本水平对齐镜像类型(保持 `forma-layout` 零兄弟依赖与 `no_std + alloc`, `ADR-018`)。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum LeafTextAlign {
    /// 逻辑起始对齐。
    #[default]
    Start,
    /// 居中对齐。
    Center,
    /// 逻辑末尾对齐。
    End,
    /// 两端对齐。
    Justify,
}

/// 叶子文本溢出策略镜像类型。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum LeafTextOverflow {
    /// 直接裁剪超出范围的文本。
    #[default]
    Clip,
    /// 溢出时在字素簇边界截断并附加省略号 `'…'`。
    Ellipsis,
}

/// 叶子字体族镜像类型。
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum LeafFontFamily {
    /// 强制内嵌 Noto Sans(跨平台确定度量首选)。
    #[default]
    EmbeddedNotoSans,
    /// 平台默认 UI 字体。
    SystemUi,
    /// 无衬线比例字体栈。
    SansSerif,
    /// 衬线字体栈。
    Serif,
    /// 等宽字体栈。
    Monospace,
    /// 显式具名字体族。
    Named(String),
}

/// 叶子文本的段落基础书写方向(L1 DAG 安全镜像,对应 `forma_text::TextDirection`)。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum LeafTextDirection {
    /// 由首个强方向字符自动推断(默认)。
    #[default]
    Auto,
    /// 强制从左到右。
    Ltr,
    /// 强制从右到左。
    Rtl,
}

/// 叶子文本载荷。
///
/// 全 owned:同帧多次问询同一叶子的派生尺寸时,借用桥内缓冲会与
/// `measure` 的 `&mut self` 冲突;拷贝一份进测量闭包,桥可自由复用。
#[derive(Clone, Debug)]
pub struct LeafText {
    /// 文本内容。
    pub content: String,
    /// 字号(px)。
    pub font_size: f32,
    /// 字重(100–900)。
    pub weight: u16,
    /// 行高(px);`None` 用字体度量默认。DLP 行高百分比折算后经此进入文本层。
    pub line_height_px: Option<f32>,
    /// 富文本 span 覆盖(字节范围 + 字重/字号);空 = 单一基础样式(文本 M4)。
    pub spans: Vec<LeafSpan>,
    /// 多行编辑(文本 M8.4:P0 Enter 插入硬换行;单行输入仍触发激活)。
    pub multiline: bool,
    /// 段落水平对齐。
    pub align: LeafTextAlign,
    /// 溢出截断策略。
    pub overflow: LeafTextOverflow,
    /// 最大行数;`None` 不限行。
    pub max_lines: Option<usize>,
    /// 是否斜体。
    pub italic: bool,
    /// 字体族选择。
    pub font_family: LeafFontFamily,
    /// 显示设备像素比(默认 `1.0`,测量桥会将返回尺寸除回逻辑 dp)。
    pub scale_factor: f32,
    /// 段落基础书写方向(`SPEC-V4-05-R1`)。
    pub direction: LeafTextDirection,
    /// 可选 BCP 47 塑形语言标签(`SPEC-V4-05-R1`)。
    pub locale: Option<String>,
}

/// 叶子文本的样式覆盖 span(字节偏移,闭开区间)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeafSpan {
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

impl LeafSpan {
    /// 构造仅覆盖字重与字号的普通富文本 span。
    #[must_use]
    pub const fn plain(start: u32, end: u32, weight: u16, size: f32) -> Self {
        Self {
            start,
            end,
            weight,
            size,
            color: None,
            italic: false,
            underline: false,
            background: None,
        }
    }

    /// 构造完整样式覆盖 span(前景色/斜体/下划线/背景高亮)。
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn styled(
        start: u32,
        end: u32,
        weight: u16,
        size: f32,
        color: Option<[u8; 4]>,
        italic: bool,
        underline: bool,
        background: Option<[u8; 4]>,
    ) -> Self {
        Self {
            start,
            end,
            weight,
            size,
            color,
            italic,
            underline,
            background,
        }
    }
}

/// 调度层注入的叶子文本桥:内容查询 + 测量,两步分离。
pub trait LeafTextBridge {
    /// 返回叶子的文本载荷;`None` = 非文本叶子,维持样式驱动尺寸(L-M1 路径)。
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText>;

    /// 测量文本;`available = Some(w)` 为折行约束,`None` 为自然测量。
    /// 返回 (宽, 高)。
    fn measure(&mut self, leaf: &LeafText, available: Option<f32>) -> (f32, f32);

    /// 最小内容宽度测量(§4.4 两遍测量):返回最窄可断行宽与其折行高度。
    ///
    /// 默认退化为自然测量;真实适配器(forma-runtime)按断行点精确实现,
    /// 让文本在紧凑的 row/flex 布局中可以被压缩并按最终宽度重新折行。
    fn measure_min_content(&mut self, leaf: &LeafText) -> (f32, f32) {
        self.measure(leaf, None)
    }

    /// 首行基线偏移(距内容区顶边 px);`None` 时沿用默认基线。
    fn measure_baseline(&mut self, _leaf: &LeafText, _available: Option<f32>) -> Option<f32> {
        None
    }
}

/// 行为化测试桩:文本表驱动,固定度量(每字符 0.5×字号行宽,行高 1.4×)。
#[cfg(test)]
pub(crate) struct MockBridge {
    texts: alloc::collections::BTreeMap<NodeId, String>,
    calls: usize,
}

#[cfg(test)]
impl MockBridge {
    pub(crate) fn new(texts: alloc::collections::BTreeMap<NodeId, String>) -> Self {
        Self { texts, calls: 0 }
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls
    }
}

#[cfg(test)]
impl LeafTextBridge for MockBridge {
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText> {
        self.texts.get(&node).map(|content| LeafText {
            spans: Vec::new(),
            content: content.clone(),
            font_size: 16.0,
            weight: 400,
            line_height_px: None,
            multiline: false,
            align: LeafTextAlign::Start,
            overflow: LeafTextOverflow::Clip,
            max_lines: None,
            italic: false,
            font_family: LeafFontFamily::EmbeddedNotoSans,
            scale_factor: 1.0,
            direction: LeafTextDirection::Auto,
            locale: None,
        })
    }

    fn measure(&mut self, leaf: &LeafText, available: Option<f32>) -> (f32, f32) {
        self.calls += 1;
        let chars = leaf.content.chars().count() as f32;
        let font_size = leaf.font_size;
        let line_w = chars * font_size * 0.5;
        match available {
            Some(w) if line_w > w => {
                let lines = (line_w / w).ceil();
                (w, lines * font_size * 1.4)
            }
            _ => (line_w, font_size * 1.4),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use alloc::borrow::ToOwned;

    #[test]
    fn bridge_round_trips_text_and_measurement() {
        let mut bridge = MockBridge::new(
            core::iter::once((
                NodeId {
                    index: 1,
                    generation: 0,
                },
                "hello".into(),
            ))
            .collect(),
        );
        let q = bridge
            .leaf_text(NodeId {
                index: 1,
                generation: 0,
            })
            .unwrap();
        assert_eq!(q.content, "hello");
        let (w, h) = bridge.measure(&q, None);
        assert!((w - 40.0).abs() < 0.01, "5 字符×16×0.5 = 40");
        assert!((h - 22.4).abs() < 0.01);
    }

    #[test]
    fn bridge_wraps_under_constraint() {
        let mut bridge = MockBridge::new(alloc::collections::BTreeMap::new());
        let leaf = LeafText {
            content: "hello world".to_owned(),
            font_size: 16.0,
            weight: 400,
            line_height_px: None,
            spans: Vec::new(),
            multiline: false,
            align: LeafTextAlign::Start,
            overflow: LeafTextOverflow::Clip,
            max_lines: None,
            italic: false,
            font_family: LeafFontFamily::EmbeddedNotoSans,
            scale_factor: 1.0,
            direction: LeafTextDirection::Auto,
            locale: None,
        };
        let (w, h) = bridge.measure(&leaf, Some(40.0));
        assert!(w <= 40.0 + 0.01);
        assert!(h > 16.0 * 1.4, "折行后高 > 单行");
        assert_eq!(bridge.calls(), 1);
    }
}
