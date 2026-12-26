//! 工作台视图装配与呈现层视图模型(SPEC-01-R4.1/R4.2)。
//!
//! UI 选择态(`selected: BTreeSet<u32>`)归 [`WorkbenchViewModel`] 持有,
//! 不再污染领域 `Store`;工具栏动作风险等级统一读取 [`RiskPolicy::tier_of`]。

use std::collections::BTreeSet;

use forma_kernel::{AxStates, Role};
use forma_rust_dsl::prelude::*;

use crate::actions::RiskPolicy;

/// 虚拟列表总行数(F1:10k 行变更单)。
pub const LIST_TOTAL: usize = 10_000;

/// 审计视图行(由 `forma_ax::AuditRecord` 投影,见 `Workbench::audit_rows`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditRow {
    /// 审计序号(视图行 key)。
    pub seq: u64,
    /// 虚拟时钟刻度。
    pub tick_ns: u64,
    /// 工具名。
    pub tool: String,
    /// 裁决(Debug 变体名:Allowed/Blocked/Approved)。
    pub verdict: String,
}

/// 呈现层视图模型:持有 UI 选择集、列表滚动偏移与审计投影行。
#[derive(Clone, Debug, Default)]
pub struct WorkbenchViewModel {
    /// 标题。
    pub heading: String,
    /// 状态栏文本(审批盾待决数等)。
    pub status: String,
    /// UI 选中集(升序;严格归呈现层,与领域 `Store` 解耦)。
    selected: BTreeSet<u32>,
    /// 审计行(1:1 对应治理审计记录)。
    pub audit_rows: Vec<AuditRow>,
    /// 列表滚动偏移(px)。
    pub list_scroll_px: f32,
}

impl WorkbenchViewModel {
    /// 创建默认视图模型。
    #[must_use]
    pub fn new(heading: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            heading: heading.into(),
            status: status.into(),
            selected: BTreeSet::new(),
            audit_rows: Vec::new(),
            list_scroll_px: 0.0,
        }
    }

    /// 选中集只读引用(升序)。
    #[must_use]
    pub fn selected(&self) -> &BTreeSet<u32> {
        &self.selected
    }

    /// 切换选择:返回 `true` 表示新增选中,`false` 表示取消选中。
    pub fn toggle_select(&mut self, id: u32) -> bool {
        if self.selected.insert(id) {
            true
        } else {
            self.selected.remove(&id);
            false
        }
    }

    /// 清空当前 UI 选中集。
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }
}

/// 装配工作台根视图。
#[must_use]
pub fn build_workbench(model: &WorkbenchViewModel) -> View {
    Element::column(12.0)
        .padding(16.0)
        .push(Text::title(&model.heading))
        .push(Text::new(&model.status))
        .push(toolbar())
        .push(order_list_at(model.selected(), model.list_scroll_px))
        .push(audit_view(&model.audit_rows))
        .into()
}

fn action_button(label: &str, action: &str, tool: &str, description: &str) -> Button {
    let button = Button::new(label).action(action);
    match RiskPolicy::tier_of(tool) {
        Some(tier) => {
            button.agent_action(AgentActionTool::new(tool, tier).description(description))
        }
        None => button,
    }
}

/// 工具栏:全部工具名与风险等级均从 [`RiskPolicy`] 单一真源读取。
#[must_use]
pub fn toolbar() -> View {
    Element::row(8.0)
        .push(action_button(
            "查询",
            "query",
            RiskPolicy::TOOL_QUERY_ORDER,
            "查询变更单详情(只读,无副作用)",
        ))
        .push(action_button(
            "批准",
            "approve",
            RiskPolicy::TOOL_APPROVE,
            "将选中变更单置为已批准(可逆,带事务检查点)",
        ))
        .push(action_button(
            "驳回",
            "reject",
            RiskPolicy::TOOL_REJECT,
            "将选中变更单置为已驳回(可逆,带事务检查点)",
        ))
        .push(action_button(
            "回滚清除",
            "rollback",
            RiskPolicy::TOOL_ROLLBACK_PURGE,
            "回滚清除选中变更单(破坏性终态,需人工审批盾)",
        ))
        .into()
}

/// 10k 变更单虚拟列表(F1):窗口实例化 + 行级 key,选中行进语义树。
#[must_use]
pub fn order_list_at(selected: &BTreeSet<u32>, scroll_offset_px: f32) -> View {
    let selected = selected.clone();
    CollectionView::new("变更单列表", LIST_TOTAL, move |index| {
        let id = index as u32;
        let mut row = Element::new(Role::Generic, format!("CHG-{id:05}"));
        if selected.contains(&id) {
            row = row.states(AxStates::SELECTED);
        }
        row.push(Text::new(format!("CHG-{id:05} 变更申请 #{index}")))
            .into()
    })
    .key("order-list")
    .height(480.0)
    .row_height(40.0)
    .scroll_offset(scroll_offset_px)
    .into()
}

