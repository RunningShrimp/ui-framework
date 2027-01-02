//! FormaUI Android `SurfaceView`/`Choreographer` E2E 宿主包装 crate(`cdylib`,ADR-018)。
//!
//! 非 Android 目标编译为空壳,保证 workspace 在 macOS/Linux 宿主上可通过
//! `cargo check --workspace`;Android 目标由 `src/host.rs` 导出 JNI 入口供
//! `com.formaui.e2e.FormaSurfaceView` 驱动。

#![allow(unsafe_code)] // ADR-008/ADR-018:Android JNI 入口包装

#[cfg(target_os = "android")]
mod host;

/// 标记当前编译目标是否为真实 Android E2E 宿主。
pub const E2E_HOST_ENABLED: bool = cfg!(target_os = "android");

#[cfg(any(target_os = "android", test))]
mod session {
    #![forbid(unsafe_code)]

    use forma_design::SafeAreaInsets;
    use forma_kernel::{FormaError, NodeId};
    use forma_platform::SessionEvent;
    use forma_platform::android::AndroidSafeInsets;

    /// Minimum accepted display pixel ratio.
    pub(crate) const MIN_DPR: f32 = forma_platform::android::MIN_ANDROID_DPR;
    /// Maximum accepted display pixel ratio.
    pub(crate) const MAX_DPR: f32 = forma_platform::android::MAX_ANDROID_DPR;
    /// Upper bound for serialized session snapshot payload JSON.
    pub(crate) const MAX_SNAPSHOT_PAYLOAD_BYTES: usize = 128 * 1024;
    /// Upper bound for retained navigation route stack depth.
    pub(crate) const MAX_ROUTE_STACK_DEPTH: usize = 64;
    /// Upper bound for navigation events queued while detached.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) const MAX_PENDING_SESSION_EVENTS: usize = 256;
    /// Upper bound for pending JNI hybrid native-view operations drained per tick.
    pub(crate) const MAX_PENDING_HYBRID_OPS: usize = 256;
    /// Upper bound for pending JNI clipboard / drag-drop operations drained per tick.
    pub(crate) const MAX_PENDING_CLIPBOARD_OPS: usize = 64;
    /// Upper bound for pointers accepted in a single Android `MotionEvent` JNI batch.
    pub(crate) const MAX_MOTION_POINTERS: usize = 32;
    /// Upper bound for queued native input events awaiting `nativeTick` (matches `AndroidSurface`).
    pub(crate) const MAX_PENDING_NATIVE_EVENTS: usize =
        forma_platform::android::MAX_ANDROID_EVENT_QUEUE;
    /// Logical dp per Android `AXIS_VSCROLL` / `AXIS_HSCROLL` wheel notch.
    pub(crate) const ANDROID_SCROLL_STEP_DP: f32 = 48.0;

    /// Append native events into `queue` while keeping `queue.len() <= max_len` (evicting oldest).
    pub(crate) fn push_pending_events_bounded(
        queue: &mut Vec<forma_runtime::native::NativeEvent>,
        incoming: impl IntoIterator<Item = forma_runtime::native::NativeEvent>,
        max_len: usize,
    ) {
        if max_len == 0 {
            queue.clear();
            return;
        }
        queue.extend(incoming);
        if queue.len() > max_len {
            let overflow = queue.len() - max_len;
            queue.drain(..overflow);
        }
    }

    /// Contiguous run of legacy or extended inputs preserving arrival order across event kinds.
    #[derive(Clone, Debug)]
    pub(crate) enum NativeInputBatch {
        Legacy(Vec<forma_runtime::EngineInput>),
        Extended(Vec<forma_runtime::ExtendedEngineInput>),
    }

    /// Split native events into maximal contiguous legacy/extended batches in strict arrival order.
    #[must_use]
    pub(crate) fn split_native_events_chronological(
        events: &[forma_runtime::native::NativeEvent],
    ) -> Vec<NativeInputBatch> {
        use forma_runtime::native::{NativeEvent, extended_input_event, input_event};

        let mut batches: Vec<NativeInputBatch> = Vec::new();
        for ev in events {
            match ev {
                NativeEvent::Pointer { .. }
                | NativeEvent::PointerCancel { .. }
                | NativeEvent::Scroll { .. }
                | NativeEvent::Key { .. } => {
                    if let Some(ext) = extended_input_event(ev) {
                        if let Some(NativeInputBatch::Extended(batch)) = batches.last_mut() {
                            batch.push(ext);
                        } else {
                            batches.push(NativeInputBatch::Extended(vec![ext]));
                        }
                    }
                }
                _ => {
                    if let Some(inp) = input_event(ev) {
                        if let Some(NativeInputBatch::Legacy(batch)) = batches.last_mut() {
                            batch.push(inp);
                        } else {
                            batches.push(NativeInputBatch::Legacy(vec![inp]));
                        }
                    }
                }
            }
        }
        batches
    }

    /// Convert world-logical `ImeCursorRect` into screen-pixel `[x, baseline, lineTop, lineBottom]`.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    #[must_use]
    pub(crate) fn ime_cursor_rect_to_screen(
        rect: forma_runtime::ImeCursorRect,
        metrics: ViewportMetrics,
    ) -> Option<[f32; 4]> {
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.height <= 0.0
        {
            return None;
        }
        let (x, top) = metrics.logical_to_screen(rect.x, rect.y);
        let (_, bottom) = metrics.logical_to_screen(rect.x, rect.y + rect.height);
        let line_top = top as f32;
        let line_bottom = bottom.max(top) as f32;
        Some([x as f32, line_bottom, line_top, line_bottom])
    }

