//! 宿主全平台可测的 Web 剪贴板与拖放纯安全状态机（零 `unsafe`；`SPEC-V4-04-R2`）。

use forma_kernel::{ClipboardPayload, DragDropEvent, FormaError, MAX_CLIPBOARD_FILE_URIS};

use crate::common::clipboard_codec::{parse_uri_list_uris, percent_encode_component};
use crate::common::drag_drop::DragDropTracker;

/// 将 Web `drop` 提供的 `text/uri-list` 或 `File.name` 列表规范化为合法 URI 条目。
///
/// 浏览器安全沙箱隐藏本地绝对路径：存在真实 `text/uri-list` 时保留原 URI；
/// 否则使用百分号编码的 `file-name:<name>`（绝不伪造 `file:///...`）。
///
/// # Errors
/// URI 列表超限、非法 UTF-8 或含控制字符时返回 [`FormaError::InvalidOperation`]。
pub fn normalize_web_drop_uris(
    uri_list: Option<&str>,
    file_names: &[String],
) -> Result<Vec<String>, FormaError> {
    if let Some(raw) = uri_list {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return parse_uri_list_uris(raw.as_bytes());
        }
    }
    let mut out = Vec::with_capacity(file_names.len().min(MAX_CLIPBOARD_FILE_URIS));
    for name in file_names {
        if out.len() >= MAX_CLIPBOARD_FILE_URIS {
            return Err(FormaError::InvalidOperation {
                reason: format!("web drop file count exceeds {MAX_CLIPBOARD_FILE_URIS}"),
            });
        }
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(FormaError::InvalidOperation {
                reason: "invalid web drop file name".to_owned(),
            });
        }
        out.push(format!("file-name:{}", percent_encode_component(name)));
    }
    Ok(out)
}

/// Web 富剪贴板缓存与跨应用拖放状态机（`Enter -> Over* -> (Drop | Leave)`）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebClipboardDndState {
    authorized: bool,
    cached: Option<ClipboardPayload>,
    tracker: DragDropTracker,
}

impl WebClipboardDndState {
    /// 构造指定剪贴板授权状态的状态机。
    #[must_use]
    pub const fn new(authorized: bool) -> Self {
        Self {
            authorized,
            cached: None,
            tracker: DragDropTracker::new(),
        }
    }

    /// 设置剪贴板授权状态。
    pub fn set_authorized(&mut self, authorized: bool) {
        self.authorized = authorized;
    }

    /// 当前是否授权访问剪贴板。
    #[must_use]
    pub const fn is_authorized(&self) -> bool {
        self.authorized
    }

