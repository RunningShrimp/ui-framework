//! 数据展示控件(`SPEC-V2-03-AC8`): `VirtualList` 持久化虚拟化内核、
//! `TreeNode`、`TreeView`(`Role::Tree`)、`DataTable`(`Role::Grid`)。

use std::collections::BTreeSet;

use forma_design::{IconId, VirtualAnchor, VirtualWindow};
use forma_kernel::{AxStates, ColorRole, NodeId, Role};
use forma_runtime::FrameEngine;

use crate::view::{Align, Direction, Element, Justify, LocalStateSpec, Text, View};
use crate::widgets::display::Divider;
use crate::widgets::{Icon, VIRTUAL_WINDOW_STATE_KEY};

/// 持久化虚拟列表内核(`DataTable` 与 `LogViewer` 共用):
/// 状态存储于 `FrameEngine::state_store_mut()`,卸载时自动逐出。
pub(crate) struct VirtualList;

impl VirtualList {
    /// 构造挂载时自动初始化/同步 `VirtualWindowState` 的 [`LocalStateSpec`]。
    pub(crate) fn local_state_spec(
        item_count: usize,
        row_height: f32,
        viewport_height: f32,
        anchor: VirtualAnchor,
        overscan: usize,
    ) -> LocalStateSpec {
        LocalStateSpec::VirtualList {
            item_count,
            row_height,
            viewport_height,
            anchor,
            overscan,
        }
    }

    /// 按 [`VirtualWindow`] 裁剪行区间并返回 `(start, end, top_spacer, bottom_spacer)`。
    pub(crate) fn clamp_window(len: usize, win: Option<VirtualWindow>) -> (usize, usize, f32, f32) {
        match win {
            Some(w) => (
                w.start.min(len),
                w.end.min(len),
                w.top_spacer.max(0.0),
                w.bottom_spacer.max(0.0),
            ),
            None => (0, len, 0.0, 0.0),
        }
    }

    /// 向容器插入顶部或底部占位节点(仅高度 `> 0` 时插入,或 `always = true` 显式保留)。
    pub(crate) fn push_spacer(
        el: Element,
        key: &str,
        name: &str,
        height: f32,
        always: bool,
    ) -> Element {
        if always || height > 0.0 {
            el.push(
                Element::new(Role::Generic, name)
                    .key(key)
                    .height(height.max(0.0)),
            )
        } else {
            el
        }
    }

    /// 将持久化虚拟列表滚动到底部并恢复贴底粘滞(`BottomSticky`)。
    pub(crate) fn scroll_to_bottom(engine: &mut FrameEngine, node: NodeId) -> bool {
        if let Some(st) = engine
            .state_store_mut()
            .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)
        {
            st.scroll_to_bottom();
            true
        } else {
            false
        }
    }

    /// 按增量调整持久化虚拟列表滚动偏移(dp)。
    pub(crate) fn scroll_by(engine: &mut FrameEngine, node: NodeId, dy: f32) -> Option<f32> {
        let st = engine
            .state_store_mut()
            .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
        st.set_scroll_offset(st.scroll_offset() + dy);
        Some(st.scroll_offset())
    }

    /// 更新持久化虚拟列表总行数(`BottomSticky` 且贴底时自动滚动至新底部)。
    pub(crate) fn set_item_count(
        engine: &mut FrameEngine,
        node: NodeId,
        count: usize,
    ) -> Option<bool> {
        let st = engine
            .state_store_mut()
            .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
        st.set_item_count(count);
        Some(st.is_stuck_to_bottom())
    }
}

/// 树视图节点。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode {
    /// 节点稳定 ID。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 子节点。
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    /// 构造树节点。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            children: Vec::new(),
        }
    }
    /// 追加子节点。
    #[must_use]
    pub fn push(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }
}

/// 层级树视图(`Role::Tree`:支持展开/折叠与选中高亮,使用 `IconId::ChevronDown`/`ChevronRight`)。
#[derive(Clone, Debug)]
pub struct TreeView {
    /// 无障碍名。
    pub name: String,
    /// 根节点列表。
    pub roots: Vec<TreeNode>,
    /// 已展开节点 ID 集合。
    pub expanded: BTreeSet<String>,
    /// 当前选中节点 ID。
    pub selected: Option<String>,
    /// 节点选中行动前缀(`"{prefix}:{node_id}"`)。
    pub select_action_prefix: Option<String>,
    /// 节点展开/折叠指示器行动前缀(`"{prefix}:{node_id}"`)。
    pub toggle_action_prefix: Option<String>,
}