    /// Single-pass wire escaper keeping tab-delimited JNI rows lossless and NUL-free.
    #[must_use]
    pub(crate) fn escape_wire_field(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\0' => out.push_str("\\0"),
                other => out.push(other),
            }
        }
        out
    }

    /// Single-pass state-machine wire unescaper (immune to double-unescape).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn unescape_wire_field(input: &str) -> Option<String> {
        let mut out = String::with_capacity(input.len());
        let mut escaped = false;
        for ch in input.chars() {
            if escaped {
                match ch {
                    '\\' => out.push('\\'),
                    't' => out.push('\t'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    _ => return None,
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                out.push(ch);
            }
        }
        (!escaped).then_some(out)
    }

    /// Validate an Android clipboard payload against `forma-kernel` SSOT bounds, NUL bytes,
    /// and unbridged `image_rgba`.
    pub(crate) fn validate_android_clipboard_payload(
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        payload.validate()?;
        if payload
            .plain_text
            .as_deref()
            .is_some_and(|s| s.contains('\0'))
        {
            return Err(FormaError::InvalidOperation {
                reason: "android clipboard plain_text must not contain NUL bytes".to_owned(),
            });
        }
        if payload.html.as_deref().is_some_and(|s| s.contains('\0')) {
            return Err(FormaError::InvalidOperation {
                reason: "android clipboard html must not contain NUL bytes".to_owned(),
            });
        }
        if payload.image_rgba.is_some() {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "Android ClipData RGBA bitmap encoding not yet bridged",
            ));
        }
        Ok(())
    }

    /// Queued clipboard / drag-drop operation drained by `FormaSurfaceView.nativeDrainClipboardOps`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum AndroidClipboardOp {
        WriteClipboard(forma_kernel::ClipboardPayload),
        StartDragDrop(forma_kernel::ClipboardPayload),
    }

    fn format_clipboard_op(op: &AndroidClipboardOp) -> String {
        let (tag, payload) = match op {
            AndroidClipboardOp::WriteClipboard(p) => ("W", p),
            AndroidClipboardOp::StartDragDrop(p) => ("D", p),
        };
        let (has_plain, plain) = match payload.plain_text.as_deref() {
            Some(s) => ("1", escape_wire_field(s)),
            None => ("0", String::new()),
        };
        let (has_html, html) = match payload.html.as_deref() {
            Some(s) => ("1", escape_wire_field(s)),
            None => ("0", String::new()),
        };
        let mut row = format!(
            "{tag}\t{has_plain}\t{plain}\t{has_html}\t{html}\t{}",
            payload.file_uris.len()
        );
        for uri in &payload.file_uris {
            row.push('\t');
            row.push_str(&escape_wire_field(uri));
        }
        row
    }

    #[cfg(test)]
    pub(crate) fn decode_clipboard_op_row(
        row: &str,
    ) -> Option<(String, forma_kernel::ClipboardPayload)> {
        let parts: Vec<&str> = row.split('\t').collect();
        if parts.len() < 6 {
            return None;
        }
        let tag = parts[0];
        if tag != "W" && tag != "D" {
            return None;
        }
        let plain_text = match parts[1] {
            "0" => None,
            "1" => Some(unescape_wire_field(parts[2])?),
            _ => return None,
        };
        let html = match parts[3] {
            "0" => None,
            "1" => Some(unescape_wire_field(parts[4])?),
            _ => return None,
        };
        let uri_count: usize = parts[5].parse().ok()?;
        if uri_count > forma_kernel::MAX_CLIPBOARD_FILE_URIS || parts.len() != 6 + uri_count {
            return None;
        }
        let mut file_uris = Vec::with_capacity(uri_count);
        for raw in &parts[6..] {
            file_uris.push(unescape_wire_field(raw)?);
        }
        Some((
            tag.to_owned(),
            forma_kernel::ClipboardPayload {
                plain_text,
                html,
                image_rgba: None,
                file_uris,
            },
        ))
    }

    #[derive(Debug, Default)]
    struct ClipboardQueueInner {
        clipboard_synced: bool,
        latest_clipboard: forma_kernel::ClipboardPayload,
        ops: std::collections::VecDeque<AndroidClipboardOp>,
    }

    /// Bounded FIFO queue bridging [`forma_platform::android::AndroidClipboardBridge`]
    /// to `nativeOnClipboardSnapshot` and `nativeDrainClipboardOps`.
    #[derive(Debug, Default)]
    pub(crate) struct HostClipboardQueueBridge {
        inner: std::sync::Mutex<ClipboardQueueInner>,
    }

    impl HostClipboardQueueBridge {
        #[must_use]
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn update_snapshot(
            &self,
            payload: forma_kernel::ClipboardPayload,
        ) -> Result<(), FormaError> {
            validate_android_clipboard_payload(&payload)?;
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.latest_clipboard = payload;
            guard.clipboard_synced = true;
            Ok(())
        }

        fn push_op(&self, op: AndroidClipboardOp) -> Result<(), FormaError> {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.ops.len() >= MAX_PENDING_CLIPBOARD_OPS {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "android clipboard op queue reached capacity ({MAX_PENDING_CLIPBOARD_OPS})"
                    ),
                });
            }
            guard.ops.push_back(op);
            Ok(())
        }

        #[must_use]
        pub(crate) fn drain_formatted(&self) -> Vec<String> {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .ops
                .drain(..)
                .map(|op| format_clipboard_op(&op))
                .collect()
        }

        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        pub(crate) fn clear(&self) {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.ops.clear();
            guard.clipboard_synced = false;
            guard.latest_clipboard = forma_kernel::ClipboardPayload::default();
        }
    }

    impl forma_platform::android::AndroidClipboardBridge for HostClipboardQueueBridge {
        fn read_clipboard(&self) -> Result<forma_kernel::ClipboardPayload, FormaError> {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !guard.clipboard_synced {
                return Err(forma_runtime::capability_denied(
                    "clipboard",
                    "Android clipboard snapshot not yet synced",
                ));
            }
            Ok(guard.latest_clipboard.clone())
        }

        fn write_clipboard(
            &self,
            payload: &forma_kernel::ClipboardPayload,
        ) -> Result<(), FormaError> {
            validate_android_clipboard_payload(payload)?;
            self.push_op(AndroidClipboardOp::WriteClipboard(payload.clone()))
        }

        fn start_drag_drop(
            &self,
            payload: &forma_kernel::ClipboardPayload,
        ) -> Result<(), FormaError> {
            validate_android_clipboard_payload(payload)?;
            if payload.is_empty() {
                return Err(FormaError::InvalidOperation {
                    reason: "cannot start Android drag-drop with empty payload".to_owned(),
                });
            }
            if payload
                .file_uris
                .iter()
                .any(|u| u.trim().to_ascii_lowercase().starts_with("file:"))
            {
                return Err(FormaError::InvalidOperation {
                    reason: "Android drag-drop rejects file: URIs (use content://)".to_owned(),
                });
            }
            self.push_op(AndroidClipboardOp::StartDragDrop(payload.clone()))
        }
    }

    /// Queued hybrid native-view operation drained by `FormaSurfaceView.nativeDrainHybridOps`.
    #[derive(Clone, Debug, PartialEq)]
    pub(crate) enum AndroidHybridOp {
        Create {
            view_id: forma_kernel::NativeViewId,
            kind: forma_platform::android::hybrid::AndroidNativeViewKind,
            geom: forma_platform::android::hybrid::AndroidHybridGeometry,
        },
        Update {
            view_id: forma_kernel::NativeViewId,
            geom: forma_platform::android::hybrid::AndroidHybridGeometry,
        },
        Destroy {
            view_id: forma_kernel::NativeViewId,
        },
    }

    /// Pack a `NativeViewId` into a positive signed-Java-`long`-safe `u64` (`index <= i32::MAX`).
    ///
    /// Capping `index <= i32::MAX` keeps bit 63 clear so API 24+ `Long.parseLong` never throws
    /// without requiring API 26+ `Long.parseUnsignedLong`.
    fn pack_android_view_id(view_id: forma_kernel::NativeViewId) -> Result<u64, FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        if view_id.index > i32::MAX as u32 {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "android hybrid view_id index {} exceeds i32::MAX",
                    view_id.index
                ),
            });
        }
        Ok(forma_platform::hybrid::pack_native_view_id(view_id))
    }

    /// Encode one [`AndroidHybridOp`] into a tab-delimited JNI transport row.
    pub(crate) fn format_hybrid_op(op: &AndroidHybridOp) -> Result<String, FormaError> {
        match op {
            AndroidHybridOp::Create {
                view_id,
                kind,
                geom,
            } => {
                let id = pack_android_view_id(*view_id)?;
                Ok(format!(
                    "C\t{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    *kind as u8,
                    geom.visible_rect.x,
                    geom.visible_rect.y,
                    geom.visible_rect.width,
                    geom.visible_rect.height,
                    geom.corner_radius,
                    geom.z_order,
                    u8::from(geom.hidden),
                ))
            }
            AndroidHybridOp::Update { view_id, geom } => {
                let id = pack_android_view_id(*view_id)?;
                Ok(format!(
                    "U\t{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    geom.visible_rect.x,
                    geom.visible_rect.y,
                    geom.visible_rect.width,
                    geom.visible_rect.height,
                    geom.corner_radius,
                    geom.z_order,
                    u8::from(geom.hidden),
                ))
            }
            AndroidHybridOp::Destroy { view_id } => {
                let id = pack_android_view_id(*view_id)?;
                Ok(format!("D\t{id}"))
            }
        }
    }

    /// Bounded FIFO queue bridging [`forma_platform::android::hybrid::AndroidHybridJniBridge`]
    /// to `nativeDrainHybridOps` (reuses verified `jni::build_string_array` slots).
    #[derive(Debug, Default)]
    pub(crate) struct HostHybridQueueBridge {
        ops: std::sync::Mutex<std::collections::VecDeque<AndroidHybridOp>>,
    }

    impl HostHybridQueueBridge {
        #[must_use]
        pub(crate) fn new() -> Self {
            Self::default()
        }

        fn push_op(&self, op: AndroidHybridOp) -> Result<(), FormaError> {
            // Validate ID before enqueue so rejected ops never consume queue capacity.
            let _ = format_hybrid_op(&op)?;
            let mut guard = self
                .ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.len() >= MAX_PENDING_HYBRID_OPS {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "android hybrid op queue reached capacity ({MAX_PENDING_HYBRID_OPS})"
                    ),
                });
            }
            guard.push_back(op);
            Ok(())
        }

        #[must_use]
        pub(crate) fn drain_formatted(&self) -> Vec<String> {
            let mut guard = self
                .ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .drain(..)
                .filter_map(|op| format_hybrid_op(&op).ok())
                .collect()
        }

        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        pub(crate) fn clear(&self) {
            let mut guard = self
                .ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clear();
        }
    }

    impl forma_platform::android::hybrid::AndroidHybridJniBridge for HostHybridQueueBridge {
        fn create_view(
            &self,
            view_id: forma_kernel::NativeViewId,
            kind: forma_platform::android::hybrid::AndroidNativeViewKind,
            geom: &forma_platform::android::hybrid::AndroidHybridGeometry,
        ) -> Result<(), FormaError> {
            self.push_op(AndroidHybridOp::Create {
                view_id,
                kind,
                geom: geom.clone(),
            })
        }

        fn update_view(
            &self,
            view_id: forma_kernel::NativeViewId,
            geom: &forma_platform::android::hybrid::AndroidHybridGeometry,
        ) -> Result<(), FormaError> {
            self.push_op(AndroidHybridOp::Update {
                view_id,
                geom: geom.clone(),
            })
        }

        fn destroy_view(&self, view_id: forma_kernel::NativeViewId) -> Result<(), FormaError> {
            self.push_op(AndroidHybridOp::Destroy { view_id })
        }
    }

    /// Clamp a valid positive DPR into `[MIN_DPR, MAX_DPR]`; map non-finite/`<= 0` to `1.0`.
    #[must_use]
    pub(crate) fn sanitize_dpr(dpr: f32) -> f32 {
        forma_platform::android::sanitize_display_density(dpr)
    }

    /// Map a resolved [`forma_runtime::ThemeAppearance`] to [`forma_workbench::ThemeMode`].
    ///
    /// High contrast (`High` / `ForcedColors`) takes precedence over `Dark` / `Light`.
    #[must_use]
    pub(crate) const fn theme_mode_from_appearance(
        appearance: forma_runtime::ThemeAppearance,
    ) -> forma_workbench::ThemeMode {
        use forma_kernel::{ColorScheme, ContrastMode};
        use forma_workbench::ThemeMode;
        if matches!(
            appearance.contrast,
            ContrastMode::High | ContrastMode::ForcedColors
        ) {
            ThemeMode::HighContrast
        } else if matches!(appearance.scheme, ColorScheme::Dark) {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    /// Apply drained Android environment events onto `theme_provider`, `last_dynamic_accent`, and `app`.
    ///
    /// Returns `Ok(true)` iff theme appearance, reduced-motion, or dynamic accent changed.
    pub(crate) fn apply_android_env_to_app(
        theme_provider: &mut forma_runtime::ThemeProvider,
        last_dynamic_accent: &mut Option<[u8; 4]>,
        app: &mut forma_workbench::WorkbenchApp,
        events: &[forma_platform::android::AndroidEnvironmentEvent],
    ) -> Result<bool, FormaError> {
        use forma_platform::android::{AndroidEnvironmentEvent, apply_android_environment_events};

        if events.is_empty() {
            return Ok(false);
        }
        let mut next_accent = *last_dynamic_accent;
        for ev in events {
            if let AndroidEnvironmentEvent::DynamicAccentChanged([r, g, b, _]) = *ev {
                next_accent = Some([r, g, b, 255]);
            }
        }
        let accent_changed = next_accent != *last_dynamic_accent;
        *last_dynamic_accent = next_accent;
        let appearance_changed = apply_android_environment_events(theme_provider, events);
        if !appearance_changed && !accent_changed {
            return Ok(false);
        }
        let appearance = theme_provider.appearance();
        app.apply_os_appearance(
            theme_mode_from_appearance(appearance),
            appearance.reduced_motion,
            *last_dynamic_accent,
        )?;
        Ok(true)
    }

    fn android_modifiers(meta_state: i32) -> forma_kernel::Modifiers {
        forma_kernel::Modifiers {
            shift: (meta_state & 1) != 0,
            alt: (meta_state & 2) != 0,
            ctrl: (meta_state & 0x1000) != 0,
            meta: (meta_state & 0x1_0000) != 0,
        }
    }

    /// Translate validated Android multi-pointer JNI arrays into lossless [`forma_runtime::native::NativeEvent`]s.
    ///
    /// Rejects zero-length, oversized (`> MAX_MOTION_POINTERS`), or mismatched-length arrays and skips non-finite coordinates.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub(crate) fn translate_android_motion_samples(
        window_id: forma_runtime::WindowId,
        action: i32,
        pointer_ids: &[i32],
        tool_types: &[i32],
        xs: &[f32],
        ys: &[f32],
        pressures: &[f32],
        tilts: &[f32],
        orientations: &[f32],
        meta_state: i32,
        metrics: ViewportMetrics,
    ) -> Vec<forma_runtime::native::NativeEvent> {
        use forma_kernel::{EventType, MouseButton, PointerKind, PointerSample};
        use forma_runtime::native::NativeEvent;

        let count = pointer_ids.len();
        if count == 0
            || count > MAX_MOTION_POINTERS
            || tool_types.len() != count
            || xs.len() != count
            || ys.len() != count
            || pressures.len() != count
            || tilts.len() != count
            || orientations.len() != count
        {
            return Vec::new();
        }
        let modifiers = android_modifiers(meta_state);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let pointer_id = pointer_ids[i].max(0) as u32;
            if action == 3 {
                out.push(NativeEvent::PointerCancel {
                    id: window_id,
                    pointer_id,
                });
                continue;
            }
            let (ev_type, is_hover) = match action {
                0 => (EventType::PointerDown, false),
                1 => (EventType::PointerMove, false),
                2 => (EventType::PointerUp, false),
                4 => (EventType::PointerMove, true),
                _ => return Vec::new(),
            };
            let (raw_x, raw_y) = (xs[i], ys[i]);
            if !raw_x.is_finite() || !raw_y.is_finite() {
                continue;
            }
            let (x, y) = metrics.screen_to_logical(raw_x, raw_y);
            let kind = match tool_types[i] {
                2 | 4 => PointerKind::Pen,
                3 => PointerKind::Mouse,
                _ => PointerKind::Touch,
            };
            let tilt_deg = if tilts[i].is_finite() {
                tilts[i].to_degrees()
            } else {
                0.0
            };
            let orient_rad = orientations[i];
            let (sin_o, cos_o, twist) = if orient_rad.is_finite() {
                (orient_rad.sin(), orient_rad.cos(), orient_rad.to_degrees())
            } else {
                (0.0, 1.0, 0.0)
            };
            let sample = PointerSample {
                pointer_id,
                kind,
                button: if matches!(ev_type, EventType::PointerMove) || pointer_id != 0 {
                    None
                } else {
                    Some(MouseButton::Primary)
                },
                buttons_mask: if matches!(ev_type, EventType::PointerUp) || is_hover {
                    0
                } else {
                    0x01
                },
                x,
                y,
                pressure: if is_hover { 0.0 } else { pressures[i] },
                tilt_x: tilt_deg * sin_o,
                tilt_y: tilt_deg * cos_o,
                twist,
            }
            .sanitized();
            out.push(NativeEvent::Pointer {
                id: window_id,
                event_type: ev_type,
                sample,
                modifiers,
            });
        }
        out
    }

    /// Translate Android `ACTION_SCROLL` axes into a canonical [`forma_runtime::native::NativeEvent::Scroll`].
    ///
    /// Negates `AXIS_VSCROLL` so `+dy` scrolls down (matching DOM `WheelEvent` / `ScrollDelta`).
    #[must_use]
    pub(crate) fn translate_android_scroll(
        window_id: forma_runtime::WindowId,
        raw_x: f32,
        raw_y: f32,
        hscroll: f32,
        vscroll: f32,
        meta_state: i32,
        metrics: ViewportMetrics,
    ) -> Option<forma_runtime::native::NativeEvent> {
        use forma_kernel::{ScrollDelta, ScrollPhase};
        use forma_runtime::native::NativeEvent;

        if !raw_x.is_finite() || !raw_y.is_finite() || !hscroll.is_finite() || !vscroll.is_finite()
        {
            return None;
        }
        let dx = hscroll * ANDROID_SCROLL_STEP_DP;
        let dy = -vscroll * ANDROID_SCROLL_STEP_DP;
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return None;
        }
        let (x, y) = metrics.screen_to_logical(raw_x, raw_y);
        Some(NativeEvent::Scroll {
            id: window_id,
            x,
            y,
            delta: ScrollDelta {
                dx,
                dy,
                phase: ScrollPhase::Update,
            },
            modifiers: android_modifiers(meta_state),
        })
    }

    /// Rebuild `WorkbenchApp` for `hash` while preserving live surface, navigation, and OS theme.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebuild_app_for_route(
        hash: &str,
        metrics: ViewportMetrics,
        live_safe_area: SafeAreaInsets,
        live_fold_posture: forma_kernel::FoldPosture,
        prev_tab: usize,
        prev_palette: bool,
        prev_search: &str,
        appearance: forma_runtime::ThemeAppearance,
        last_dynamic_accent: Option<[u8; 4]>,
    ) -> Result<forma_workbench::WorkbenchApp, FormaError> {
        let mut next_app = forma_workbench::WorkbenchApp::from_router_hash(
            hash,
            metrics.logical_width,
            metrics.logical_height,
        )?;
        next_app.set_surface_scale(metrics.render_width, metrics.render_height, metrics.dpr)?;
        next_app.set_safe_area(live_safe_area)?;
        next_app.set_fold_posture(live_fold_posture)?;
        next_app.apply_os_appearance(
            theme_mode_from_appearance(appearance),
            appearance.reduced_motion,
            last_dynamic_accent,
        )?;
        next_app.set_mobile_tab(prev_tab)?;
        if next_app.command_palette_open() != prev_palette {
            next_app.toggle_command_palette()?;
        }
        if !prev_search.is_empty() {
            next_app.set_search_query(prev_search)?;
        }
        Ok(next_app)
    }

    /// Physical display, logical dp viewport, and native framebuffer dimensions.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct ViewportMetrics {
        pub(crate) display_width: u32,
        pub(crate) display_height: u32,
        pub(crate) logical_width: u32,
        pub(crate) logical_height: u32,
        pub(crate) render_width: u32,
        pub(crate) render_height: u32,
        pub(crate) dpr: f32,
    }

    impl ViewportMetrics {
        /// Compute native 1:1 physical framebuffer dimensions directly from display px and DPR.
        #[must_use]
        pub(crate) fn from_display_and_dpr(
            display_width: u32,
            display_height: u32,
            dpr: f32,
        ) -> Self {
            let eff_dpr = sanitize_dpr(dpr);
            let dw = display_width.clamp(1, u32::from(u16::MAX));
            let dh = display_height.clamp(1, u32::from(u16::MAX));
            let logical_width = (f64::from(dw) / f64::from(eff_dpr))
                .round()
                .clamp(1.0, f64::from(u16::MAX)) as u32;
            let logical_height = (f64::from(dh) / f64::from(eff_dpr))
                .round()
                .clamp(1.0, f64::from(u16::MAX)) as u32;
            Self {
                display_width: dw,
                display_height: dh,
                logical_width,
                logical_height,
                render_width: dw,
                render_height: dh,
                dpr: eff_dpr,
            }
        }

        /// Compute native physical framebuffer dimensions from logical dp viewport and DPR.
        #[cfg_attr(not(test), allow(dead_code))]
        #[must_use]
        pub(crate) fn from_logical_viewport(viewport_w: f32, viewport_h: f32, dpr: f32) -> Self {
            let eff_dpr = sanitize_dpr(dpr);
            let vw = if viewport_w.is_finite() && viewport_w > 0.0 {
                f64::from(viewport_w)
            } else {
                1.0
            };
            let vh = if viewport_h.is_finite() && viewport_h > 0.0 {
                f64::from(viewport_h)
            } else {
                1.0
            };
            let rw = (vw * f64::from(eff_dpr))
                .round()
                .clamp(1.0, f64::from(u16::MAX)) as u32;
            let rh = (vh * f64::from(eff_dpr))
                .round()
                .clamp(1.0, f64::from(u16::MAX)) as u32;
            let logical_width = vw.round().clamp(1.0, f64::from(u16::MAX)) as u32;
            let logical_height = vh.round().clamp(1.0, f64::from(u16::MAX)) as u32;
            Self {
                display_width: rw,
                display_height: rh,
                logical_width,
                logical_height,
                render_width: rw,
                render_height: rh,
                dpr: eff_dpr,
            }
        }

        /// Map logical dp coordinates into physical screen pixels.
        #[must_use]
        pub(crate) fn logical_to_screen(self, lx: f32, ly: f32) -> (i32, i32) {
            let lw = self.logical_width.max(1) as f32;
            let lh = self.logical_height.max(1) as f32;
            let sx = (lx * (self.display_width as f32 / lw)).round() as i32;
            let sy = (ly * (self.display_height as f32 / lh)).round() as i32;
            (sx, sy)
        }

        /// Map physical screen pixels into logical dp coordinates.
        #[must_use]
        pub(crate) fn screen_to_logical(self, sx: f32, sy: f32) -> (f32, f32) {
            let dw = self.display_width.max(1) as f32;
            let dh = self.display_height.max(1) as f32;
            let lw = self.logical_width.max(1) as f32;
            let lh = self.logical_height.max(1) as f32;
            (sx * (lw / dw), sy * (lh / dh))
        }

        /// Align cached logical size to the live app dimensions (e.g. `min 320` clamp).
        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        #[must_use]
        pub(crate) fn with_app_logical_size(mut self, logical_w: u32, logical_h: u32) -> Self {
            self.logical_width = logical_w.max(1);
            self.logical_height = logical_h.max(1);
            self
        }
    }

    /// Convert live Android safe-area insets into [`SafeAreaInsets`] (zero when absent).
    #[must_use]
    pub(crate) fn safe_area_from_android(insets: Option<AndroidSafeInsets>) -> SafeAreaInsets {
        match insets {
            Some(i) => SafeAreaInsets {
                top: i.top,
                right: i.right,
                bottom: i.bottom,
                left: i.left,
            },
            None => SafeAreaInsets::zero(),
        }
    }

    /// Validate and normalize raw JNI fold posture scalars (`0=Unknown,1=Flat,2=HalfOpened,3=Closed`).
    #[must_use]
    pub(crate) fn fold_posture_from_jni(
        is_foldable: bool,
        state: i32,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) -> Option<forma_kernel::FoldPosture> {
        let fold_state = match state {
            0 => forma_kernel::FoldState::Unknown,
            1 => forma_kernel::FoldState::Flat,
            2 => forma_kernel::FoldState::HalfOpened,
            3 => forma_kernel::FoldState::Closed,
            _ => return None,
        };
        let finite = x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite();
        if !finite || width < 0.0 || height < 0.0 {
            return None;
        }
        let posture = forma_kernel::FoldPosture {
            is_foldable,
            state: fold_state,
            hinge_rect: Some(forma_kernel::Rect {
                x,
                y,
                width,
                height,
            }),
        };
        Some(posture.canonicalized())
    }

    /// Pack a generational [`NodeId`] into a flat `u64` (`index << 32 | generation`).
    #[must_use]
    pub(crate) const fn pack_node_id(node: NodeId) -> u64 {
        ((node.index as u64) << 32) | (node.generation as u64)
    }

    /// Bounded navigation route history preserving root entry at index `0`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct RouteStack {
        entries: Vec<String>,
    }

    impl RouteStack {
        #[must_use]
        pub(crate) fn new(initial: String) -> Self {
            Self {
                entries: vec![initial],
            }
        }

        #[must_use]
        pub(crate) fn depth(&self) -> usize {
            self.entries.len()
        }

        #[cfg_attr(not(test), allow(dead_code))]
        #[must_use]
        pub(crate) fn current(&self) -> Option<String> {
            self.entries.last().cloned()
        }

        pub(crate) fn push_if_changed(&mut self, route: String) {
            if self.entries.last().map(String::as_str) == Some(route.as_str()) {
                return;
            }
            if self.entries.len() >= MAX_ROUTE_STACK_DEPTH && self.entries.len() > 1 {
                // Keep the root route at index 0 while evicting the oldest non-root entry.
                self.entries.remove(1);
            }
            self.entries.push(route);
        }

        pub(crate) fn pop(&mut self) -> Option<String> {
            if self.entries.len() <= 1 {
                return None;
            }
            let _ = self.entries.pop();
            self.entries.last().cloned()
        }

        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        #[must_use]
        pub(crate) fn to_entries(&self) -> Vec<String> {
            self.entries.clone()
        }

        #[cfg_attr(not(target_os = "android"), allow(dead_code))]
        #[must_use]
        pub(crate) fn from_entries(mut entries: Vec<String>, fallback: String) -> Self {
            if entries.is_empty() {
                return Self::new(fallback);
            }
            if entries.len() > MAX_ROUTE_STACK_DEPTH {
                let keep_tail = MAX_ROUTE_STACK_DEPTH.saturating_sub(1);
                let tail_start = entries.len().saturating_sub(keep_tail);
                let mut trimmed = Vec::with_capacity(MAX_ROUTE_STACK_DEPTH);
                let mut iter = entries.into_iter();
                if let Some(root) = iter.next() {
                    trimmed.push(root);
                }
                trimmed.extend(iter.skip(tail_start.saturating_sub(1)));
                trimmed.truncate(MAX_ROUTE_STACK_DEPTH);
                entries = trimmed;
            }
            Self { entries }
        }
    }

    /// Apply a platform [`SessionEvent`] to the active [`RouteStack`].
    pub(crate) fn apply_session_event(
        stack: &mut RouteStack,
        event: SessionEvent,
    ) -> Option<String> {
        match event {
            SessionEvent::NavigateBack => stack.pop(),
        }
    }

    /// Serialized Android host UI payload carried in `SessionStateSnapshot::payload_json`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct HostPayload {
        pub(crate) mobile_tab: usize,
        pub(crate) command_palette_open: bool,
        pub(crate) search_query: String,
        pub(crate) route_stack: Vec<String>,
    }

    impl HostPayload {
        /// Encode as bounded RFC 8259 JSON without silently truncating.
        pub(crate) fn encode_json(&self) -> Result<String, FormaError> {
            let mut out = String::new();
            out.push_str(r#"{"mobile_tab":"#);
            out.push_str(&self.mobile_tab.min(3).to_string());
            out.push_str(r#","command_palette_open":"#);
            out.push_str(if self.command_palette_open {
                "true"
            } else {
                "false"
            });
            out.push_str(r#","search_query":"#);
            push_json_string(&mut out, &self.search_query);
            out.push_str(r#","route_stack":["#);
            for (idx, route) in self.route_stack.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                push_json_string(&mut out, route);
            }
            out.push_str("]}");
            if out.len() > MAX_SNAPSHOT_PAYLOAD_BYTES {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "session payload {} bytes exceeds limit {MAX_SNAPSHOT_PAYLOAD_BYTES}",
                        out.len()
                    ),
                });
            }
            Ok(out)
        }

        /// Decode strictly bounded RFC 8259 JSON, returning `None` on malformed input or lone surrogates.
        #[must_use]
        pub(crate) fn decode_json(json: &str) -> Option<Self> {
            if json.len() > MAX_SNAPSHOT_PAYLOAD_BYTES {
                return None;
            }
            let mut parser = JsonCursor::new(json);
            parser.skip_ws();
            parser.expect_char('{')?;

            let mut mobile_tab: Option<usize> = None;
            let mut command_palette_open: Option<bool> = None;
            let mut search_query: Option<String> = None;
            let mut route_stack: Option<Vec<String>> = None;

            parser.skip_ws();
            if parser.peek_char() == Some('}') {
                return None;
            }
            loop {
                parser.skip_ws();
                let key = parser.parse_string()?;
                parser.skip_ws();
                parser.expect_char(':')?;
                parser.skip_ws();
                match key.as_str() {
                    "mobile_tab" => {
                        if mobile_tab.is_some() {
                            return None;
                        }
                        mobile_tab = Some(parser.parse_usize()?.min(3));
                    }
                    "command_palette_open" => {
                        if command_palette_open.is_some() {
                            return None;
                        }
                        command_palette_open = Some(parser.parse_bool()?);
                    }
                    "search_query" => {
                        if search_query.is_some() {
                            return None;
                        }
                        search_query = Some(parser.parse_string()?);
                    }
                    "route_stack" => {
                        if route_stack.is_some() {
                            return None;
                        }
                        let stack = parser.parse_string_array()?;
                        if stack.len() > MAX_ROUTE_STACK_DEPTH {
                            return None;
                        }
                        route_stack = Some(stack);
                    }
                    _ => return None,
                }
                parser.skip_ws();
                match parser.next_char()? {
                    ',' => continue,
                    '}' => break,
                    _ => return None,
                }
            }
            parser.skip_ws();
            if parser.peek_char().is_some() {
                return None;
            }
            Some(Self {
                mobile_tab: mobile_tab?,
                command_palette_open: command_palette_open?,
                search_query: search_query?,
                route_stack: route_stack?,
            })
        }
    }

    fn push_json_string(out: &mut String, s: &str) {
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{08}' => out.push_str("\\b"),
                '\u{0C}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 => {
                    let code = c as u32;
                    let hex = b"0123456789abcdef";
                    out.push_str("\\u00");
                    out.push(char::from(hex[((code >> 4) & 0xF) as usize]));
                    out.push(char::from(hex[(code & 0xF) as usize]));
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }

    struct JsonCursor<'a> {
        iter: std::iter::Peekable<std::str::CharIndices<'a>>,
    }

    impl<'a> JsonCursor<'a> {
        fn new(input: &'a str) -> Self {
            Self {
                iter: input.char_indices().peekable(),
            }
        }

        fn peek_char(&mut self) -> Option<char> {
            self.iter.peek().map(|&(_, ch)| ch)
        }

        fn next_char(&mut self) -> Option<char> {
            self.iter.next().map(|(_, ch)| ch)
        }

        fn skip_ws(&mut self) {
            while let Some(ch) = self.peek_char() {
                if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                    let _ = self.next_char();
                } else {
                    break;
                }
            }
        }

        fn expect_char(&mut self, expected: char) -> Option<()> {
            if self.next_char() == Some(expected) {
                Some(())
            } else {
                None
            }
        }

        fn parse_bool(&mut self) -> Option<bool> {
            match self.peek_char()? {
                't' => {
                    for ch in ['t', 'r', 'u', 'e'] {
                        self.expect_char(ch)?;
                    }
                    Some(true)
                }
                'f' => {
                    for ch in ['f', 'a', 'l', 's', 'e'] {
                        self.expect_char(ch)?;
                    }
                    Some(false)
                }
                _ => None,
            }
        }

        fn parse_usize(&mut self) -> Option<usize> {
            let mut value: usize = 0;
            let mut saw_digit = false;
            while let Some(ch) = self.peek_char() {
                if let Some(d) = ch.to_digit(10) {
                    saw_digit = true;
                    value = value.checked_mul(10)?.checked_add(d as usize)?;
                    let _ = self.next_char();
                } else {
                    break;
                }
            }
            saw_digit.then_some(value)
        }

        fn parse_hex4(&mut self) -> Option<u16> {
            let mut val: u16 = 0;
            for _ in 0..4 {
                let d = self.next_char()?.to_digit(16)?;
                val = (val << 4) | (d as u16);
            }
            Some(val)
        }

        fn parse_string(&mut self) -> Option<String> {
            self.expect_char('"')?;
            let mut out = String::new();
            loop {
                let ch = self.next_char()?;
                match ch {
                    '"' => return Some(out),
                    '\\' => match self.next_char()? {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{08}'),
                        'f' => out.push('\u{0C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let unit = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&unit) {
                                // Lone low surrogate is invalid UTF-16/UTF-8.
                                return None;
                            }
                            let decoded = if (0xD800..=0xDBFF).contains(&unit) {
                                self.expect_char('\\')?;
                                self.expect_char('u')?;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return None;
                                }
                                let cp = 0x10000
                                    + (((u32::from(unit) - 0xD800) << 10)
                                        | (u32::from(low) - 0xDC00));
                                char::from_u32(cp)?
                            } else {
                                char::from_u32(u32::from(unit))?
                            };
                            out.push(decoded);
                        }
                        _ => return None,
                    },
                    c if (c as u32) < 0x20 => return None,
                    c => out.push(c),
                }
            }
        }

        fn parse_string_array(&mut self) -> Option<Vec<String>> {
            self.expect_char('[')?;
            let mut items = Vec::new();
            self.skip_ws();
            if self.peek_char() == Some(']') {
                let _ = self.next_char();
                return Some(items);
            }
            loop {
                self.skip_ws();
                items.push(self.parse_string()?);
                self.skip_ws();
                match self.next_char()? {
                    ',' => continue,
                    ']' => return Some(items),
                    _ => return None,
                }
            }
        }
    }
}

