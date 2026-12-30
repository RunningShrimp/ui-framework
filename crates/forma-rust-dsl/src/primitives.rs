//! E5 保留原语快捷件:[`Toggle`]、[`RichEditor`] 与 [`CollectionView`] 虚拟化。
//!
//! 展开式快捷件:每件 `to_element()` 后经 `impl From<T> for View` 展开为 `View::Element`,
//! 复用既有 `Element` / 键控差量(M5)基础设施。

use std::sync::Arc;

use crate::view::{Align, Direction, Element, Input, Text, View};
use forma_design::{ControlKind, ControlVisualState, VisualState};
use forma_kernel::{AxStates, ColorRole, Role};
use forma_runtime::CustomPaint;

/// 二态开关(`PrimitiveKind::SelectionControl` 的布尔形态):Switch 角色。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Toggle {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 开启态。
    pub checked: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Toggle {
    /// 新开关(标签 + 初始态)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            checked: false,
            disabled: false,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置开启态。
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 展开为「行容器 + 36×20 胶囊滑轨/圆滑块 + 标签」(Switch 角色)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let kind = ControlKind::Switch {
            checked: self.checked,
        };
        let state = ControlVisualState {
            visual: if self.disabled {
                VisualState::Disabled
            } else {
                VisualState::Rest
            },
            focused: false,
            error: false,
        };
        let paint = CustomPaint::Dynamic(Arc::new(move |rect, theme, resolved| {
            theme.paint_control_with_tokens(kind, state, rect, resolved)
        }));
        let track = Element::new(Role::Generic, "")
            .width(36.0)
            .height(20.0)
            .control_style(kind, state)
            .custom_paint(paint);
        Element::new(Role::Switch, self.label.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(track)
            .push(Text::new(self.label.clone()).color_role(if self.disabled {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            }))
    }
}

impl From<Toggle> for View {
    fn from(value: Toggle) -> Self {
        View::Element(value.to_element())
    }
}

/// 多行富文本输入(`PrimitiveKind::RichEditor`):TextInput 多行形态。
#[derive(Clone, Debug, PartialEq)]
pub struct RichEditor {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 当前文本。
    pub value: String,
    /// 视口高度(px,默认 96)。
    pub height: f32,
}

impl RichEditor {
    /// 默认视口高度。
    pub const DEFAULT_HEIGHT: f32 = 96.0;

    /// 新富文本输入(名字 + 初始文本)。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            value: value.into(),
            height: Self::DEFAULT_HEIGHT,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置视口高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.height = px;
        self
    }

    /// 展开为多行输入容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::new(Role::TextInput, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .padding(8.0)
            .height(self.height)
            .clip()
            .push(
                Text::new(self.value.clone())
                    .color(Input::TEXT)
                    .multiline(true),
            )
    }
}

impl From<RichEditor> for View {
    fn from(value: RichEditor) -> Self {
        View::Element(value.to_element())
    }
}

/// 可选键构建器补丁(快捷件共享;键为 `None` 时不设键)。
trait KeyOpt {
    /// 按可选值设置列表键。
    fn key_opt(self, key: Option<String>) -> Self;
}

impl KeyOpt for Element {
    fn key_opt(mut self, key: Option<String>) -> Self {
        if let Some(key) = key {
            self = self.key(key);
        }
        self
    }
}

/// 虚拟化列表(`PrimitiveKind::CollectionView`)。
///
/// 行由闭包按需生成;`to_element()` 只实例化滚动窗口内的行(行高 + 视口 +
/// overscan),窗外用上下 spacer 占位保持滚动几何(core-engine「强制虚拟化
/// 回收」)。滚动 = 改 `scroll_offset` 后重展开,键控差量(`row-{index}`)
/// 负责回收旧窗口节点。
pub struct CollectionView {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 总行数。
    pub total: usize,
    /// 视口高度(px)。
    pub viewport_height: f32,
    /// 行高(px)。
    pub row_height: f32,
    /// 滚动偏移(px;负值按 0 处理)。
    pub scroll_offset: f32,
    /// 视口外多渲染的行数(缓冲)。
    pub overscan: usize,
    /// 行构建闭包(下标 → 行视图)。
    pub row: Box<dyn Fn(usize) -> View>,
}

