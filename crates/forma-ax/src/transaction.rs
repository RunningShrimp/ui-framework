//! 事务日志:ReversibleMutation 的 Checkpoint 记账(core-engine §2.2-6/§6.3-3)。
//!
//! 从 `forma-kernel` 迁出至 `forma-ax`(SPEC-02-R1.1):`ReversibleMutation` 执行前
//! 签发 [`CheckpointId`] 并记账,提交/回滚推进状态机。
//!
//! 确定性:检查点 id 取单调序号(而非时钟刻度),回放注入相同调用序列即得相同
//! 检查点链;调用方显式传入 `tick_ns` 作为审计时间戳(修复原冻结时钟缺陷)。

use forma_kernel::{CheckpointId, FormaError};

/// 事务日志最大记录数(§6.1 有界资源精神;满员时淘汰最旧的已关闭记录)。
pub const MAX_TRANSACTION_RECORDS: usize = 256;

/// 事务状态机(`Open` → `Committed` / `RolledBack`,终态不可再迁移)。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TxState {
    /// 已签发检查点,等待提交或回滚。
    Open,
    /// 已提交:进入撤销横幅候选(§6.3-3,≥5 秒窗口由前端呈现)。
    Committed,
    /// 已回滚标记;实际快照恢复由上层 CheckpointLedger 执行。
    RolledBack,
}

/// 一条事务记录(不可变事实字段 + 状态机标记)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionRecord {
    /// 关联检查点(CheckpointLedger 按此回放)。
    pub checkpoint: CheckpointId,
    /// 单调序号(确定性:id 只由调用序列决定)。
    pub seq: u64,
    /// 签发时刻(调用方显式传入的虚拟时钟刻度,审计用)。
    pub tick_ns: u64,
    /// 发起事务的扩展名。
    pub extension: String,
    /// 操作描述(如工具名)。
    pub op: String,
    /// 当前状态。
    pub state: TxState,
}

/// 事务句柄(`Copy`,红线 4)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TransactionHandle {
    /// 目标记录的序号。
    pub seq: u64,
}

/// 事务日志(core-engine §2.2-6)。
///
/// 只对 `RiskTier::ReversibleMutation` 记账:`ReadOnly` 无副作用不入账,
/// `Destructive` 不可逆、HITL 闸门在调用入口拦截(见
/// [`forma_kernel::require_hitl_approval`])。
#[derive(Clone, Debug, Default)]
pub struct TransactionLog {
    records: Vec<TransactionRecord>,
    next_seq: u64,
}

impl TransactionLog {
    /// 新建空事务日志。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前记录数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// 日志是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// 为一次可撤销变更开立事务,签发 [`CheckpointId`] 并入账(§6.3-3)。
    ///
    /// 有界策略:满员时淘汰最旧的已关闭记录;若全部为未决事务则拒绝新事务,
    /// 调用方必须先提交或回滚(`CapabilityDenied`,资源棘轮)。
    pub fn begin_reversible(
        &mut self,
        extension: &str,
        op: &str,
        tick_ns: u64,
    ) -> Result<TransactionHandle, FormaError> {
        if self.records.len() >= MAX_TRANSACTION_RECORDS
            && self.records.iter().all(|r| r.state == TxState::Open)
        {
            return Err(FormaError::CapabilityDenied {
                extension: String::from(extension),
                reason: String::from("transaction log saturated with open transactions"),
            });
        }
        while self.records.len() >= MAX_TRANSACTION_RECORDS {
            let Some(pos) = self.records.iter().position(|r| r.state != TxState::Open) else {
                break;
            };
            self.records.remove(pos);
        }

        let seq = self.next_seq;
        self.next_seq += 1;
        self.records.push(TransactionRecord {
            checkpoint: CheckpointId(seq),
            seq,
            tick_ns,
            extension: String::from(extension),
            op: String::from(op),
            state: TxState::Open,
        });
        Ok(TransactionHandle { seq })
    }

    /// 提交事务:进入撤销横幅候选,返回关联检查点。
    pub fn commit(&mut self, handle: TransactionHandle) -> Result<CheckpointId, FormaError> {
        let record = self.record_mut(handle.seq)?;
        if record.state != TxState::Open {
            return Err(FormaError::TransactionStale {
                checkpoint: record.checkpoint,
            });
        }
        record.state = TxState::Committed;
        Ok(record.checkpoint)
    }

    /// 回滚标记:返回检查点;实际快照恢复由上层按 id 执行。
    pub fn rollback(&mut self, handle: TransactionHandle) -> Result<CheckpointId, FormaError> {
        let record = self.record_mut(handle.seq)?;
        if record.state != TxState::Open {
            return Err(FormaError::TransactionStale {
                checkpoint: record.checkpoint,
            });
        }
        record.state = TxState::RolledBack;
        Ok(record.checkpoint)
    }

