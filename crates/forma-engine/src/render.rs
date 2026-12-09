//! 渲染后端抽象(详设 §5):P4 相位调用点,M1 以 [`NullBackend`] 占位。
//!
//! `vello_cpu` 真后端随 `crates/forma-render` 落地;本 trait 只约定帧级
//! 同步渲染签名,不引入任何渲染依赖(ADR-005 依赖收口)。

use forma_kernel::FormaError;

/// P4 渲染后端契约(详设 §5)。
pub trait RenderBackend {
    /// 渲染第 `frame` 帧并返回渲染错误(Phase 2 M1 由 [`NullBackend`] 实现)。
    fn render(&mut self, frame: u64) -> Result<(), FormaError>;
}

/// 占位后端:只计数,验证 P4 相位被调度(详设 §7 测试 7)。
#[derive(Debug, Default)]
pub struct NullBackend {
    /// 已渲染帧数。
    pub frames: u64,
}

impl RenderBackend for NullBackend {
    fn render(&mut self, _frame: u64) -> Result<(), FormaError> {
        self.frames += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    // 详设 §7-7:P4 每帧调用一次,计数器单调递增。
    #[test]
    fn null_backend_counts_frames() {
        let mut backend = NullBackend::default();
        backend.render(0).unwrap();
        backend.render(1).unwrap();
        assert_eq!(backend.frames, 2);
    }
}