    /// 校验并缓存最近一次读到的剪贴板载荷（未授权时拒绝缓存写入）。
    ///
    /// # Errors
    /// 未授权返回 [`FormaError::CapabilityDenied`]；载荷非法返回 [`FormaError::InvalidOperation`]。
    pub fn cache_payload(&mut self, payload: Option<ClipboardPayload>) -> Result<(), FormaError> {
        if !self.authorized {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "web clipboard denied for unauthorized context",
            ));
        }
        if let Some(ref p) = payload {
            p.validate()?;
        }
        self.cached = payload;
        Ok(())
    }

    /// 读取已缓存的剪贴板载荷（未授权恒返回 `None`）。
    #[must_use]
    pub fn read_cached_payload(&self) -> Option<ClipboardPayload> {
        self.authorized.then(|| self.cached.clone()).flatten()
    }

    /// 校验写入权限与载荷合法性（供异步 `navigator.clipboard.write` 前置调用）。
    ///
    /// # Errors
    /// 未授权返回 [`FormaError::CapabilityDenied`]；载荷非法返回 [`FormaError::InvalidOperation`]。
    pub fn prepare_write_payload(&self, payload: &ClipboardPayload) -> Result<(), FormaError> {
        crate::guard_clipboard_payload_write(self.authorized, payload)
    }

    /// 处理 `dragenter` 事件。
    ///
    /// # Errors
    /// 坐标或条目非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_drag_enter(&mut self, items: Vec<String>, x: f32, y: f32) -> Result<(), FormaError> {
        self.tracker.push(DragDropEvent::Enter(items, x, y))
    }

    /// 处理 `dragover` 事件。
    ///
    /// # Errors
    /// 坐标非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_drag_over(&mut self, x: f32, y: f32) -> Result<(), FormaError> {
        self.tracker.push(DragDropEvent::Over(x, y))
    }

    /// 处理 `dragleave` 事件。
    pub fn on_drag_leave(&mut self) {
        let _ = self.tracker.push(DragDropEvent::Leave);
    }

    /// 处理同步 `drop` 事件。因浏览器 `File.arrayBuffer()` 为异步 API，同步投递 `image_rgba` 恒为 `None`。
    ///
    /// # Errors
    /// 坐标或载荷校验失败时返回 [`FormaError::InvalidOperation`]。
    pub fn on_drag_drop(
        &mut self,
        raw_text: Option<String>,
        raw_html: Option<String>,
        raw_uri_list: Option<&str>,
        raw_file_names: &[String],
        x: f32,
        y: f32,
    ) -> Result<(), FormaError> {
        let file_uris = normalize_web_drop_uris(raw_uri_list, raw_file_names)?;
        let payload = ClipboardPayload {
            plain_text: raw_text.filter(|s| !s.is_empty()),
            html: raw_html.filter(|s| !s.is_empty()),
            image_rgba: None,
            file_uris,
        };
        if payload.is_empty() {
            let _ = self.tracker.push(DragDropEvent::Leave);
            return Ok(());
        }
        self.tracker.push(DragDropEvent::Drop(payload, x, y))
    }

    /// 排空全部待消费拖放事件。
    pub fn drain_drag_drop_events(&mut self) -> Vec<DragDropEvent> {
        self.tracker.drain()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{ClipboardPayload, DragDropEvent, FormaError, MAX_CLIPBOARD_BYTES};

    use super::{WebClipboardDndState, normalize_web_drop_uris};

    #[test]
    fn web_clipboard_payload_text_html_image_roundtrip() {
        let mut st = WebClipboardDndState::new(false);
        let payload = ClipboardPayload {
            plain_text: Some("web hello".to_owned()),
            html: Some("<b>web</b>".to_owned()),
            ..ClipboardPayload::default()
        };
        assert_eq!(st.read_cached_payload(), None);
        assert!(matches!(
            st.cache_payload(Some(payload.clone())),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            st.prepare_write_payload(&payload),
            Err(FormaError::CapabilityDenied { .. })
        ));

        st.set_authorized(true);
        st.cache_payload(Some(payload.clone())).unwrap();
        assert_eq!(st.read_cached_payload(), Some(payload.clone()));
        assert!(st.prepare_write_payload(&payload).is_ok());

        let oversized = ClipboardPayload::from_plain_text("x".repeat(MAX_CLIPBOARD_BYTES + 1));
        assert!(matches!(
            st.cache_payload(Some(oversized.clone())),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            st.prepare_write_payload(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));

        assert_eq!(
            normalize_web_drop_uris(
                Some("file:///tmp/real.txt\r\n# comment\r\n"),
                &["ignored.txt".to_owned()]
            )
            .unwrap(),
            vec!["file:///tmp/real.txt".to_owned()]
        );
        assert_eq!(
            normalize_web_drop_uris(None, &["a b.png".to_owned()]).unwrap(),
            vec!["file-name:a%20b.png".to_owned()]
        );
    }

    #[test]
    fn web_drag_drop_event_sequence_delivers_uris() {
        let mut st = WebClipboardDndState::new(true);
        st.on_drag_enter(vec!["text/uri-list".to_owned()], 10.0, 20.0)
            .unwrap();
        st.on_drag_over(30.0, 40.0).unwrap();
        st.on_drag_drop(
            Some("hi".to_owned()),
            Some("<i>hi</i>".to_owned()),
            None,
            &["photo 1.png".to_owned()],
            30.0,
            40.0,
        )
        .unwrap();
        let events = st.drain_drag_drop_events();
        assert_eq!(events.len(), 3);
        assert!(
            matches!(&events[0], DragDropEvent::Enter(m, 10.0, 20.0) if m == &vec!["text/uri-list".to_owned()])
        );
        assert!(matches!(&events[1], DragDropEvent::Over(30.0, 40.0)));
        assert!(matches!(
            &events[2],
            DragDropEvent::Drop(p, 30.0, 40.0)
                if p.image_rgba.is_none()
                    && p.plain_text.as_deref() == Some("hi")
                    && p.html.as_deref() == Some("<i>hi</i>")
                    && p.file_uris == vec!["file-name:photo%201.png".to_owned()]
        ));

        st.on_drag_enter(vec!["text/plain".to_owned()], 0.0, 0.0)
            .unwrap();
        st.on_drag_leave();
        let leave = st.drain_drag_drop_events();
        assert_eq!(leave.len(), 2);
        assert!(matches!(leave[1], DragDropEvent::Leave));
    }
}
