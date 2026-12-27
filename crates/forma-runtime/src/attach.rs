//! 宿主附着接缝(AttachHost):供统一宿主循环与热重载/快照恢复复用。
//!
//! 契约:零借用生命周期(`< 'a >`)返回;所有状态以拥有值快照传递。

use forma_kernel::FormaError;

/// 信号状态快照(键值序列,用于热重载/迁移期间保留与恢复状态)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignalSnapshot {
    /// `(signal_id, encoded_value)` 键值对列表。
    pub entries: Vec<(u64, String)>,
}

/// 宿主附着接口:抽象信号快照读写与重绘调度。
pub trait AttachHost {
    /// 采集当前全部可持久化信号快照。
    fn snapshot_signals(&self) -> SignalSnapshot;

    /// 从快照恢复信号状态。
    ///
    /// # Errors
    /// 解码失败或目标信号不可写时返回 [`FormaError`]。
    fn restore_signals(&mut self, snapshot: &SignalSnapshot) -> Result<(), FormaError>;

    /// 请求宿主在下一轮事件循环驱动重绘。
    fn request_redraw(&mut self);
}
