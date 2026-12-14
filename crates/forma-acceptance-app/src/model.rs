//! 验收应用领域模型(E9-M1):变更单存储、选择状态与状态迁移。
//!
//! 出处:验收计划 §3 F1(10k 行虚拟列表+单选/多选)、F3(三类审批动作)。
//! 数据由确定性种子提供(计划 §3:真实部署由后端 API 提供,M1 以内存
//! Store 替代且零随机,保证无头场景可复现)。

use std::collections::BTreeSet;

/// 变更单严重级别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    /// 低。
    Low,
    /// 中。
    Medium,
    /// 高。
    High,
}

/// 变更单状态(F3 三类动作的目标态)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderState {
    /// 待审批。
    Pending,
    /// 已批准(ReadOnly 动作)。
    Approved,
    /// 已驳回(ReversibleMutation 动作)。
    Rejected,
    /// 已回滚(Destructive 动作)。
    RolledBack,
}

/// 一条变更单。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangeOrder {
    /// 稳定 id(种子序号,虚拟列表行 key 的来源)。
    pub id: u32,
    /// 标题(确定性模板)。
    pub title: String,
    /// 严重级别。
    pub severity: Severity,
    /// 当前状态。
    pub state: OrderState,
}

/// 一次状态迁移留痕(F8 对账的领域侧对齐面)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StateChange {
    /// 变更单 id。
    pub id: u32,
    /// 迁移后状态。
    pub to: OrderState,
}

/// 内存存储:10k 变更单 + 选择集 + 状态迁移史。
#[derive(Debug, Default)]
pub struct Store {
    orders: Vec<ChangeOrder>,
    selected: BTreeSet<u32>,
    changes: Vec<StateChange>,
}

impl Store {
    /// 确定性种子:标题/级别/状态全部由下标推导,零随机。
    #[must_use]
    pub fn seed(total: usize) -> Self {
        let orders = (0..total)
            .map(|index| {
                let id = index as u32;
                ChangeOrder {
                    id,
                    title: format!("CHG-{id:05} 变更申请 #{index}"),
                    severity: match index % 3 {
                        0 => Severity::Low,
                        1 => Severity::Medium,
                        _ => Severity::High,
                    },
                    state: OrderState::Pending,
                }
            })
            .collect();
        Self {
            orders,
            selected: BTreeSet::new(),
            changes: Vec::new(),
        }
    }

    /// 变更单总数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.orders.len()
    }

    /// 是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.orders.is_empty()
    }

    /// 只读切片(虚拟列表装配输入)。
    #[must_use]
    pub fn orders(&self) -> &[ChangeOrder] {
        &self.orders
    }

    /// 选中集(升序)。
    #[must_use]
    pub fn selected(&self) -> &BTreeSet<u32> {
        &self.selected
    }

    /// 切换选择:返回 true 表示新增选中,false 表示取消。
    pub fn toggle_select(&mut self, id: u32) -> bool {
        if self.selected.insert(id) {
            true
        } else {
            self.selected.remove(&id);
            false
        }
    }

    /// 应用状态迁移:成功返回 true;未知 id 或状态不变返回 false。
    pub fn apply_state(&mut self, id: u32, to: OrderState) -> bool {
        let Some(order) = self.orders.get_mut(id as usize) else {
            return false;
        };
        if order.state == to {
            return false;
        }
        order.state = to;
        self.changes.push(StateChange { id, to });
        true
    }

    /// 状态迁移史(F8 领域侧对账)。
    #[must_use]
    pub fn changes(&self) -> &[StateChange] {
        &self.changes
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn seed_is_deterministic_and_titles_are_stable() {
        let a = Store::seed(10_000);
        let b = Store::seed(10_000);
        assert_eq!(a.len(), 10_000);
        assert_eq!(a.orders(), b.orders());
        let first = &a.orders()[0];
        assert_eq!(first.id, 0);
        assert_eq!(first.title, "CHG-00000 变更申请 #0");
        assert_eq!(first.state, OrderState::Pending);
        assert_eq!(a.orders()[1].severity, Severity::Medium);
    }

    #[test]
    fn toggle_select_tracks_membership() {
        let mut store = Store::seed(4);
        assert!(store.toggle_select(2));
        assert!(store.selected().contains(&2));
        assert!(!store.toggle_select(2));
        assert!(!store.selected().contains(&2));
    }

    #[test]
    fn apply_state_records_changes_and_rejects_noops() {
        let mut store = Store::seed(4);
        assert!(store.apply_state(1, OrderState::Approved));
        assert!(!store.apply_state(1, OrderState::Approved));
        assert!(!store.apply_state(99, OrderState::Approved));
        assert_eq!(store.changes().len(), 1);
        assert_eq!(store.changes()[0].to, OrderState::Approved);
        assert_eq!(store.orders()[1].state, OrderState::Approved);
    }
}
