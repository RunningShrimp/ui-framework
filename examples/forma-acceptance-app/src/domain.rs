//! 验收应用领域模型(SPEC-01-R4.1):`ChangeOrder` 聚合根与合法状态机。
//!
//! 出处:验收计划 §3 F1(10k 变更单)、F3(审批动作状态机)。
//! 本模块仅持有纯领域状态:UI 选择态已移至呈现层 `WorkbenchViewModel`。
//! 数据由确定性种子提供,零随机,保证无头场景可复现。

use forma_kernel::FormaError;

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

/// 变更单状态。
///
/// 合法业务迁移(`ChangeOrder::transition_to`):
/// - `Pending → Approved | Rejected`
/// - `Approved | Rejected → RolledBack`
///
/// `Approved`/`Rejected` 属可逆变更(`ReversibleMutation`),仅能经由有效检查点
/// 回滚恢复至 `Pending`;直接赋值或非法迁移一律返回 `Err(FormaError::InvalidOperation)`。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderState {
    /// 待审批。
    Pending,
    /// 已批准(可逆变更,带检查点可回滚至 `Pending`)。
    Approved,
    /// 已驳回(可逆变更,带检查点可回滚至 `Pending`)。
    Rejected,
    /// 已回滚清除(终态,须经 `Destructive` HITL 审批后进入)。
    RolledBack,
}

/// 变更单检查点快照(用于可逆变更的精确回滚)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrderSnapshot {
    /// 变更单 id。
    pub id: u32,
    /// 变更前状态。
    pub state: OrderState,
    /// 变更前版本号。
    pub version: u64,
}

/// 变更单聚合根:封装状态与版本号,禁止外部直接改写。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangeOrder {
    /// 稳定 id(种子序号,虚拟列表行 key 的来源)。
    pub id: u32,
    /// 标题(确定性模板)。
    pub title: String,
    /// 严重级别。
    pub severity: Severity,
    state: OrderState,
    version: u64,
}

impl ChangeOrder {
    /// 当前状态。
    #[must_use]
    pub const fn state(&self) -> OrderState {
        self.state
    }

    /// 单调递增版本号(每次成功迁移或检查点回滚加 1;只读查询不变)。
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// 生成当前检查点快照。
    #[must_use]
    pub const fn snapshot(&self) -> OrderSnapshot {
        OrderSnapshot {
            id: self.id,
            state: self.state,
            version: self.version,
        }
    }

    /// 校验并执行合法状态迁移;非法迁移返回 `Err(FormaError::InvalidOperation)`。
    ///
    /// # Errors
    /// 当迁移不在 `Pending → Approved | Rejected` 或 `Approved | Rejected → RolledBack`
    /// 集合内时返回 `FormaError::InvalidOperation`。
    pub fn transition_to(&mut self, to: OrderState) -> Result<(), FormaError> {
        let legal = matches!(
            (self.state, to),
            (OrderState::Pending, OrderState::Approved)
                | (OrderState::Pending, OrderState::Rejected)
                | (OrderState::Approved, OrderState::RolledBack)
                | (OrderState::Rejected, OrderState::RolledBack)
        );
        if !legal {
            return Err(FormaError::InvalidOperation {
                reason: format!("非法状态迁移(id={}): {:?} -> {:?}", self.id, self.state, to),
            });
        }
        self.state = to;
        self.version += 1;
        Ok(())
    }

    /// 仅限 crate 内检查点回滚通道调用,禁止绕过状态机任意复活终态订单。
    pub(crate) fn restore_from_snapshot(
        &mut self,
        snapshot: OrderSnapshot,
    ) -> Result<(), FormaError> {
        if self.state == OrderState::RolledBack {
            return Err(FormaError::InvalidOperation {
                reason: format!("已清除终态订单(id={})禁止通过旧检查点恢复", self.id),
            });
        }
        self.state = snapshot.state;
        self.version += 1;
        Ok(())
    }
}

/// 一次状态迁移留痕(F8 业务审计对账面)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StateChange {
    /// 变更单 id。
    pub id: u32,
    /// 迁移前状态。
    pub from: OrderState,
    /// 迁移后状态。
    pub to: OrderState,
    /// 迁移后版本号。
    pub version: u64,
}