impl TreeView {
    /// 新树视图。
    #[must_use]
    pub fn new(name: impl Into<String>, roots: Vec<TreeNode>) -> Self {
        Self {
            name: name.into(),
            roots,
            expanded: BTreeSet::new(),
            selected: None,
            select_action_prefix: None,
            toggle_action_prefix: None,
        }
    }
    /// 设置节点选中行动前缀。
    #[must_use]
    pub fn select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.select_action_prefix = Some(prefix.into());
        self
    }
    /// 设置展开/折叠指示器行动前缀。
    #[must_use]
    pub fn toggle_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.toggle_action_prefix = Some(prefix.into());
        self
    }
    /// 展开/折叠节点。
    pub fn toggle_expanded(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
    }
    /// 展开为扁平缩进的 `Role::Tree` 元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut list = Element::new(Role::Tree, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0);
        for node in &self.roots {
            self.emit_node(&mut list, node, 0);
        }
        list
    }
    fn emit_node(&self, list: &mut Element, node: &TreeNode, depth: usize) {
        let is_expanded = self.expanded.contains(&node.id);
        let is_selected = self.selected.as_deref() == Some(node.id.as_str());
        let has_children = !node.children.is_empty();
        let mut states = AxStates::default();
        if is_selected {
            states = states.union(AxStates::SELECTED);
        }
        if is_expanded {
            states = states.union(AxStates::EXPANDED);
        }
        let label_color = if is_selected {
            ColorRole::Accent
        } else {
            ColorRole::Text
        };
        let mut row = Element::new(Role::ListItem, node.label.clone())
            .key(format!("tree-{}", node.id))
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(4.0)
            .padding(4.0)
            .states(states);
        if depth > 0 {
            row = row.push(
                Element::new(Role::Generic, "")
                    .width(depth as f32 * 14.0)
                    .height(1.0),
            );
        }
        let indicator: View = if has_children {
            Icon::new(if is_expanded {
                IconId::ChevronDown
            } else {
                IconId::ChevronRight
            })
            .size(12.0)
            .color_role(ColorRole::TextMuted)
            .into()
        } else {
            Element::new(Role::Generic, "")
                .width(12.0)
                .height(12.0)
                .into()
        };
        if let Some(ref toggle_prefix) = self.toggle_action_prefix
            && has_children
        {
            let toggle_btn = Element::new(Role::Button, format!("Toggle {}", node.label))
                .align(Align::Center)
                .justify(Justify::Center)
                .action(format!("{toggle_prefix}:{}", node.id))
                .push(indicator);
            let mut label_el = Element::row(0.0)
                .align(Align::Center)
                .flex_grow(1.0)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                label_el = label_el.action(format!("{select_prefix}:{}", node.id));
            }
            row = row.push(toggle_btn).push(label_el);
        } else {
            row = row
                .push(indicator)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                row = row.action(format!("{select_prefix}:{}", node.id));
            }
        }
        if is_selected {
            row = row.fill_role(ColorRole::Background);
        }
        list.children.push(row.into());
        if is_expanded {
            for child in &node.children {
                self.emit_node(list, child, depth + 1);
            }
        }
    }
}

/// 数据表格(`Role::Grid`: 可排序表头、斑马纹、虚拟化窗口、多选列与固定表头样式)。
#[derive(Clone, Debug)]
pub struct DataTable {
    /// 无障碍名。
    pub name: String,
    /// 列标题。
    pub columns: Vec<String>,
    /// 行数据。
    pub rows: Vec<Vec<String>>,
    /// 排序列及方向 `(col_index, ascending)`。
    pub sort_col: Option<(usize, bool)>,
    /// 是否紧凑模式。
    pub compact: bool,
    /// 表头排序行动前缀(`"{prefix}:{col}"`)。
    pub sort_action_prefix: Option<String>,
    /// 行点击行动前缀(`"{prefix}:{row}"`)。
    pub row_action_prefix: Option<String>,
    /// 可选虚拟化窗口(仅渲染 `start..end` 行并插入上下占位块)。
    pub virtual_window: Option<VirtualWindow>,
    /// 可选已选中行下标集合(启用复选框列及 `AxStates::MULTISELECTABLE`)。
    pub selected_rows: Option<BTreeSet<usize>>,
    /// 行复选框点击行动前缀(`"{prefix}:{row}"`)。
    pub row_select_action_prefix: Option<String>,
    /// 是否启用固定表头视觉分隔。
    pub sticky_header: bool,
}

