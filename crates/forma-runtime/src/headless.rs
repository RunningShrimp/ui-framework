//! 确定性无头壳层(M1):CI/测试/podman 交叉验证用,不依赖任何 OS 窗口系统。
//!
//! 事件由宿主脚本化注入(缩放到 100%/200%、关闭请求等),`poll` 按注入顺序排空;
//! 与真实壳层共享同一 [`Surface`] 契约,宿主代码无需分支。

use std::collections::BTreeMap;

use forma_kernel::FormaError;
use forma_layout::Size;

use crate::platform::PlatformCapabilities;
use crate::surface::{ShellEvent, Surface, WindowId, WindowSpec};

struct HeadlessWindow {
    title: String,
    scale_factor: f32,
    size: Size<f32>,
    focused: bool,
    open: bool,
}

/// 无头表面实现(确定性、零 OS 依赖)。
#[derive(Default)]
pub struct HeadlessShell {
    next_id: u64,
    windows: BTreeMap<u64, HeadlessWindow>,
    queue: Vec<ShellEvent>,
    redraw_requests: Vec<WindowId>,
}

impl HeadlessShell {
    /// 空壳层(无窗口、无事件)。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 注入一个壳层事件(测试/回放脚本用;不检查窗口是否存在)。
    pub fn push_event(&mut self, event: ShellEvent) {
        self.queue.push(event);
    }

    /// 排空累计的重绘请求(宿主驱动 P6 的时机列表)。
    #[must_use]
    pub fn drain_redraw_requests(&mut self) -> Vec<WindowId> {
        std::mem::take(&mut self.redraw_requests)
    }

    /// 当前窗口数(含已关闭但未移除的窗口句柄)。
    #[must_use]
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    fn window_mut(&mut self, id: WindowId) -> Result<&mut HeadlessWindow, FormaError> {
        self.windows
            .get_mut(&id.0)
            .ok_or_else(|| invalid(format!("unknown window {:?}", id)))
    }
}

impl Surface for HeadlessShell {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if spec.width == 0 || spec.height == 0 {
            return Err(invalid("window size must be non-zero"));
        }
        let id = WindowId(self.next_id);
        self.next_id += 1;
        self.windows.insert(
            id.0,
            HeadlessWindow {
                title: spec.title.clone(),
                scale_factor: spec.scale_factor,
                size: spec.size(),
                focused: true,
                open: true,
            },
        );
        self.queue.push(ShellEvent::Opened { id });
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.queue)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        let window = self.window_mut(id)?;
        window.open = false;
        window.focused = false;
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        self.window_mut(id)?.title = title.into();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if !self.is_open(id) {
            return Err(invalid(format!("window {:?} is closed", id)));
        }
        self.redraw_requests.push(id);
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|window| window.size)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|window| window.scale_factor)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows
            .get(&id.0)
            .map(|window| window.open)
            .unwrap_or(false)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::MULTI_WINDOW | PlatformCapabilities::IME
    }
}

fn invalid(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn open_returns_increasing_ids_and_records_size() {
        let mut shell = HeadlessShell::new();
        let first = shell.open(&WindowSpec::new("a", 480, 320)).unwrap();
        let second = shell.open(&WindowSpec::new("b", 800, 600)).unwrap();
        assert_eq!(first, WindowId(0));
        assert_eq!(second, WindowId(1));
        assert_eq!(shell.size(first).unwrap().width, 480.0);
        assert_eq!(shell.size(second).unwrap().height, 600.0);
        assert_eq!(shell.window_count(), 2);
    }

    #[test]
    fn zero_size_window_is_rejected() {
        let mut shell = HeadlessShell::new();
        assert!(shell.open(&WindowSpec::new("bad", 0, 320)).is_err());
    }

    #[test]
    fn poll_drains_queued_events_in_order() {
        let mut shell = HeadlessShell::new();
        let id = shell.open(&WindowSpec::new("a", 480, 320)).unwrap();
        shell.push_event(ShellEvent::Resized {
            id,
            width: 640,
            height: 480,
            scale_factor: 2.0,
        });
        shell.push_event(ShellEvent::CloseRequested { id });
        let events = shell.poll();
        assert_eq!(events.len(), 3);
        assert!(matches!(events[0], ShellEvent::Opened { .. }));
        assert!(matches!(
            events[1],
            ShellEvent::Resized {
                width: 640,
                height: 480,
                ..
            }
        ));
        assert!(matches!(events[2], ShellEvent::CloseRequested { .. }));
        assert!(shell.poll().is_empty());
    }

    #[test]
    fn close_is_idempotent_and_blocks_redraw() {
        let mut shell = HeadlessShell::new();
        let id = shell.open(&WindowSpec::new("a", 480, 320)).unwrap();
        shell.close(id).unwrap();
        shell.close(id).unwrap();
        assert!(!shell.is_open(id));
        assert!(shell.request_redraw(id).is_err());
    }

    #[test]
    fn redraw_requests_are_accumulated_and_drained() {
        let mut shell = HeadlessShell::new();
        let id = shell.open(&WindowSpec::new("a", 480, 320)).unwrap();
        shell.request_redraw(id).unwrap();
        shell.request_redraw(id).unwrap();
        assert_eq!(shell.drain_redraw_requests(), vec![id, id]);
        assert!(shell.drain_redraw_requests().is_empty());
    }
}
