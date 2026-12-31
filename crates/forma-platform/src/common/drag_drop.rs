//! 跨平台拖放状态机与有界 FIFO 队列（零 `unsafe`；`SPEC-V4-04-R2`）。

use std::collections::VecDeque;

use forma_kernel::{ClipboardPayload, DragDropEvent, FormaError};

/// Validate a clipboard/drag payload against `forma-kernel` SSOT bounds and reject
/// interior NUL bytes in `plain_text`/`html` before crossing C/JNI/Swift boundaries.
pub(crate) fn validate_platform_clipboard_payload(
    payload: &ClipboardPayload,
) -> Result<(), FormaError> {
    payload.validate()?;
    if payload
        .plain_text
        .as_deref()
        .is_some_and(|s| s.contains('\0'))
    {
        return Err(FormaError::InvalidOperation {
            reason: "clipboard plain_text must not contain NUL bytes".to_owned(),
        });
    }
    if payload.html.as_deref().is_some_and(|s| s.contains('\0')) {
        return Err(FormaError::InvalidOperation {
            reason: "clipboard html must not contain NUL bytes".to_owned(),
        });
    }
    Ok(())
}

/// Validate an outbound drag-and-drop payload: enforces `validate_platform_clipboard_payload`
/// and explicitly rejects empty payloads (`SPEC-V5-06-R4`).
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", feature = "linux-wayland"),
        all(unix, feature = "linux-x11"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn validate_outbound_drag_payload(payload: &ClipboardPayload) -> Result<(), FormaError> {
    if payload.is_empty() {
        return Err(FormaError::InvalidOperation {
            reason: "outbound drag payload must not be empty".to_owned(),
        });
    }
    validate_platform_clipboard_payload(payload)
}

/// 单窗口跨应用拖放事件队列上限（防宿主未及时排空时无界增长）。
pub(crate) const MAX_DRAG_DROP_QUEUE: usize = 256;

/// 规范化并缓存跨应用拖放序列（`Enter -> Over* -> (Drop | Leave)`）。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DragDropTracker {
    active: bool,
    queue: VecDeque<DragDropEvent>,
}

#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        target_arch = "wasm32",
        all(target_os = "linux", feature = "linux-wayland"),
        all(unix, feature = "linux-x11"),
        test
    )),
    allow(dead_code)
)]
impl DragDropTracker {
    /// 构造空闲拖放状态机。
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            active: false,
            queue: VecDeque::new(),
        }
    }

    /// 当前是否处于活跃拖放会话。
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn is_active(&self) -> bool {
        self.active
    }

    /// 校验并推入拖放事件；孤立 `Over`/`Drop`/`Leave` 安全忽略，重入 `Enter` 自动补发 `Leave`。
    ///
    /// # Errors
    /// 事件坐标非有限或载荷校验失败时返回 [`FormaError::InvalidOperation`]。
    pub(crate) fn push(&mut self, event: DragDropEvent) -> Result<(), FormaError> {
        event.validate()?;
        match event {
            DragDropEvent::Enter(_, _, _) => {
                if self.active {
                    self.push_bounded(DragDropEvent::Leave);
                }
                self.active = true;
                self.push_bounded(event);
            }
            DragDropEvent::Over(_, _) => {
                if self.active {
                    self.push_bounded(event);
                }
            }
            DragDropEvent::Drop(_, _, _) | DragDropEvent::Leave => {
                if self.active {
                    self.active = false;
                    self.push_bounded(event);
                }
            }
        }
        Ok(())
    }

    /// 排空全部待消费拖放事件。
    pub(crate) fn drain(&mut self) -> Vec<DragDropEvent> {
        self.queue.drain(..).collect()
    }

    fn push_bounded(&mut self, event: DragDropEvent) {
        if self.queue.len() >= MAX_DRAG_DROP_QUEUE {
            let _ = self.queue.pop_front();
        }
        self.queue.push_back(event);
    }
}
