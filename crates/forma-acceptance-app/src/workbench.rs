//! 工作台视图装配(E9-M1):工具栏三类审批按钮 + 10k 虚拟列表 + 审计视图。
//!
//! 出处:验收计划 §3 F1/F3/F8。全部为纯框架 API 组合(`forma-rust-dsl`),
//! 零平台分支;同一 `build_workbench` 在 8 端由各自壳层宿主复用(F9)。

use std::collections::BTreeSet;

use forma_kernel::{AxStates, RiskTier, Role};
use forma_rust_dsl::prelude::*;

/// 虚拟列表总行数(F1:10k 行变更单)。
pub const LIST_TOTAL: usize = 10_000;

/// 审计视图行(由 `forma_ax::AuditRecord` 投影,见 `actions::audit_rows`)。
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

/// 工作台装配输入(一次性快照;状态变化经 `update` 差量生效)。
pub struct WorkbenchModel<'a> {
    /// 标题。
    pub heading: &'a str,
    /// 状态栏文本(审批盾待决数等)。
    pub status: &'a str,
    /// 选中集(列表行 states 来源)。
    pub selected: &'a BTreeSet<u32>,
    /// 审计行(1:1 对应 `gate.audit().records()`)。
    pub audit_rows: &'a [AuditRow],
    /// 列表滚动偏移(px;F13 场景用)。
    pub list_scroll_px: f32,
}

/// 装配工作台根视图。
#[must_use]
pub fn build_workbench(model: WorkbenchModel) -> View {
    Element::column(12.0)
        .padding(16.0)
        .push(Text::title(model.heading))
        .push(Text::new(model.status))
        .push(toolbar())
        .push(order_list_at(model.selected, model.list_scroll_px))
        .push(audit_view(model.audit_rows))
        .into()
}

/// 工具栏:F3 三类审批动作,风险等级经 `AgentActionTool` 面向 Agent 工具面。
#[must_use]
pub fn toolbar() -> View {
    Element::row(8.0)
        .push(
            Button::new("批准").action("approve").agent_action(
                AgentActionTool::new("workbench.approve", RiskTier::ReadOnly)
                    .description("将选中变更单置为已批准"),
            ),
        )
        .push(
            Button::new("驳回").action("reject").agent_action(
                AgentActionTool::new("workbench.reject", RiskTier::ReversibleMutation)
                    .description("将选中变更单置为已驳回(可逆,带事务检查点)"),
            ),
        )
        .push(
            Button::new("回滚删除").action("rollback").agent_action(
                AgentActionTool::new("workbench.rollback_delete", RiskTier::Destructive)
                    .description("回滚选中变更单(破坏性,需人工审批盾)"),
            ),
        )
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
    use forma_ax::GovernanceGate;
    use forma_engine::FrameEngine;
    use forma_layout::Size;

    fn empty_model<'a>(selected: &'a BTreeSet<u32>, rows: &'a [AuditRow]) -> WorkbenchModel<'a> {
        WorkbenchModel {
            heading: "变更审批与故障处置工作台",
            status: "就绪",
            selected,
            audit_rows: rows,
            list_scroll_px: 0.0,
        }
    }

    #[test]
    fn collection_window_node_count_stays_bounded() {
        // E9R-2:0 / 4000 / 399_000px 三个偏移(首/中/尾窗)都断言有界。
        for offset_px in [0.0, 4000.0, 399_000.0] {
            let selected = BTreeSet::new();
            let view = order_list_at(&selected, offset_px);
            let View::Element(list) = &view else {
                panic!("列表应为 Element");
            };
            // 视口 480/行高 40 = 12 行 + overscan 2;上下 spacer 视位置增减,
            // 总节点数有界且与 10k 无关。
            let count = list.children.len();
            assert!(
                count <= 12 + 2 + 2,
                "偏移 {offset_px} 窗口节点数 {count} 超界"
            );
        }
    }

    #[test]
    fn selection_reflects_into_row_semantics() {
        let mut selected = BTreeSet::new();
        selected.insert(3);
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 800.0,
        });
        let root = engine.tree.create_node();
        let mounted = mount(&mut engine, Some(root), &order_list_at(&selected, 0.0)).unwrap();
        for sem in &mounted.semantics {
            engine.ax.register(sem.node, sem.role, &sem.name).unwrap();
            engine.ax.update_states(sem.node, sem.states).unwrap();
        }
        // 命中选中行:内部行名 CHG-00003 带 SELECTED;未选中行 CHG-00002 无。
        let hit = find_by_name(&mut engine, mounted.root, "CHG-00003");
        assert!(hit.is_some(), "选中行未进语义树");
        let states = engine.ax.states(hit.unwrap()).unwrap();
        assert!(states.intersects(AxStates::SELECTED));
        let plain = find_by_name(&mut engine, mounted.root, "CHG-00002");
        let states = engine.ax.states(plain.unwrap()).unwrap();
        assert!(!states.intersects(AxStates::SELECTED));
    }

    #[test]
    fn audit_rows_render_as_keyed_list_items_one_to_one() {
        let rows = vec![
            AuditRow {
                seq: 0,
                tick_ns: 1_000_000,
                tool: String::from("workbench.approve"),
                verdict: String::from("Allowed"),
            },
            AuditRow {
                seq: 1,
                tick_ns: 2_000_000,
                tool: String::from("workbench.reject"),
                verdict: String::from("Allowed"),
            },
        ];
        let selected = BTreeSet::new();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 800.0,
        });
        let root = engine.tree.create_node();
        let view = build_workbench(empty_model(&selected, &rows));
        let mounted = mount(&mut engine, Some(root), &view).unwrap();
        for sem in &mounted.semantics {
            engine.ax.register(sem.node, sem.role, &sem.name).unwrap();
            engine.ax.update_states(sem.node, sem.states).unwrap();
        }
        let audit0 = find_by_name(
            &mut engine,
            mounted.root,
            "#0 workbench.approve Allowed @1000000ns",
        );
        assert!(audit0.is_some(), "审计行 #0 未渲染");
        assert!(engine.ax.len() > 2, "语义树应容纳工具栏+审计行");
        // 完整 1:1 对账在 actions::tests(治理门联动)。
        let _ = GovernanceGate::new(0);
    }

    /// 深度优先按语义名找节点(测试辅助)。
    fn find_by_name(
        engine: &mut FrameEngine,
        from: forma_kernel::NodeId,
        name: &str,
    ) -> Option<forma_kernel::NodeId> {
        if engine.ax.name(from).is_ok_and(|got| got == name) {
            return Some(from);
        }
        for child in engine.tree.children(from).unwrap_or_default() {
            if let Some(found) = find_by_name(engine, child, name) {
                return Some(found);
            }
        }
        None
    }
}
