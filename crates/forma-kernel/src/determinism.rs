//! 确定性基元:单调虚拟时钟与检查点 id(core-engine §2 L124)。
//!
//! 规范:内核内置 `VirtualClock`、`CheckpointId` 与 `TransactionLog`,
//! 使撤销/重做、AI 探索失败毫秒级回滚与 CI 无头确定性重放共用同一套
//! 底层机制。M1 落地时钟与 id;`TransactionLog` 随 M2 落地。
//!
//! 确定性约定:时钟只前进(`advance_ns` 饱和递增,永不回退),
//! 回放按检查点重置由 M2 的 `CheckpointLedger` 负责。

use alloc::rc::Rc;
use core::cell::Cell;

/// 单调虚拟时钟(纳秒刻度;`Clone` 共享同一 `Rc<Cell<u64>>` 状态)。
///
/// 与真实时钟解耦:回放 / 录屏 / CI 无头测试注入相同推进序列即得
/// 相同结果(core-engine §2 确定性重放)。
#[derive(Clone, Debug)]
pub struct VirtualClock {
    now_ns: Rc<Cell<u64>>,
}

impl VirtualClock {
    /// 从指定刻度起步(回放注入起点)。
    #[must_use]
    pub fn new(start_ns: u64) -> Self {
        Self {
            now_ns: Rc::new(Cell::new(start_ns)),
        }
    }

    /// 当前刻度(纳秒)。
    #[must_use]
    pub fn now_ns(&self) -> u64 {
        self.now_ns.get()
    }

    /// 前进 `delta_ns`(只前进;溢出饱和于 `u64::MAX`),返回新刻度。
    pub fn advance_ns(&self, delta_ns: u64) -> u64 {
        let next = self.now_ns.get().saturating_add(delta_ns);
        self.now_ns.set(next);
        next
    }
}

/// 状态检查点句柄(规范 §2 L124;M1 占位,M2 由 CheckpointLedger 签发)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckpointId(pub u64);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn clock_advances_monotonically_and_never_regresses() {
        let clock = VirtualClock::new(100);
        assert_eq!(clock.now_ns(), 100);
        assert_eq!(clock.advance_ns(50), 150);
        assert_eq!(clock.advance_ns(0), 150);
        assert_eq!(clock.now_ns(), 150);
    }

    #[test]
    fn clock_saturates_instead_of_wrapping() {
        let clock = VirtualClock::new(u64::MAX - 10);
        assert_eq!(clock.advance_ns(100), u64::MAX);
    }

    #[test]
    fn cloned_clock_shares_state() {
        let a = VirtualClock::new(10);
        let b = a.clone();
        assert_eq!(a.advance_ns(25), 35);
        assert_eq!(b.now_ns(), 35);
        assert_eq!(b.advance_ns(15), 50);
        assert_eq!(a.now_ns(), 50);
    }

    #[test]
    fn checkpoint_ids_order_by_creation() {
        let a = CheckpointId(1);
        let b = CheckpointId(2);
        assert!(a < b);
    }
}