impl CollectionView {
    /// 默认视口高度。
    pub const DEFAULT_HEIGHT: f32 = 320.0;
    /// 默认行高。
    pub const DEFAULT_ROW_HEIGHT: f32 = 40.0;
    /// 默认视口外缓冲行数。
    pub const DEFAULT_OVERSCAN: usize = 2;

    /// 新虚拟化列表(名字 + 总行数 + 行闭包)。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        total: usize,
        row: impl Fn(usize) -> View + 'static,
    ) -> Self {
        Self {
            key: None,
            name: name.into(),
            total,
            viewport_height: Self::DEFAULT_HEIGHT,
            row_height: Self::DEFAULT_ROW_HEIGHT,
            scroll_offset: 0.0,
            overscan: Self::DEFAULT_OVERSCAN,
            row: Box::new(row),
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置视口高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.viewport_height = px;
        self
    }

    /// 设置行高。
    #[must_use]
    pub fn row_height(mut self, px: f32) -> Self {
        self.row_height = px;
        self
    }

    /// 设置滚动偏移。
    #[must_use]
    pub fn scroll_offset(mut self, px: f32) -> Self {
        self.scroll_offset = px;
        self
    }

    /// 设置视口外缓冲行数。
    #[must_use]
    pub fn overscan(mut self, rows: usize) -> Self {
        self.overscan = rows;
        self
    }

    /// 当前实例化窗口 `(首行, 末行)`(左闭右开,钳制到 `[0, total]`)。
    #[must_use]
    pub fn window(&self) -> (usize, usize) {
        if self.total == 0 || self.row_height <= 0.0 {
            return (0, 0);
        }
        let first = (self.scroll_offset.max(0.0) / self.row_height).floor() as usize;
        let first = first.min(self.total);
        let visible = (self.viewport_height / self.row_height).ceil() as usize;
        let end = (first + visible + self.overscan).min(self.total);
        (first, end)
    }

    /// 展开为「List 容器 + 窗口内键控行 + 稳定键上下 spacer」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (first, end) = self.window();
        let mut element = Element::new(Role::List, self.name.clone())
            .key_opt(self.key.clone())
            .direction(Direction::Column)
            .height(self.viewport_height)
            .scroll_offset(self.scroll_offset.max(0.0))
            .clip();
        if first > 0 {
            element = element.push(spacer(first as f32 * self.row_height).key("__spacer_top"));
        }
        for index in first..end {
            element = element.push(
                Element::new(Role::ListItem, format!("{} 行 {}", self.name, index + 1))
                    .key(format!("row-{index}"))
                    .height(self.row_height)
                    .no_shrink()
                    .push((self.row)(index)),
            );
        }
        if end < self.total {
            element = element
                .push(spacer((self.total - end) as f32 * self.row_height).key("__spacer_bottom"));
        }
        element
    }
}

/// 手写 Debug:行闭包不可打印,只输出窗口参数。
impl std::fmt::Debug for CollectionView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CollectionView")
            .field("name", &self.name)
            .field("total", &self.total)
            .field("viewport_height", &self.viewport_height)
            .field("row_height", &self.row_height)
            .field("scroll_offset", &self.scroll_offset)
            .field("overscan", &self.overscan)
            .field("window", &self.window())
            .finish()
    }
}

impl From<CollectionView> for View {
    fn from(value: CollectionView) -> Self {
        View::Element(value.to_element())
    }
}