/// 纯领域内存存储:10k 变更单 + 业务状态迁移审计史(不含 UI 选择态)。
#[derive(Debug, Default)]
pub struct Store {
    orders: Vec<ChangeOrder>,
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
                    version: 0,
                }
            })
            .collect();
        Self {
            orders,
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

    /// 按 id 只读查询单条变更单(零副作用)。
    #[must_use]
    pub fn order(&self, id: u32) -> Option<&ChangeOrder> {
        self.orders.get(id as usize)
    }

    /// 应用合法状态迁移,返回变更前快照供可逆检查点保存。
    ///
    /// # Errors
    /// 未知 id 或非法状态迁移时返回 `FormaError::InvalidOperation`。
    pub fn apply_transition(
        &mut self,
        id: u32,
        to: OrderState,
    ) -> Result<OrderSnapshot, FormaError> {
        let order =
            self.orders
                .get_mut(id as usize)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("未知变更单 id={id}"),
                })?;
        let snapshot = order.snapshot();
        order.transition_to(to)?;
        self.changes.push(StateChange {
            id,
            from: snapshot.state,
            to,
            version: order.version(),
        });
        Ok(snapshot)
    }

    /// 按已登记检查点快照回滚变更单状态并记入业务审计。
    pub(crate) fn rollback_to_snapshot(
        &mut self,
        snapshot: OrderSnapshot,
    ) -> Result<(), FormaError> {
        let order = self.orders.get_mut(snapshot.id as usize).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("未知变更单 id={}", snapshot.id),
            }
        })?;
        let from = order.state();
        order.restore_from_snapshot(snapshot)?;
        self.changes.push(StateChange {
            id: snapshot.id,
            from,
            to: snapshot.state,
            version: order.version(),
        });
        Ok(())
    }

    /// 业务状态迁移审计史(F8 领域侧对账面)。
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
        assert_eq!(first.state(), OrderState::Pending);
        assert_eq!(first.version(), 0);
        assert_eq!(a.orders()[1].severity, Severity::Medium);
    }

    #[test]
    fn legal_transitions_advance_version_and_record_changes() {
        let mut store = Store::seed(4);
        let snap0 = store.apply_transition(0, OrderState::Approved).unwrap();
        assert_eq!(snap0.state, OrderState::Pending);
        assert_eq!(snap0.version, 0);
        assert_eq!(store.order(0).unwrap().state(), OrderState::Approved);
        assert_eq!(store.order(0).unwrap().version(), 1);

        let snap1 = store.apply_transition(0, OrderState::RolledBack).unwrap();
        assert_eq!(snap1.state, OrderState::Approved);
        assert_eq!(store.order(0).unwrap().state(), OrderState::RolledBack);
        assert_eq!(store.order(0).unwrap().version(), 2);

        let snap2 = store.apply_transition(1, OrderState::Rejected).unwrap();
        assert_eq!(snap2.state, OrderState::Pending);
        store.apply_transition(1, OrderState::RolledBack).unwrap();
        assert_eq!(store.changes().len(), 4);
    }

    #[test]
    fn illegal_transitions_return_err_without_mutation() {
        let mut store = Store::seed(4);
        // Pending -> RolledBack 非法
        assert!(store.apply_transition(0, OrderState::RolledBack).is_err());
        assert_eq!(store.order(0).unwrap().state(), OrderState::Pending);
        assert_eq!(store.order(0).unwrap().version(), 0);

        // Approved -> Pending / Approved -> Rejected / Approved -> Approved 非法
        store.apply_transition(0, OrderState::Approved).unwrap();
        for bad in [
            OrderState::Pending,
            OrderState::Rejected,
            OrderState::Approved,
        ] {
            assert!(store.apply_transition(0, bad).is_err());
        }
        assert_eq!(store.order(0).unwrap().state(), OrderState::Approved);
        assert_eq!(store.order(0).unwrap().version(), 1);

        // RolledBack -> Approved / Rejected / Pending 非法
        store.apply_transition(0, OrderState::RolledBack).unwrap();
        for bad in [
            OrderState::Pending,
            OrderState::Approved,
            OrderState::Rejected,
            OrderState::RolledBack,
        ] {
            assert!(store.apply_transition(0, bad).is_err());
        }
        assert_eq!(store.order(0).unwrap().state(), OrderState::RolledBack);
        assert_eq!(store.order(0).unwrap().version(), 2);

        // Rejected -> Approved / Pending 非法
        store.apply_transition(1, OrderState::Rejected).unwrap();
        for bad in [
            OrderState::Pending,
            OrderState::Approved,
            OrderState::Rejected,
        ] {
            assert!(store.apply_transition(1, bad).is_err());
        }
        assert!(store.apply_transition(99, OrderState::Approved).is_err());
    }
}