impl DataTable {
    /// 新建数据表格。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        columns: impl IntoIterator<Item = impl Into<String>>,
        rows: Vec<Vec<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            columns: columns.into_iter().map(Into::into).collect(),
            rows,
            sort_col: None,
            compact: false,
            sort_action_prefix: None,
            row_action_prefix: None,
            virtual_window: None,
            selected_rows: None,
            row_select_action_prefix: None,
            sticky_header: false,
        }
    }
    /// 设置当前排序列及是否升序。
    #[must_use]
    pub fn sort_col(mut self, sort: Option<(usize, bool)>) -> Self {
        self.sort_col = sort;
        self
    }
    /// 切换紧凑行高模式。
    #[must_use]
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }
    /// 设置表头排序行动前缀。
    #[must_use]
    pub fn sort_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.sort_action_prefix = Some(prefix.into());
        self
    }
    /// 设置行点击行动前缀。
    #[must_use]
    pub fn row_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_action_prefix = Some(prefix.into());
        self
    }
    /// 启用行虚拟化窗口。
    #[must_use]
    pub fn virtual_window(mut self, window: &VirtualWindow) -> Self {
        self.virtual_window = Some(*window);
        self
    }
    /// 启用行多选复选框列并设置已选行集合。
    #[must_use]
    pub fn selectable(mut self, selected_rows: &BTreeSet<usize>) -> Self {
        self.selected_rows = Some(selected_rows.clone());
        self
    }
    /// 设置行复选框点击行动前缀。
    #[must_use]
    pub fn row_select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_select_action_prefix = Some(prefix.into());
        self
    }
    /// 切换固定表头视觉分隔样式。
    #[must_use]
    pub fn sticky_header(mut self, sticky: bool) -> Self {
        self.sticky_header = sticky;
        self
    }
    /// 展开为 `Role::Grid` 表格容器(`IconId::Check` 复选标记,实时主题响应)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (row_h, cell_py) = if self.compact {
            (28.0, 4.0)
        } else {
            (36.0, 8.0)
        };
        let selectable = self.selected_rows.is_some();
        let mut table = Element::new(Role::Grid, self.name.clone())
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background)
            .states(if selectable {
                AxStates::MULTISELECTABLE
            } else {
                AxStates::default()
            })
            .clip();
        let viewport_h = self
            .virtual_window
            .map_or((self.rows.len() as f32) * row_h, |w| {
                (w.total_height - w.top_spacer - w.bottom_spacer).max(row_h)
            });
        table.local_state = Some(VirtualList::local_state_spec(
            self.rows.len(),
            row_h,
            viewport_h,
            VirtualAnchor::Top,
            1,
        ));
        let mut header = Element::row(0.0)
            .height(row_h)
            .align(Align::Center)
            .fill_role(if self.sticky_header {
                ColorRole::Elevated
            } else {
                ColorRole::Surface
            });
        if selectable {
            header = header.push(
                Element::new(Role::Generic, "Selection column")
                    .width(32.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .push(
                        Element::new(Role::Generic, "")
                            .width(12.0)
                            .height(12.0)
                            .radii([3.0; 4])
                            .border_role(1.0, ColorRole::Border),
                    ),
            );
        }
        for (col_idx, col_name) in self.columns.iter().enumerate() {
            let ind = match self.sort_col {
                Some((i, true)) if i == col_idx => " ↑",
                Some((i, false)) if i == col_idx => " ↓",
                _ => "",
            };
            let mut h_cell = Element::new(Role::Button, format!("Sort {col_name}"))
                .key(format!("col-{col_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .width(0.0)
                .min_width(0.0)
                .flex_grow(1.0)
                .padding_xy(10.0, cell_py)
                .push(Text::caption(format!("{col_name}{ind}")).color_role(ColorRole::Text));
            if let Some(ref prefix) = self.sort_action_prefix {
                h_cell = h_cell.action(format!("{prefix}:{col_idx}"));
            }
            header = header.push(h_cell);
        }
        table = table.push(header).push(if self.sticky_header {
            Element::new(Role::Generic, "StickyHeaderDivider")
                .height(2.0)
                .fill_role(ColorRole::Border)
        } else {
            Divider::horizontal().to_element()
        });
        let (start, end, top_spacer, bottom_spacer) =
            VirtualList::clamp_window(self.rows.len(), self.virtual_window);
        table = VirtualList::push_spacer(table, "top-spacer", "TopSpacer", top_spacer, false);
        for row_idx in start..end {
            let Some(cells) = self.rows.get(row_idx) else {
                continue;
            };
            let is_sel = self
                .selected_rows
                .as_ref()
                .is_some_and(|set| set.contains(&row_idx));
            let joined = cells.join(" ");
            let row_name = if joined.is_empty() {
                format!("{} row {}", self.name, row_idx + 1)
            } else {
                joined
            };
            let mut row = Element::new(Role::ListItem, row_name)
                .key(format!("row-{row_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .height(row_h)
                .fill_role(if is_sel {
                    ColorRole::Info
                } else if row_idx % 2 == 1 {
                    ColorRole::Surface
                } else {
                    ColorRole::Background
                })
                .states(if is_sel {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                });
            if selectable {
                let mut cb_box = Element::new(Role::Generic, "")
                    .width(14.0)
                    .height(14.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([3.0; 4])
                    .border_role(
                        1.0,
                        if is_sel {
                            ColorRole::Accent
                        } else {
                            ColorRole::Border
                        },
                    )
                    .fill_role(if is_sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Background
                    });
                if is_sel {
                    cb_box = cb_box.push(
                        Icon::new(IconId::Check)
                            .size(11.0)
                            .color_role(ColorRole::OnAccent),
                    );
                }
                let mut cb = Element::new(Role::Checkbox, format!("Select row {}", row_idx + 1))
                    .width(32.0)
                    .height(row_h)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .states(if is_sel {
                        AxStates::CHECKED
                    } else {
                        AxStates::default()
                    })
                    .push(cb_box);
                if let Some(ref prefix) = self.row_select_action_prefix {
                    cb = cb.action(format!("{prefix}:{row_idx}"));
                }
                row = row.push(cb);
            }
            if let Some(ref prefix) = self.row_action_prefix {
                row = row.action(format!("{prefix}:{row_idx}"));
            }
            let fg = if is_sel {
                ColorRole::OnAccent
            } else {
                ColorRole::Text
            };
            for cell_text in cells {
                row = row.push(
                    Element::row(0.0)
                        .align(Align::Center)
                        .width(0.0)
                        .min_width(0.0)
                        .flex_grow(1.0)
                        .padding_xy(10.0, cell_py)
                        .push(Text::caption(cell_text.clone()).color_role(fg)),
                );
            }
            table = table.push(row);
        }
        VirtualList::push_spacer(table, "bottom-spacer", "BottomSpacer", bottom_spacer, false)
    }
}

impl_view_from!(TreeView, DataTable);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;

    #[test]
    fn datatable_virtual_window_and_multiselect_emit_bounded_rows_and_ax() {
        let rows: Vec<Vec<String>> = (0..1000)
            .map(|i| vec![format!("Row {i}"), format!("{}ms", i % 99)])
            .collect();
        let mut state =
            forma_design::VirtualWindowState::new(rows.len(), 28.0, 140.0).with_overscan(1);
        state.set_scroll_offset(560.0);
        let win = state.window();
        let mut selected = BTreeSet::new();
        selected.insert(win.start + 1);
        let view: View = DataTable::new("Metrics", ["Name", "Latency"], rows)
            .compact(true)
            .sticky_header(true)
            .virtual_window(&win)
            .selectable(&selected)
            .row_select_action_prefix("sel")
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            mounted
                .semantics
                .iter()
                .find(|s| s.role == Role::Grid)
                .unwrap()
                .states
                .intersects(AxStates::MULTISELECTABLE)
        );
        let rendered = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::ListItem)
            .count();
        assert_eq!(rendered, win.end - win.start);
        assert!(rendered < 20);
        assert_eq!(
            mounted
                .semantics
                .iter()
                .filter(|s| s.role == Role::Checkbox && s.states.intersects(AxStates::CHECKED))
                .count(),
            1
        );
        assert!(
            mounted
                .actions
                .iter()
                .any(|a| a.name == format!("sel:{}", win.start + 1))
        );
        let grid_node = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Grid)
            .unwrap()
            .node;
        assert!(
            engine
                .state_store()
                .get(grid_node, &VIRTUAL_WINDOW_STATE_KEY)
                .is_some()
        );
    }
}
