//! 三级检查点编排(ai-native §5.2:Level A 代码 Shadow Ref / Level B 内核 CheckpointId / Level C 会话状态)。

use alloc::string::String;
use alloc::vec::Vec;
use forma_kernel::{CheckpointId, FormaError};

/// 一个编排检查点(Level A 代码 ref + Level B 内核快照的联合锚点)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// 单调检查点 id。
    pub id: u64,
    /// 会话步数。
    pub step: u32,
    /// Level A:代码 Shadow Ref 名(如 `refs/forma-checkpoints/sess-1/03`)。
    pub code_ref: Option<String>,
    /// Level B:内核检查点。
    pub kernel: Option<CheckpointId>,
    /// 创建时是否处于全绿稳定态。
    pub green: bool,
}

/// 检查点注册表(Level A/B 联合登记;Level C 持久化在 H-M2)。
#[derive(Clone, Debug, Default)]
pub struct CheckpointRegistry {
    next: u64,
    items: Vec<Checkpoint>,
    last_green: Option<u64>,
}

impl CheckpointRegistry {
    /// 空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个检查点;`green == true` 时更新最近全绿锚点。
    pub fn create(
        &mut self,
        step: u32,
        code_ref: Option<String>,
        kernel: Option<CheckpointId>,
        green: bool,
    ) -> u64 {
        let id = self.next;
        self.next += 1;
        if green {
            self.last_green = Some(id);
        }
        self.items.push(Checkpoint {
            id,
            step,
            code_ref,
            kernel,
            green,
        });
        id
    }

    /// 全部检查点(按创建顺序)。
    pub fn items(&self) -> &[Checkpoint] {
        &self.items
    }

    /// 最近全绿检查点 id(回滚目标;§5.2 毫秒级回滚)。
    pub fn last_green(&self) -> Option<u64> {
        self.last_green
    }

    /// 按 id 取检查点。
    pub fn get(&self, id: u64) -> Option<&Checkpoint> {
        self.items.iter().find(|c| c.id == id)
    }

    /// 把非绿锚点升级为绿锚点(内核事务提交后调用;保持 id 稳定)。
    pub fn promote(&mut self, id: u64, step: u32, code_ref: Option<String>, kernel: CheckpointId) {
        if let Some(item) = self.items.iter_mut().find(|c| c.id == id) {
            item.step = step;
            item.code_ref = code_ref;
            item.kernel = Some(kernel);
            item.green = true;
        }
        self.last_green = Some(id);
    }

    /// 回滚目标:最近全绿检查点的 Level A/B 联合引用。
    pub fn rollback_target(&self) -> Option<&Checkpoint> {
        let id = self.last_green?;
        self.get(id)
    }
}

/// 任务循环自动锚点(ai-native §5.2 Level B「自动记录」;PHASE-8-CHECKPOINT-AUTO-M1):
/// 把编排注册表与内核事务账本绑成单一入口——变更前自动开立内核事务并登记非绿锚点,
/// 内环全绿后提交置绿;失败回滚内核事务。熔断器(`crate::breaker`)的
/// `last_green_checkpoint` 由此处的 [`AutoAnchor::rollback_target`] 提供。
#[derive(Clone, Debug)]
pub struct AutoAnchor {
    registry: CheckpointRegistry,
    log: forma_kernel::TransactionLog,
    pending: Option<(u64, forma_kernel::TransactionHandle)>,
}

impl AutoAnchor {
    /// 从指定虚拟刻度起步(与内核回放注入一致)。
    #[must_use]
    pub fn new(start_ns: u64) -> Self {
        Self {
            registry: CheckpointRegistry::new(),
            log: forma_kernel::TransactionLog::new(start_ns),
            pending: None,
        }
    }