/// 审计视图(F8):摘要头行 + 每条治理审计记录一行,`audit-{seq}` 键控,可 1:1 对账。
#[must_use]
pub fn audit_view(rows: &[AuditRow]) -> View {
    let first = rows.first().map_or(0, |row| row.seq);
    let last = rows.last().map_or(0, |row| row.seq);
    let mut section = Element::new(Role::List, "审计视图")
        .key("audit-view")
        .direction(Direction::Column)
        .push(
            Element::new(
                Role::ListItem,
                format!("审计视图 · {} 条 · seq {first}..{last}", rows.len()),
            )
            .key("audit-summary"),
        );
    for row in rows {
        section = section.push(
            Element::new(
                Role::ListItem,
                format!(
                    "#{} {} {} @{}ns",
                    row.seq, row.tool, row.verdict, row.tick_ns
                ),
            )
            .key(format!("audit-{}", row.seq)),
        );
    }
    section.into()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn view_model_owns_selection_membership() {
        let mut vm = WorkbenchViewModel::new("工作台", "就绪");
        assert!(vm.toggle_select(2));
        assert!(vm.selected().contains(&2));
        assert!(!vm.toggle_select(2));
        assert!(!vm.selected().contains(&2));
        vm.toggle_select(5);
        vm.clear_selection();
        assert!(vm.selected().is_empty());
    }

    #[test]
    fn collection_window_node_count_stays_bounded() {
        for offset_px in [0.0, 4000.0, 399_000.0] {
            let selected = BTreeSet::new();
            let view = order_list_at(&selected, offset_px);
            let View::Element(list) = &view else {
                panic!("列表应为 Element");
            };
            let count = list.children.len();
            assert!(
                count <= 12 + 2 + 2,
                "偏移 {offset_px} 窗口节点数 {count} 超界"
            );
        }
    }

    #[test]
    fn selection_reflects_into_row_semantics() {
        let mut vm = WorkbenchViewModel::new("工作台", "就绪");
        vm.toggle_select(3);
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 800.0,
        });
        let root = engine.create_node();
        let mounted = mount(&mut engine, Some(root), &order_list_at(vm.selected(), 0.0)).unwrap();
        for sem in &mounted.semantics {
            engine.register_ax(sem.node, sem.role, &sem.name).unwrap();
            engine.set_ax_states(sem.node, sem.states).unwrap();
        }
        let hit = find_by_name(&mut engine, mounted.root, "CHG-00003");
        assert!(hit.is_some(), "选中行未进语义树");
        let states = engine.ax().states(hit.unwrap()).unwrap();
        assert!(states.intersects(AxStates::SELECTED));
        let plain = find_by_name(&mut engine, mounted.root, "CHG-00002");
        let states = engine.ax().states(plain.unwrap()).unwrap();
        assert!(!states.intersects(AxStates::SELECTED));
    }

    #[test]
    fn audit_rows_render_as_keyed_list_items_one_to_one() {
        let mut vm = WorkbenchViewModel::new("变更审批与故障处置工作台", "就绪");
        vm.audit_rows = vec![
            AuditRow {
                seq: 0,
                tick_ns: 1_000_000,
                tool: String::from(RiskPolicy::TOOL_APPROVE),
                verdict: String::from("Allowed"),
            },
            AuditRow {
                seq: 1,
                tick_ns: 2_000_000,
                tool: String::from(RiskPolicy::TOOL_REJECT),
                verdict: String::from("Allowed"),
            },
        ];
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 800.0,
        });
        let root = engine.create_node();
        let view = build_workbench(&vm);
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        for sem in &mounted.semantics {
            engine.register_ax(sem.node, sem.role, &sem.name).unwrap();
            engine.set_ax_states(sem.node, sem.states).unwrap();
        }
        let audit0 = find_by_name(
            &mut engine,
            mounted.root,
            "#0 workbench.approve Allowed @1000000ns",
        );
        assert!(audit0.is_some(), "审计行 #0 未渲染");
        assert!(engine.ax().len() > 2, "语义树应容纳工具栏+审计行");
    }

    fn find_by_name(
        engine: &mut FrameEngine,
        from: forma_kernel::NodeId,
        name: &str,
    ) -> Option<forma_kernel::NodeId> {
        if engine.ax().name(from).is_ok_and(|got| got == name) {
            return Some(from);
        }
        for child in engine.tree().children(from).unwrap_or_default() {
            if let Some(found) = find_by_name(engine, child, name) {
                return Some(found);
            }
        }
        None
    }
}
