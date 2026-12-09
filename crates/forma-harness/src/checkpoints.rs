//! 三级检查点编排(ai-native §5.2:Level A 代码 Shadow Ref / Level B 内核 CheckpointId / Level C 会话状态)。

use alloc::string::String;
use alloc::vec::Vec;
use forma_kernel::CheckpointId;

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

    /// 回滚目标:最近全绿检查点的 Level A/B 联合引用。
    pub fn rollback_target(&self) -> Option<&Checkpoint> {
        let id = self.last_green?;
        self.get(id)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use alloc::string::ToString;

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