    /// 变更前自动记录:内核 `begin_reversible` 签发 [`forma_kernel::CheckpointId`],
    /// 同步登记非绿联合锚点,返回 registry id。已有未决事务时拒绝(禁止事务叠加;
    /// 调用方先 [`AutoAnchor::after_green`] 或 [`AutoAnchor::abort`])。
    pub fn before_mutation(
        &mut self,
        step: u32,
        extension: &str,
        op: &str,
    ) -> Result<u64, FormaError> {
        if self.pending.is_some() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("auto-anchor: previous mutation not committed or aborted"),
            });
        }
        let handle = self.log.begin_reversible(extension, op)?;
        let checkpoint =
            self.log
                .checkpoint_of(&handle)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: String::from("auto-anchor: transaction record vanished"),
                })?;
        let id = self.registry.create(step, None, Some(checkpoint), false);
        self.pending = Some((id, handle));
        Ok(id)
    }

    /// 内环全绿后:提交未决事务,登记 green=true 联合锚点。返回 `(registry id, CheckpointId)`。
    pub fn after_green(
        &mut self,
        step: u32,
        code_ref: Option<String>,
    ) -> Result<(u64, CheckpointId), FormaError> {
        let Some((pending_id, handle)) = self.pending.take() else {
            return Err(FormaError::InvalidOperation {
                reason: String::from("auto-anchor: no open mutation to commit"),
            });
        };
        let checkpoint = self.log.commit(handle)?;
        self.registry
            .promote(pending_id, step, code_ref, checkpoint);
        Ok((pending_id, checkpoint))
    }

    /// 变更失败:回滚内核事务(不入撤销横幅),registry 锚点保留作失败留痕。
    pub fn abort(&mut self) -> Result<CheckpointId, FormaError> {
        let Some((_, handle)) = self.pending.take() else {
            return Err(FormaError::InvalidOperation {
                reason: String::from("auto-anchor: no open mutation to abort"),
            });
        };
        self.log.rollback(handle)
    }

    /// 是否有未决事务(供任务循环在 mark_verified 时决定是否自动提交)。
    #[must_use]
    pub fn pending_is_some(&self) -> bool {
        self.pending.is_some()
    }

    /// 编排注册表(只读)。
    #[must_use]
    pub fn registry(&self) -> &CheckpointRegistry {
        &self.registry
    }

    /// 内核事务账本(只读)。
    #[must_use]
    pub fn log(&self) -> &forma_kernel::TransactionLog {
        &self.log
    }

    /// 回滚目标:最近全绿锚点(Level A/B 联合引用;§5.2 毫秒级回滚)。
    #[must_use]
    pub fn rollback_target(&self) -> Option<&Checkpoint> {
        self.registry.rollback_target()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn auto_anchor_records_before_and_promotes_on_green() {
        let mut anchor = AutoAnchor::new(1_000);
        let id = anchor
            .before_mutation(1, "forma-harness", "code_edit_atomic")
            .unwrap_or_else(|e| panic!("{e}"));
        let reg = anchor
            .registry()
            .get(id)
            .unwrap_or_else(|| panic!("no {id}"));
        assert!(!reg.green);
        assert!(reg.kernel.is_some());
        let (gid, kernel_id) = anchor
            .after_green(2, Some("refs/forma-checkpoints/s/02".to_string()))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(gid, id);
        let green = anchor.rollback_target().unwrap_or_else(|| panic!("none"));
        assert!(green.green);
        assert_eq!(green.kernel, Some(kernel_id));
        assert!(anchor.log().undoable_checkpoints().contains(&kernel_id));
    }

    #[test]
    fn auto_anchor_aborts_rollback_without_undo_entry() {
        let mut anchor = AutoAnchor::new(1_000);
        anchor
            .before_mutation(1, "forma-harness", "code_edit_atomic")
            .unwrap_or_else(|e| panic!("{e}"));
        let rolled = anchor.abort().unwrap_or_else(|e| panic!("{e}"));
        assert!(!anchor.log().undoable_checkpoints().contains(&rolled));
        assert!(anchor.after_green(2, None).is_err());
        assert!(anchor.abort().is_err());
    }

    #[test]
    fn auto_anchor_rejects_overlapping_pending() {
        let mut anchor = AutoAnchor::new(1_000);
        anchor
            .before_mutation(1, "forma-harness", "op-a")
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(anchor.before_mutation(2, "forma-harness", "op-b").is_err());
    }

    #[test]
    fn last_green_tracks_only_green_checkpoints() {
        let mut r = CheckpointRegistry::new();
        r.create(1, Some("refs/a".to_string()), None, false);
        let green = r.create(2, Some("refs/b".to_string()), Some(CheckpointId(7)), true);
        assert_eq!(r.last_green(), Some(green));
        assert_eq!(
            r.rollback_target().unwrap().code_ref.as_deref(),
            Some("refs/b")
        );
        assert_eq!(r.rollback_target().unwrap().kernel, Some(CheckpointId(7)));
    }

    #[test]
    fn non_green_checkpoint_does_not_overwrite_rollback_target() {
        let mut r = CheckpointRegistry::new();
        let green = r.create(3, None, None, true);
        r.create(4, Some("refs/experiment".to_string()), None, false);
        assert_eq!(r.last_green(), Some(green));
        assert_eq!(r.items().len(), 2);
    }
}
