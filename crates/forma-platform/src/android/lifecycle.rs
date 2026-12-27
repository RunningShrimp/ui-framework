//! Android 窗口生命周期绑定状态机(纯逻辑,全平台可测,`SPEC-04-AC4`)。
//!
//! 防止 `APP_CMD_TERM_WINDOW → INIT_WINDOW` 挂起恢复时复用已释放的旧 `ANativeWindow` 指针(UAF)。

use crate::OpaqueWindowHandle;

/// Android 宿主窗口绑定动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleAction {
    /// 无需变更当前绑定状态。
    None,
    /// 旧窗口已销毁,必须立即丢弃当前 `HostState` / `AndroidSurface`。
    DropWindow,
    /// 新窗口已就绪,必须用新句柄重新绑定并启动渲染。
    BindWindow(OpaqueWindowHandle),
}

/// 窗口绑定生命周期状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowLifecycleState {
    active_window: Option<OpaqueWindowHandle>,
    destroy_requested: bool,
}

impl WindowLifecycleState {
    /// 构造初始等待窗口状态。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active_window: None,
            destroy_requested: false,
        }
    }

    /// 当前绑定的安全窗口句柄(若有)。
    #[must_use]
    pub const fn active_window(&self) -> Option<OpaqueWindowHandle> {
        self.active_window
    }

    /// 是否收到销毁退出请求。
    #[must_use]
    pub const fn destroy_requested(&self) -> bool {
        self.destroy_requested
    }

    /// 处理 `APP_CMD_INIT_WINDOW`。
    pub fn on_init_window(&mut self, handle: Option<OpaqueWindowHandle>) -> LifecycleAction {
        match handle {
            Some(next) if self.active_window != Some(next) => {
                self.active_window = Some(next);
                LifecycleAction::BindWindow(next)
            }
            _ => LifecycleAction::None,
        }
    }

    /// 处理 `APP_CMD_TERM_WINDOW`:立即清空旧窗口句柄并返回 `DropWindow`。
    pub fn on_term_window(&mut self) -> LifecycleAction {
        if self.active_window.take().is_some() {
            LifecycleAction::DropWindow
        } else {
            LifecycleAction::None
        }
    }

    /// 处理 `APP_CMD_DESTROY`。
    pub fn on_destroy(&mut self) -> LifecycleAction {
        self.destroy_requested = true;
        if self.active_window.take().is_some() {
            LifecycleAction::DropWindow
        } else {
            LifecycleAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn android_resume_lifecycle_rebinds_window_without_stale_ptr() {
        let mut lc = WindowLifecycleState::new();
        let w1 = OpaqueWindowHandle::from_raw_addr(0x1111_0000).unwrap();
        let w2 = OpaqueWindowHandle::from_raw_addr(0x2222_0000).unwrap();

        // 首次 INIT_WINDOW 绑定 w1。
        assert_eq!(lc.on_init_window(Some(w1)), LifecycleAction::BindWindow(w1));
        assert_eq!(lc.active_window(), Some(w1));

        // 重复 INIT_WINDOW(相同句柄)不触发无谓重建。
        assert_eq!(lc.on_init_window(Some(w1)), LifecycleAction::None);

        // 挂起 TERM_WINDOW 立即清除旧句柄。
        assert_eq!(lc.on_term_window(), LifecycleAction::DropWindow);
        assert_eq!(lc.active_window(), None);

        // 再次 TERM_WINDOW 幂等。
        assert_eq!(lc.on_term_window(), LifecycleAction::None);

        // 恢复 INIT_WINDOW(新句柄 w2)干净重绑,不保留 w1。
        assert_eq!(lc.on_init_window(Some(w2)), LifecycleAction::BindWindow(w2));
        assert_eq!(lc.active_window(), Some(w2));
        assert_ne!(lc.active_window(), Some(w1));

        // DESTROY 置位退出并清理窗口。
        assert_eq!(lc.on_destroy(), LifecycleAction::DropWindow);
        assert!(lc.destroy_requested());
        assert_eq!(lc.active_window(), None);
    }
}
