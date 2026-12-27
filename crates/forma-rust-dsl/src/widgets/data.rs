//! 数据展示控件:`TreeNode`、`TreeView`(ADR-021 `Role::Tree`)、`DataTable`(ADR-021 `Role::Grid`)。

use std::collections::BTreeSet;

use forma_design::VirtualWindow;
use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{AxStates, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::checkmark_item;
use crate::widgets::display::Divider;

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

/// 层级树视图(`Role::Tree`:支持展开/折叠与选中高亮)。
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

    /// 设置节点选中行动前缀(发射 `"{prefix}:{node_id}"`)。
    #[must_use]
    pub fn select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.select_action_prefix = Some(prefix.into());
        self
    }

    /// 设置展开/折叠指示器行动前缀(发射 `"{prefix}:{node_id}"`)。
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
        let chevron = if !has_children {
            "  "
        } else if is_expanded {
            "v "
        } else {
            "> "
        };
        let indent = "  ".repeat(depth);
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
            .padding(4.0)
            .states(states);
        if let Some(ref toggle_prefix) = self.toggle_action_prefix
            && has_children
        {
            let toggle_btn = Element::new(Role::Button, format!("Toggle {}", node.label))
                .align(Align::Center)
                .justify(Justify::Center)
                .action(format!("{toggle_prefix}:{}", node.id))
                .push(Text::new(format!("{indent}{chevron}")).color_role(ColorRole::TextMuted));
            let mut label_el = Element::row(0.0)
                .align(Align::Center)
                .flex_grow(1.0)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                label_el = label_el.action(format!("{select_prefix}:{}", node.id));
            }
            row = row.push(toggle_btn).push(label_el);
        } else {
            row = row.push(
                Text::new(format!("{indent}{chevron}{}", node.label)).color_role(label_color),
            );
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

impl From<TreeView> for View {
    fn from(value: TreeView) -> Self {
        View::Element(value.to_element())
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

    /// 设置表头排序行动前缀(各列表头发射 `"{prefix}:{col}"`)。
    #[must_use]
    pub fn sort_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.sort_action_prefix = Some(prefix.into());
        self
    }

    /// 设置行点击行动前缀(各行发射 `"{prefix}:{row}"`)。
    #[must_use]
    pub fn row_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_action_prefix = Some(prefix.into());
        self
    }

    /// 启用行虚拟化窗口(仅渲染 `window.start..window.end` 切片与占位高度)。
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

    /// 设置行复选框点击行动前缀(`"{prefix}:{row}"`)。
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

    /// 展开为 `Role::Grid` 表格容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let row_h = if self.compact { 28.0 } else { 36.0 };
        let cell_py = if self.compact { 4.0 } else { 8.0 };
        let selectable = self.selected_rows.is_some();
        let mut table = Element::new(Role::Grid, self.name.clone())
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .states(if selectable {
                AxStates::MULTISELECTABLE
            } else {
                AxStates::default()
            })
            .clip();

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
                            .border(Stroke {
                                width: 1.0,
                                color: tokens.colors.border,
                            }),
                    ),
            );
        }
        for (col_idx, col_name) in self.columns.iter().enumerate() {
            let indicator = match self.sort_col {
                Some((idx, true)) if idx == col_idx => " ↑",
                Some((idx, false)) if idx == col_idx => " ↓",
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
                .push(Text::caption(format!("{col_name}{indicator}")).color_role(ColorRole::Text));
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

        let (start, end, top_spacer, bottom_spacer) = match self.virtual_window {
            Some(win) => (
                win.start.min(self.rows.len()),
                win.end.min(self.rows.len()),
                win.top_spacer.max(0.0),
                win.bottom_spacer.max(0.0),
            ),
            None => (0, self.rows.len(), 0.0, 0.0),
        };
        if top_spacer > 0.0 {
            table = table.push(
                Element::new(Role::Generic, "TopSpacer")
                    .key("top-spacer")
                    .height(top_spacer),
            );
        }
        for row_idx in start..end {
            let Some(cells) = self.rows.get(row_idx) else {
                continue;
            };
            let is_selected = self
                .selected_rows
                .as_ref()
                .is_some_and(|set| set.contains(&row_idx));
            let row_label = cells.join(" ");
            let row_name = if row_label.is_empty() {
                format!("{} row {}", self.name, row_idx + 1)
            } else {
                row_label
            };
            let mut row = Element::new(Role::ListItem, row_name)
                .key(format!("row-{row_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .height(row_h)
                .fill_role(if is_selected {
                    ColorRole::Info
                } else if row_idx % 2 == 1 {
                    ColorRole::Surface
                } else {
                    ColorRole::Background
                })
                .states(if is_selected {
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
                    .border(Stroke {
                        width: 1.0,
                        color: if is_selected {
                            tokens.colors.accent
                        } else {
                            tokens.colors.border
                        },
                    })
                    .fill_role(if is_selected {
                        ColorRole::Accent
                    } else {
                        ColorRole::Background
                    });
                if is_selected {
                    let on_accent = tokens_to_resolved(&tokens).get(ColorRole::OnAccent);
                    cb_box = cb_box.push(
                        Element::new(Role::Generic, "")
                            .width(12.0)
                            .height(12.0)
                            .custom_paint(vec![checkmark_item(12.0, on_accent)]),
                    );
                }
                let mut cb = Element::new(Role::Checkbox, format!("Select row {}", row_idx + 1))
                    .width(32.0)
                    .height(row_h)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .states(if is_selected {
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
            let text_role = if is_selected {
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
                        .push(Text::caption(cell_text.clone()).color_role(text_role)),
                );
            }
            table = table.push(row);
        }
        if bottom_spacer > 0.0 {
            table = table.push(
                Element::new(Role::Generic, "BottomSpacer")
                    .key("bottom-spacer")
                    .height(bottom_spacer),
            );
        }
        table
    }
}

impl From<DataTable> for View {
    fn from(value: DataTable) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_design::VirtualWindowState;
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn datatable_virtual_window_and_multiselect_emit_bounded_rows_and_ax() {
        let rows: Vec<Vec<String>> = (0..1000)
            .map(|i| vec![format!("Row {i}"), format!("{}ms", i % 99)])
            .collect();
        let vw = VirtualWindowState::new(rows.len(), 28.0, 140.0).with_overscan(1);
        let mut state = vw;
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
        let grid = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Grid)
            .unwrap();
        assert!(grid.states.intersects(AxStates::MULTISELECTABLE));
        let rendered_rows = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::ListItem)
            .count();
        assert_eq!(rendered_rows, win.end - win.start);
        assert!(rendered_rows < 20);
        let checked_boxes = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::Checkbox && s.states.intersects(AxStates::CHECKED))
            .count();
        assert_eq!(checked_boxes, 1);
        assert!(
            mounted
                .actions
                .iter()
                .any(|a| a.name == format!("sel:{}", win.start + 1))
        );
    }
}