    /// 只读取句柄关联的检查点(未决期即查)。
    #[must_use]
    pub fn checkpoint_of(&self, handle: &TransactionHandle) -> Option<CheckpointId> {
        self.records
            .iter()
            .find(|r| r.seq == handle.seq)
            .map(|r| r.checkpoint)
    }

    /// 撤销横幅候选:已提交检查点,旧→新序。
    #[must_use]
    pub fn undoable_checkpoints(&self) -> Vec<CheckpointId> {
        self.records
            .iter()
            .filter(|r| r.state == TxState::Committed)
            .map(|r| r.checkpoint)
            .collect()
    }

    /// 全部记录快照(返回 Clone 值,红线 4:不返回借用迭代器)。
    #[must_use]
    pub fn records(&self) -> Vec<TransactionRecord> {
        self.records.clone()
    }

    fn record_mut(&mut self, seq: u64) -> Result<&mut TransactionRecord, FormaError> {
        self.records
            .iter_mut()
            .find(|r| r.seq == seq)
            .ok_or(FormaError::TransactionStale {
                checkpoint: CheckpointId(seq),
            })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn reversible_transaction_commits_to_undoable_checkpoint() {
        let mut log = TransactionLog::new();
        let handle = log.begin_reversible("theme", "set_color", 1_000).unwrap();

        let record = &log.records()[0];
        assert_eq!(record.state, TxState::Open);
        assert_eq!(record.checkpoint, CheckpointId(0));
        assert_eq!(record.tick_ns, 1_000);
        assert_eq!(record.extension, "theme");
        assert_eq!(record.op, "set_color");

        let checkpoint = log.commit(handle).unwrap();
        assert_eq!(checkpoint, CheckpointId(0));
        assert_eq!(log.undoable_checkpoints(), vec![CheckpointId(0)]);
    }

    #[test]
    fn explicit_timestamps_advance_per_transaction() {
        let mut log = TransactionLog::new();
        let h1 = log.begin_reversible("theme", "a", 100).unwrap();
        log.commit(h1).unwrap();
        let h2 = log.begin_reversible("theme", "b", 250).unwrap();
        log.commit(h2).unwrap();
        let records = log.records();
        assert_eq!(records[0].tick_ns, 100);
        assert_eq!(records[1].tick_ns, 250);
    }

    #[test]
    fn rollback_marks_record_and_excludes_it_from_undoable() {
        let mut log = TransactionLog::new();
        let handle = log.begin_reversible("layout", "move_node", 0).unwrap();

        let checkpoint = log.rollback(handle).unwrap();
        assert_eq!(checkpoint, CheckpointId(0));
        assert_eq!(log.records()[0].state, TxState::RolledBack);
        assert!(log.undoable_checkpoints().is_empty());
    }

    #[test]
    fn double_commit_is_rejected_as_stale() {
        let mut log = TransactionLog::new();
        let handle = log.begin_reversible("theme", "set_color", 0).unwrap();
        log.commit(handle).unwrap();

        let err = log.commit(handle).expect_err("终态不可再迁移");
        assert_eq!(
            err,
            FormaError::TransactionStale {
                checkpoint: CheckpointId(0)
            }
        );
    }

    #[test]
    fn unknown_handle_is_rejected_as_stale() {
        let mut log = TransactionLog::new();
        let err = log
            .commit(TransactionHandle { seq: 99 })
            .expect_err("未知句柄必须被拒绝");
        assert_eq!(
            err,
            FormaError::TransactionStale {
                checkpoint: CheckpointId(99)
            }
        );
    }

    #[test]
    fn log_saturated_with_open_transactions_rejects_new_ones() {
        let mut log = TransactionLog::new();
        for i in 0..MAX_TRANSACTION_RECORDS {
            log.begin_reversible("stress", "open_only", i as u64)
                .unwrap();
        }

        let err = log
            .begin_reversible("stress", "one_more", 999)
            .expect_err("全未决满员必须拒绝新事务");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn oldest_closed_record_is_evicted_at_capacity() {
        let mut log = TransactionLog::new();
        for i in 0..MAX_TRANSACTION_RECORDS {
            let handle = log.begin_reversible("stress", "fill", i as u64).unwrap();
            log.commit(handle).unwrap();
        }

        let handle = log.begin_reversible("stress", "one_more", 1000).unwrap();
        log.commit(handle).unwrap();

        assert_eq!(log.len(), MAX_TRANSACTION_RECORDS);
        // 首条(CheckpointId(0))已被淘汰,最旧可撤销记录从 1 开始。
        assert_eq!(log.undoable_checkpoints()[0], CheckpointId(1));
    }
}