/// 窗外占位 spacer(无语义纯容器,禁压缩防 flex 挤扁行高)。
fn spacer(height: f32) -> Element {
    Element::new(Role::Generic, "").height(height).no_shrink()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, update};
    use forma_kernel::NodeId;
    use forma_runtime::{FrameEngine, Size};

    fn engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        })
    }

    fn node_count(engine: &FrameEngine, node: NodeId) -> usize {
        let mut total = 1;
        if let Ok(children) = engine.tree().children(node) {
            for child in children {
                total += node_count(engine, child);
            }
        }
        total
    }

    fn make_list(offset: f32) -> View {
        collection(offset).into()
    }

    fn collection(offset: f32) -> CollectionView {
        CollectionView::new("长列表", 10_000, |index| {
            Text::new(format!("行 {index}")).into()
        })
        .height(320.0)
        .row_height(40.0)
        .scroll_offset(offset)
    }

    #[test]
    fn collection_view_windows_by_scroll() {
        assert_eq!(collection(0.0).window(), (0, 10));

        let element = collection(4000.0).to_element();
        assert_eq!(element.children.len(), 12);
        let View::Element(top_spacer) = &element.children[0] else {
            panic!("首子项应为顶部 spacer");
        };
        assert_eq!(top_spacer.height, Some(4000.0));
        let View::Element(first_row) = &element.children[1] else {
            panic!("第二子项应为窗口首行");
        };
        assert_eq!(first_row.key.as_deref(), Some("row-100"));
        assert_eq!(first_row.role, Role::ListItem);
    }

    #[test]
    fn collection_view_recycles_between_scrolls() {
        let mut engine = engine();
        let root = engine.create_node();
        let mut mounted = mount(&mut engine, Some(root), &make_list(0.0)).unwrap();
        let initial = node_count(&engine, root);
        update(&mut engine, &mut mounted, &make_list(4000.0)).unwrap();
        let scrolled = node_count(&engine, root);
        update(&mut engine, &mut mounted, &make_list(8000.0)).unwrap();
        let again = node_count(&engine, root);
        assert!(initial < 40, "虚拟化后节点数应有界: {initial}");
        assert_eq!(scrolled, again, "两次滚动后节点数应相等(回收)");
        assert!(scrolled < 40, "滚动窗口节点数应有界: {scrolled}");
    }

    /// `SPEC-02-AC2`:10,000 行 × 40dp 高 × 360×320 视口下,
    /// 在偏移 `0.0`、`20.0`(半行)、`396_000.0`(末尾)三处校验:
    /// 首末可见逻辑行 ID、每行精确高度 `40.0`、精确世界坐标 `y`、以及 spacer 与数据行绝不复用 `NodeId`。
    #[test]
    fn collection_view_10k_rows_geometry_exact() {
        use crate::{Mounted, sync_semantics};
        use forma_kernel::ReactiveGraph;
        use std::collections::BTreeMap;

        let mut engine = FrameEngine::new(Size {
            width: 360.0,
            height: 320.0,
        });
        let graph = ReactiveGraph::new();
        let make = |offset: f32| -> View {
            CollectionView::new("万行列表", 10_000, |index| {
                Text::new(format!("row-{index}")).into()
            })
            .height(320.0)
            .row_height(40.0)
            .scroll_offset(offset)
            .into()
        };

        let mut mounted = mount(&mut engine, None, &make(0.0)).unwrap();
        let mut seen_spacer_ids = std::collections::BTreeSet::new();
        let mut seen_row_ids = std::collections::BTreeSet::new();

        let check =
            |engine: &mut FrameEngine,
             mounted: &Mounted,
             offset: f32,
             expected_first_visible: usize,
             expected_last_visible: usize,
             seen_spacer_ids: &mut std::collections::BTreeSet<forma_kernel::NodeId>,
             seen_row_ids: &mut std::collections::BTreeSet<forma_kernel::NodeId>| {
                sync_semantics(engine, &mounted.semantics).unwrap();
                engine.tick(&graph, mounted.root).unwrap();
                assert!((engine.scroll_offset(mounted.root) - offset).abs() < 1e-4);

                let children = engine.tree().children(mounted.root).unwrap();
                let mut rows_by_idx = BTreeMap::new();
                for child in children {
                    let key = mounted.key_of_node(child).unwrap_or_default().to_owned();
                    if key == "__spacer_top" || key == "__spacer_bottom" {
                        assert!(
                            !seen_row_ids.contains(&child),
                            "spacer `{key}` must never reuse a data row NodeId"
                        );
                        seen_spacer_ids.insert(child);
                    } else {
                        assert!(
                            !seen_spacer_ids.contains(&child),
                            "data row `{key}` must never reuse a spacer NodeId"
                        );
                        seen_row_ids.insert(child);
                        let idx: usize = key
                            .strip_prefix("row-")
                            .expect("row key prefix")
                            .parse()
                            .expect("row index");
                        let world = engine.world_rect(child).expect("row world_rect");
                        assert!(
                            (world.height - 40.0).abs() < 0.01,
                            "row {idx} height must be exact 40.0 at offset {offset}, got {}",
                            world.height
                        );
                        let expected_y = idx as f32 * 40.0 - offset;
                        assert!(
                            (world.y - expected_y).abs() < 0.01,
                            "row {idx} world y at offset {offset}: expected {expected_y}, got {}",
                            world.y
                        );
                        rows_by_idx.insert(idx, world);
                    }
                }

                let visible: Vec<usize> = rows_by_idx
                    .iter()
                    .filter_map(|(&idx, r)| (r.y + r.height > 0.0 && r.y < 320.0).then_some(idx))
                    .collect();
                assert_eq!(
                    visible.first().copied(),
                    Some(expected_first_visible),
                    "first visible logical row mismatch at offset {offset}"
                );
                assert_eq!(
                    visible.last().copied(),
                    Some(expected_last_visible),
                    "last visible logical row mismatch at offset {offset}"
                );
            };

        // 偏移 0.0:可见行 0..=7,行 0 y=0.0, 行 7 y=280.0
        check(
            &mut engine,
            &mounted,
            0.0,
            0,
            7,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );

        // 偏移 20.0(半行):可见行 0..=8,行 0 y=-20.0, 行 8 y=300.0
        update(&mut engine, &mut mounted, &make(20.0)).unwrap();
        check(
            &mut engine,
            &mut mounted,
            20.0,
            0,
            8,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );

        // 偏移 396_000.0(近末尾):row-9900..=row-9907,行 9900 y=0.0, 行 9907 y=280.0
        update(&mut engine, &mut mounted, &make(396_000.0)).unwrap();
        check(
            &mut engine,
            &mut mounted,
            396_000.0,
            9900,
            9907,
            &mut seen_spacer_ids,
            &mut seen_row_ids,
        );
    }

    #[test]
    fn toggle_uses_switch_role_and_pill_track_shape() {
        let element = Toggle::new("深色模式").checked(true).to_element();
        assert_eq!(element.role, Role::Switch);
        assert_eq!(element.states, AxStates::CHECKED);
        let View::Element(track) = &element.children[0] else {
            panic!("首子项应为滑轨元素");
        };
        assert_eq!((track.width, track.height), (Some(36.0), Some(20.0)));
        assert!(matches!(
            track.control_kind,
            Some(ControlKind::Switch { checked: true })
        ));
    }

    #[test]
    fn rich_editor_mounts_multiline_true_across_mount_and_diff() {
        let graph = forma_kernel::ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 200.0,
        });
        let v1 = View::from(RichEditor::new("notes", "line1\nline2"));
        let mut mounted = crate::mount::mount(&mut engine, None, &v1).unwrap();
        let editor_node = mounted.root;
        let children = engine.tree().children(editor_node).unwrap();
        let text_leaf = children[0];
        let _ = engine.tick(&graph, mounted.root).unwrap();
        engine.set_focus(Some(editor_node)).unwrap();
        engine.set_text_caret(text_leaf, "line1\nline2".len());
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[forma_runtime::EngineInput {
                    event_type: forma_kernel::EventType::KeyDown,
                    source: forma_kernel::InputSource::Human,
                    at: forma_layout::Point { x: 0.0, y: 0.0 },
                    delta: 0.0,
                    key: Some(forma_kernel::Key::Enter),
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(
            engine.leaf_text(text_leaf).map(|l| l.content.as_str()),
            Some("line1\nline2\n"),
            "RichEditor must mount with multiline: true so Enter inserts newline"
        );
        let v2 = View::from(RichEditor::new("notes", "a\nb\nc"));
        crate::mount::update(&mut engine, &mut mounted, &v2).unwrap();
        let _ = engine.tick(&graph, mounted.root).unwrap();
        engine.set_text_caret(text_leaf, "a\nb\nc".len());
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[forma_runtime::EngineInput {
                    event_type: forma_kernel::EventType::KeyDown,
                    source: forma_kernel::InputSource::Human,
                    at: forma_layout::Point { x: 0.0, y: 0.0 },
                    delta: 0.0,
                    key: Some(forma_kernel::Key::Enter),
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(
            engine.leaf_text(text_leaf).map(|l| l.content.as_str()),
            Some("a\nb\nc\n"),
            "RichEditor must retain multiline: true after diff update"
        );
        let Element { children: ch, .. } = RichEditor::new("notes", "x\ny").to_element();
        let View::Text(t) = &ch[0] else {
            panic!("expected Text child");
        };
        assert!(
            t.multiline,
            "RichEditor text child must set multiline: true"
        );
    }
}