#[cfg(any(target_os = "android", test))]
pub(crate) use session::*;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_design::SafeAreaInsets;
    use forma_platform::android::AndroidSafeInsets;
    use forma_platform::{SessionEvent, SessionSnapshotSlot, SessionStateSnapshot};

    use super::*;

    #[test]
    fn android_buffer_matches_native_dpr() {
        let p7 = ViewportMetrics::from_logical_viewport(411.42856, 914.2857, 2.625);
        assert_eq!((p7.render_width, p7.render_height), (1080, 2400));
        assert!(p7.render_width > 540);
        assert_eq!((p7.display_width, p7.display_height), (1080, 2400));

        for (dw, dh, dpr) in [(1080, 2400, 2.625), (1440, 3120, 3.5), (2560, 1600, 2.0)] {
            let m = ViewportMetrics::from_display_and_dpr(dw, dh, dpr);
            assert_eq!((m.render_width, m.render_height), (dw, dh));
            assert_eq!((m.display_width, m.display_height), (dw, dh));
            let (sx, sy) =
                m.logical_to_screen(m.logical_width as f32 * 0.5, m.logical_height as f32 * 0.5);
            let (lx, ly) = m.screen_to_logical(sx as f32, sy as f32);
            assert!((lx - m.logical_width as f32 * 0.5).abs() <= 1.0);
            assert!((ly - m.logical_height as f32 * 0.5).abs() <= 1.0);
        }

        for invalid in [0.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(sanitize_dpr(invalid), 1.0);
        }
        assert_eq!(sanitize_dpr(0.1), MIN_DPR);
        assert_eq!(sanitize_dpr(16.0), MAX_DPR);

        let clamped = ViewportMetrics::from_display_and_dpr(100_000, 100_000, 2.0);
        assert_eq!(
            (clamped.render_width, clamped.render_height),
            (u32::from(u16::MAX), u32::from(u16::MAX))
        );

        let nan_vp = ViewportMetrics::from_logical_viewport(f32::NAN, f32::NEG_INFINITY, 2.0);
        assert_eq!((nan_vp.render_width, nan_vp.render_height), (2, 2));
    }

    #[test]
    fn android_back_invoked_pops_route_stack() {
        let mut stack = RouteStack::new(String::from("#case=buttons-variants"));
        assert_eq!(stack.depth(), 1);
        assert_eq!(stack.current().as_deref(), Some("#case=buttons-variants"));

        stack.push_if_changed(String::from("#case=ergonomic-form-card"));
        assert_eq!(stack.depth(), 2);

        // Adjacent duplicate push must be ignored.
        stack.push_if_changed(String::from("#case=ergonomic-form-card"));
        assert_eq!(stack.depth(), 2);

        let popped = apply_session_event(&mut stack, SessionEvent::NavigateBack);
        assert_eq!(popped.as_deref(), Some("#case=buttons-variants"));
        assert_eq!(stack.depth(), 1);
        assert_eq!(stack.current().as_deref(), Some("#case=buttons-variants"));

        // Root pop is a no-op.
        assert_eq!(
            apply_session_event(&mut stack, SessionEvent::NavigateBack),
            None
        );
        assert_eq!(stack.depth(), 1);

        assert_eq!(safe_area_from_android(None), SafeAreaInsets::zero());
        let live = AndroidSafeInsets::new(48.0, 4.0, 32.0, 0.0).unwrap();
        assert_eq!(
            safe_area_from_android(Some(live)),
            SafeAreaInsets {
                top: 48.0,
                right: 4.0,
                bottom: 32.0,
                left: 0.0,
            }
        );
    }

    #[test]
    fn android_session_payload_and_double_destroy_roundtrip() {
        let payload = HostPayload {
            mobile_tab: 3,
            command_palette_open: true,
            search_query: String::from("a\"b\\c\n\t中文😀"),
            route_stack: vec![
                String::from("#case=buttons-variants"),
                String::from("#case=ergonomic-form-card"),
            ],
        };
        let encoded = payload.encode_json().unwrap();
        let decoded = HostPayload::decode_json(&encoded).unwrap();
        assert_eq!(decoded, payload);

        // Explicit UTF-16 surrogate pair decoding.
        let emoji_json = r##"{"mobile_tab":1,"command_palette_open":false,"search_query":"hi\uD83D\uDE00","route_stack":["#case=buttons-variants"]}"##;
        let emoji_decoded = HostPayload::decode_json(emoji_json).unwrap();
        assert_eq!(emoji_decoded.search_query, "hi😀");

        // Lone high and low surrogates must be rejected.
        for bad in [
            r#"{"mobile_tab":0,"command_palette_open":false,"search_query":"\uD83D","route_stack":[]}"#,
            r#"{"mobile_tab":0,"command_palette_open":false,"search_query":"\uDE00","route_stack":[]}"#,
            r#"{"mobile_tab":0,"command_palette_open":false,"search_query":"\uD83Dabc","route_stack":[]}"#,
        ] {
            assert!(
                HostPayload::decode_json(bad).is_none(),
                "should reject {bad}"
            );
        }

        // Oversized payload must error instead of silently truncating.
        let huge = HostPayload {
            mobile_tab: 0,
            command_palette_open: false,
            search_query: "x".repeat(MAX_SNAPSHOT_PAYLOAD_BYTES + 16),
            route_stack: vec![String::from("#case=buttons-variants")],
        };
        assert!(huge.encode_json().is_err());

        // Double-destroy retains original snapshot without overwriting.
        let mut slot = SessionSnapshotSlot::new();
        assert_eq!(slot.attach_and_snapshot(), None);
        let snap = SessionStateSnapshot {
            session_id: 9,
            route_path: String::from("#case=ergonomic-form-card"),
            focus_node_raw: Some(pack_node_id(forma_kernel::NodeId {
                index: 5,
                generation: 2,
            })),
            scroll_offsets: vec![(1, 120)],
            payload_json: encoded,
        };
        let saved = snap.clone();
        assert!(slot.detach_and_save(move || Some(saved)));
        assert!(!slot.detach_and_save(|| None));
        assert_eq!(slot.snapshot(), Some(snap));
    }

    #[test]
    fn route_stack_from_entries_preserves_root_and_newest_tail() {
        for (len, expected_first_kept) in [(65usize, 2usize), (66usize, 3usize)] {
            let entries: Vec<String> = (0..len).map(|i| format!("r{i}")).collect();
            let stack = RouteStack::from_entries(entries, String::from("fallback"));
            assert_eq!(stack.depth(), MAX_ROUTE_STACK_DEPTH);

            let mut expected = Vec::with_capacity(MAX_ROUTE_STACK_DEPTH);
            expected.push(String::from("r0"));
            for i in expected_first_kept..len {
                expected.push(format!("r{i}"));
            }
            assert_eq!(stack.to_entries(), expected);
            let newest = format!("r{}", len - 1);
            assert_eq!(stack.current().as_deref(), Some(newest.as_str()));
        }
    }

    #[test]
    fn fold_posture_from_jni_validates_bounds_and_zero_area() {
        assert_eq!(fold_posture_from_jni(true, 99, 0.0, 0.0, 10.0, 10.0), None);
        assert_eq!(
            fold_posture_from_jni(true, 2, f32::NAN, 0.0, 10.0, 10.0),
            None
        );
        assert_eq!(fold_posture_from_jni(true, 2, 0.0, 0.0, -2.0, 10.0), None);
        let zero = fold_posture_from_jni(true, 2, 400.0, 0.0, 0.0, 800.0).unwrap();
        assert_eq!(zero.hinge_rect, None);
        assert_eq!(zero.state, forma_kernel::FoldState::HalfOpened);
        let active = fold_posture_from_jni(true, 2, 390.0, -0.0, 20.0, 800.0).unwrap();
        assert_eq!(
            active.hinge_rect,
            Some(forma_kernel::Rect {
                x: 390.0,
                y: 0.0,
                width: 20.0,
                height: 800.0,
            })
        );
    }

    #[test]
    fn android_env_events_drive_theme_mode_with_high_contrast_precedence() {
        use forma_design::Platform;
        use forma_kernel::{ColorScheme, ContrastMode};
        use forma_platform::android::{AndroidEnvironmentEvent, apply_android_environment_events};
        use forma_runtime::ThemeProvider;
        use forma_workbench::ThemeMode;

        let mut provider = ThemeProvider::new(
            Platform::Android,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        assert_eq!(
            theme_mode_from_appearance(provider.appearance()),
            ThemeMode::Light
        );
        assert!(apply_android_environment_events(
            &mut provider,
            &[AndroidEnvironmentEvent::ColorSchemeChanged(
                ColorScheme::Dark
            )],
        ));
        assert_eq!(
            theme_mode_from_appearance(provider.appearance()),
            ThemeMode::Dark
        );
        assert!(apply_android_environment_events(
            &mut provider,
            &[AndroidEnvironmentEvent::ContrastModeChanged(
                ContrastMode::High
            )],
        ));
        assert_eq!(
            theme_mode_from_appearance(provider.appearance()),
            ThemeMode::HighContrast
        );
    }

    #[test]
    fn route_rebuild_preserves_dark_and_high_contrast_theme() {
        use forma_kernel::{ColorScheme, ContrastMode, FoldPosture};
        use forma_runtime::ThemeAppearance;
        use forma_workbench::ThemeMode;

        let metrics = ViewportMetrics::from_display_and_dpr(1080, 2400, 2.625);
        for (appearance, expected) in [
            (
                ThemeAppearance {
                    scheme: ColorScheme::Dark,
                    contrast: ContrastMode::Standard,
                    reduced_motion: false,
                },
                ThemeMode::Dark,
            ),
            (
                ThemeAppearance {
                    scheme: ColorScheme::Dark,
                    contrast: ContrastMode::High,
                    reduced_motion: false,
                },
                ThemeMode::HighContrast,
            ),
        ] {
            let app = rebuild_app_for_route(
                "#case=buttons-variants",
                metrics,
                SafeAreaInsets::zero(),
                FoldPosture::default(),
                0,
                false,
                "",
                appearance,
                None,
            )
            .unwrap();
            assert_eq!(app.preview().addons().theme, expected);
        }
    }

    #[test]
    fn android_hybrid_op_codec_and_bounded_queue_roundtrip() {
        use forma_kernel::{NativeViewId, NativeViewSlot, Rect};
        use forma_platform::android::hybrid::{
            AndroidHybridJniBridge, AndroidNativeViewKind, resolve_android_hybrid_geometry,
        };

        let bridge = HostHybridQueueBridge::new();
        let slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 2,
                generation: 3,
            },
            rect: Rect {
                x: 10.0,
                y: 20.0,
                width: 120.0,
                height: 80.0,
            },
            clip_radius: 12.0,
            clip_rect: None,
            z_order: 4,
            occluding_rects: Vec::new(),
        };
        let geom = resolve_android_hybrid_geometry(&slot);
        let packed = (2u64 << 32) | 3;

        bridge
            .create_view(slot.view_id, AndroidNativeViewKind::SurfaceView, &geom)
            .unwrap();
        bridge.update_view(slot.view_id, &geom).unwrap();
        bridge.destroy_view(slot.view_id).unwrap();

        let rows = bridge.drain_formatted();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            format!("C\t{packed}\t0\t10\t20\t120\t80\t12\t4\t0")
        );
        assert_eq!(rows[1], format!("U\t{packed}\t10\t20\t120\t80\t12\t4\t0"));
        assert_eq!(rows[2], format!("D\t{packed}"));

        // API 24+ Long.parseLong safety: index > i32::MAX must be rejected.
        let high_id = NativeViewId {
            index: (i32::MAX as u32) + 1,
            generation: 1,
        };
        assert!(matches!(
            bridge.create_view(high_id, AndroidNativeViewKind::TextureView, &geom),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));
        assert!(bridge.drain_formatted().is_empty());

        // Bounded queue rejects overflow instead of silently dropping ops.
        for i in 0..MAX_PENDING_HYBRID_OPS {
            bridge
                .create_view(
                    NativeViewId {
                        index: i as u32,
                        generation: 1,
                    },
                    AndroidNativeViewKind::TextureView,
                    &geom,
                )
                .unwrap();
        }
        assert!(matches!(
            bridge.destroy_view(slot.view_id),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));
        assert_eq!(bridge.drain_formatted().len(), MAX_PENDING_HYBRID_OPS);
    }

    #[test]
    fn android_clipboard_queue_escapes_special_chars_presence_flags_and_rejects_file_uri_drag() {
        use forma_kernel::{ClipboardPayload, FormaError};
        use forma_platform::android::AndroidClipboardBridge;

        let bridge = HostClipboardQueueBridge::new();
        // Unsynced read must stay honest CapabilityDenied.
        assert!(matches!(
            bridge.read_clipboard(),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // Presence flags distinguish None from Some("") and single-pass escaping preserves `\t`, `\n`, `\r`, `\\`, and Unicode.
        let special = ClipboardPayload {
            plain_text: Some("a\tb\nc\r\\n😀".to_owned()),
            html: Some(String::new()),
            image_rgba: None,
            file_uris: vec!["content://com.example/a\u{0020}b".to_owned()],
        };
        bridge.write_clipboard(&special).unwrap();
        let none_payload = ClipboardPayload {
            plain_text: None,
            html: None,
            image_rgba: None,
            file_uris: Vec::new(),
        };
        bridge.write_clipboard(&none_payload).unwrap();
        let rows = bridge.drain_formatted();
        assert_eq!(rows.len(), 2);
        let decoded_special = decode_clipboard_op_row(&rows[0]).unwrap();
        assert_eq!(decoded_special.0, "W");
        assert_eq!(decoded_special.1, special);
        let decoded_none = decode_clipboard_op_row(&rows[1]).unwrap();
        assert_eq!(decoded_none.0, "W");
        assert_eq!(decoded_none.1, none_payload);

        // `file:` URIs (any case / leading whitespace) rejected on drag-drop, `content://` accepted.
        for bad_uri in [
            "file:///sdcard/a.txt",
            "FILE:///sdcard/a.txt",
            "  file:/sdcard/a.txt",
        ] {
            let drag = ClipboardPayload {
                file_uris: vec![bad_uri.to_owned()],
                ..ClipboardPayload::default()
            };
            assert!(matches!(
                bridge.start_drag_drop(&drag),
                Err(FormaError::InvalidOperation { .. })
            ));
        }
        assert!(matches!(
            bridge.start_drag_drop(&none_payload),
            Err(FormaError::InvalidOperation { .. })
        ));
        let ok_drag = ClipboardPayload {
            file_uris: vec!["content://com.example/item/1".to_owned()],
            ..ClipboardPayload::default()
        };
        bridge.start_drag_drop(&ok_drag).unwrap();
        let drag_rows = bridge.drain_formatted();
        assert_eq!(drag_rows.len(), 1);
        assert_eq!(
            decode_clipboard_op_row(&drag_rows[0]).unwrap(),
            ("D".to_owned(), ok_drag)
        );

        // Escaper encodes literal NUL as `\0` and unescaper round-trips it without double-unescape.
        let esc = escape_wire_field("x\\0\0\t\n\r");
        assert!(!esc.contains('\0'));
        assert_eq!(unescape_wire_field(&esc).as_deref(), Some("x\\0\0\t\n\r"));
        assert_eq!(unescape_wire_field("dangling\\"), None);

        // Snapshot update allows subsequent read.
        bridge.update_snapshot(special.clone()).unwrap();
        assert_eq!(bridge.read_clipboard().unwrap(), special);

        // Exact 4 MiB SSOT clipboard text passes validation; 4 MiB + 1 byte is rejected.
        let full_4mib =
            ClipboardPayload::from_plain_text("a".repeat(forma_kernel::MAX_CLIPBOARD_BYTES));
        assert!(validate_android_clipboard_payload(&full_4mib).is_ok());
        let over_4mib =
            ClipboardPayload::from_plain_text("a".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1));
        assert!(matches!(
            validate_android_clipboard_payload(&over_4mib),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn dynamic_accent_recolors_theme_and_forwards_reduced_motion() {
        use forma_design::Platform;
        use forma_kernel::{ColorRole, ColorScheme, ContrastMode};
        use forma_platform::android::AndroidEnvironmentEvent;
        use forma_runtime::ThemeProvider;
        use forma_workbench::WorkbenchApp;

        let metrics = ViewportMetrics::from_display_and_dpr(1080, 2400, 2.625);
        let mut app = WorkbenchApp::new_for_platform(
            Platform::Android,
            metrics.logical_width,
            metrics.logical_height,
            SafeAreaInsets::zero(),
        )
        .unwrap();
        let mut provider = ThemeProvider::new(
            Platform::Android,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        let mut last_dynamic_accent = None;
        let accent = [0x12, 0x88, 0x44, 0xFF];
        let events = [
            AndroidEnvironmentEvent::DynamicAccentChanged(accent),
            AndroidEnvironmentEvent::ReducedMotionChanged(true),
        ];

        assert!(
            apply_android_env_to_app(&mut provider, &mut last_dynamic_accent, &mut app, &events)
                .unwrap()
        );
        assert_eq!(last_dynamic_accent, Some(accent));
        assert_eq!(app.preview().theme().tokens.colors.accent, accent);
        assert_eq!(
            app.preview().resolved_tokens().get(ColorRole::Accent),
            accent
        );
        assert!(app.preview().env().reduced_motion);
        assert_eq!(app.preview().theme().tokens.motion.standard_ms, 0);

        // Repeated identical dynamic accent + reduced_motion must not trigger redundant rebuilds.
        assert!(
            !apply_android_env_to_app(&mut provider, &mut last_dynamic_accent, &mut app, &events)
                .unwrap()
        );
        // Alpha-only change normalizes to opaque 255 and must not trigger a rebuild.
        assert!(
            !apply_android_env_to_app(
                &mut provider,
                &mut last_dynamic_accent,
                &mut app,
                &[AndroidEnvironmentEvent::DynamicAccentChanged([
                    0x12, 0x88, 0x44, 0x40
                ])],
            )
            .unwrap()
        );
        assert_eq!(last_dynamic_accent, Some([0x12, 0x88, 0x44, 0xFF]));

        // A second dynamic accent recolors the active theme and survives route rebuilds.
        let accent2 = [0xEE, 0xCC, 0x11, 0xFF];
        assert!(
            apply_android_env_to_app(
                &mut provider,
                &mut last_dynamic_accent,
                &mut app,
                &[AndroidEnvironmentEvent::DynamicAccentChanged(accent2)],
            )
            .unwrap()
        );
        assert_eq!(app.preview().theme().tokens.colors.accent, accent2);
        // Bright yellow seed must choose dark foreground text for contrast.
        assert_eq!(
            app.preview().theme().tokens.colors.on_accent,
            [0, 0, 0, 255]
        );
        let rebuilt = rebuild_app_for_route(
            "#case=buttons-variants",
            metrics,
            SafeAreaInsets::zero(),
            forma_kernel::FoldPosture::default(),
            0,
            false,
            "",
            provider.appearance(),
            last_dynamic_accent,
        )
        .unwrap();
        assert_eq!(rebuilt.preview().theme().tokens.colors.accent, accent2);
        assert!(rebuilt.preview().env().reduced_motion);

        // High contrast preserves accessibility contrast skin while keeping reduced_motion active.
        assert!(
            apply_android_env_to_app(
                &mut provider,
                &mut last_dynamic_accent,
                &mut app,
                &[AndroidEnvironmentEvent::ContrastModeChanged(
                    ContrastMode::High
                )],
            )
            .unwrap()
        );
        assert_eq!(
            app.preview().theme().control_skin,
            forma_design::ControlSkinSpec::HighContrast
        );
        assert_ne!(app.preview().theme().tokens.colors.accent, accent2);
        assert!(app.preview().env().reduced_motion);
    }

    #[test]
    fn android_motion_and_scroll_validate_bounds_and_preserve_stylus_fields() {
        use forma_kernel::{EventType, PointerKind, ScrollPhase};
        use forma_runtime::WindowId;
        use forma_runtime::native::NativeEvent;

        let id = WindowId(1);
        let metrics = ViewportMetrics::from_display_and_dpr(1000, 2000, 2.0);

        // Zero-length, mismatched-length, and oversized (>32) arrays return empty cleanly.
        assert!(
            translate_android_motion_samples(id, 1, &[], &[], &[], &[], &[], &[], &[], 0, metrics,)
                .is_empty()
        );
        assert!(
            translate_android_motion_samples(
                id,
                1,
                &[0, 1],
                &[1],
                &[10.0, 20.0],
                &[10.0, 20.0],
                &[0.5, 0.5],
                &[0.0, 0.0],
                &[0.0, 0.0],
                0,
                metrics,
            )
            .is_empty()
        );
        let too_many_i = vec![0i32; MAX_MOTION_POINTERS + 1];
        let too_many_f = vec![1.0f32; MAX_MOTION_POINTERS + 1];
        assert!(
            translate_android_motion_samples(
                id,
                1,
                &too_many_i,
                &too_many_i,
                &too_many_f,
                &too_many_f,
                &too_many_f,
                &too_many_f,
                &too_many_f,
                0,
                metrics,
            )
            .is_empty()
        );

        // Multi-touch move: finger + stylus with NaN sample skipped, negative pointerId clamped.
        let moved = translate_android_motion_samples(
            id,
            1,
            &[-3, 7, 9],
            &[1, 2, 1],
            &[200.0, 400.0, f32::NAN],
            &[600.0, 800.0, 100.0],
            &[0.4, 0.75, 0.5],
            &[0.0, core::f32::consts::FRAC_PI_6, 0.0],
            &[0.0, 0.0, 0.0],
            1 | 0x1000,
            metrics,
        );
        assert_eq!(moved.len(), 2);
        match &moved[0] {
            NativeEvent::Pointer {
                event_type,
                sample,
                modifiers,
                ..
            } => {
                assert_eq!(*event_type, EventType::PointerMove);
                assert_eq!(sample.pointer_id, 0);
                assert_eq!(sample.kind, PointerKind::Touch);
                assert!((sample.x - 100.0).abs() < 0.01);
                assert!((sample.y - 300.0).abs() < 0.01);
                assert!((sample.pressure - 0.4).abs() < 0.01);
                assert!(modifiers.shift && modifiers.ctrl);
            }
            other => panic!("expected Pointer, got {other:?}"),
        }
        match &moved[1] {
            NativeEvent::Pointer { sample, .. } => {
                assert_eq!(sample.pointer_id, 7);
                assert_eq!(sample.kind, PointerKind::Pen);
                assert!((sample.pressure - 0.75).abs() < 0.01);
                assert!((sample.tilt_y - 30.0).abs() < 0.1);
                assert!(sample.tilt_x.abs() < 0.1);
            }
            other => panic!("expected Pointer, got {other:?}"),
        }

        // Hover clears contact pressure and button mask.
        let hover = translate_android_motion_samples(
            id,
            4,
            &[2],
            &[3],
            &[100.0],
            &[200.0],
            &[0.9],
            &[0.0],
            &[0.0],
            0,
            metrics,
        );
        assert_eq!(hover.len(), 1);
        match &hover[0] {
            NativeEvent::Pointer {
                event_type, sample, ..
            } => {
                assert_eq!(*event_type, EventType::PointerMove);
                assert_eq!(sample.kind, PointerKind::Mouse);
                assert_eq!(sample.pressure, 0.0);
                assert_eq!(sample.buttons_mask, 0);
            }
            other => panic!("expected hover Pointer, got {other:?}"),
        }

        // Cancel emits PointerCancel per pointer ID.
        let cancelled = translate_android_motion_samples(
            id,
            3,
            &[4, 5],
            &[1, 1],
            &[0.0, 0.0],
            &[0.0, 0.0],
            &[0.0, 0.0],
            &[0.0, 0.0],
            &[0.0, 0.0],
            0,
            metrics,
        );
        assert_eq!(
            cancelled,
            vec![
                NativeEvent::PointerCancel { id, pointer_id: 4 },
                NativeEvent::PointerCancel { id, pointer_id: 5 },
            ]
        );

        // Scroll negates AXIS_VSCROLL (`+dy` down) and preserves AXIS_HSCROLL (`+dx` right).
        assert_eq!(
            translate_android_scroll(id, f32::NAN, 10.0, 1.0, -1.0, 0, metrics),
            None
        );
        assert_eq!(
            translate_android_scroll(id, 10.0, 10.0, 0.0, 0.0, 0, metrics),
            None
        );
        match translate_android_scroll(id, 200.0, 400.0, 1.0, -1.0, 2, metrics).unwrap() {
            NativeEvent::Scroll {
                x,
                y,
                delta,
                modifiers,
                ..
            } => {
                assert!((x - 100.0).abs() < 0.01);
                assert!((y - 200.0).abs() < 0.01);
                assert_eq!(delta.dx, ANDROID_SCROLL_STEP_DP);
                assert_eq!(delta.dy, ANDROID_SCROLL_STEP_DP);
                assert_eq!(delta.phase, ScrollPhase::Update);
                assert!(modifiers.alt);
            }
            other => panic!("expected Scroll, got {other:?}"),
        }

        // Secondary pointer (`pointer_id != 0`) must not claim `MouseButton::Primary` on up/down.
        let secondary_up = translate_android_motion_samples(
            id,
            2,
            &[0, 1],
            &[1, 1],
            &[10.0, 20.0],
            &[10.0, 20.0],
            &[0.5, 0.5],
            &[0.0, 0.0],
            &[0.0, 0.0],
            0,
            metrics,
        );
        assert_eq!(secondary_up.len(), 2);
        match (&secondary_up[0], &secondary_up[1]) {
            (NativeEvent::Pointer { sample: s0, .. }, NativeEvent::Pointer { sample: s1, .. }) => {
                assert_eq!(s0.button, Some(forma_kernel::MouseButton::Primary));
                assert_eq!(s1.button, None);
            }
            other => panic!("expected two Pointer events, got {other:?}"),
        }
    }

    #[test]
    fn pending_events_queue_caps_at_256_and_evicts_oldest() {
        use forma_runtime::WindowId;
        use forma_runtime::native::NativeEvent;

        let id = WindowId(1);
        let mut queue = Vec::new();
        let incoming: Vec<NativeEvent> = (0..(MAX_PENDING_NATIVE_EVENTS + 12))
            .map(|i| NativeEvent::PointerMoved {
                id,
                x: i as f32,
                y: 0.0,
            })
            .collect();
        push_pending_events_bounded(&mut queue, incoming, MAX_PENDING_NATIVE_EVENTS);
        assert_eq!(queue.len(), MAX_PENDING_NATIVE_EVENTS);
        assert_eq!(
            queue.first(),
            Some(&NativeEvent::PointerMoved {
                id,
                x: 12.0,
                y: 0.0,
            })
        );
        assert_eq!(
            queue.last(),
            Some(&NativeEvent::PointerMoved {
                id,
                x: (MAX_PENDING_NATIVE_EVENTS + 11) as f32,
                y: 0.0,
            })
        );
        push_pending_events_bounded(&mut queue, [], 0);
        assert!(queue.is_empty());

        let metrics = ViewportMetrics::from_display_and_dpr(1000, 2000, 2.0);
        assert_eq!(
            ime_cursor_rect_to_screen(
                forma_runtime::ImeCursorRect {
                    x: 10.0,
                    y: 20.0,
                    width: 2.0,
                    height: 16.0,
                },
                metrics,
            ),
            Some([20.0, 72.0, 40.0, 72.0])
        );
        assert_eq!(
            ime_cursor_rect_to_screen(
                forma_runtime::ImeCursorRect {
                    x: 10.0,
                    y: 20.0,
                    width: 2.0,
                    height: 0.0,
                },
                metrics,
            ),
            None
        );
    }

    #[test]
    fn split_native_events_chronological_preserves_mixed_run_order() {
        use forma_kernel::{EventType, Modifiers, PointerKind, PointerSample};
        use forma_runtime::WindowId;
        use forma_runtime::native::NativeEvent;

        let id = WindowId(1);
        let pointer = |pointer_id: u32, ev_type: EventType| NativeEvent::Pointer {
            id,
            event_type: ev_type,
            sample: PointerSample {
                pointer_id,
                kind: PointerKind::Touch,
                button: None,
                buttons_mask: 0x01,
                x: 10.0,
                y: 20.0,
                pressure: 0.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::default(),
        };
        let events = [
            pointer(1, EventType::PointerDown),
            NativeEvent::PointerPressed {
                id,
                x: 15.0,
                y: 25.0,
            },
            pointer(1, EventType::PointerUp),
        ];
        let batches = split_native_events_chronological(&events);
        assert_eq!(batches.len(), 3);
        assert!(matches!(&batches[0], NativeInputBatch::Extended(v) if v.len() == 1));
        assert!(matches!(&batches[1], NativeInputBatch::Legacy(v) if v.len() == 1));
        assert!(matches!(&batches[2], NativeInputBatch::Extended(v) if v.len() == 1));
    }
}
