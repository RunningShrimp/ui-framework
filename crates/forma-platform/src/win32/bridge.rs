//! Win32 壳层桥接:实现内核 [`OsShellBridge`](forma_kernel::OsShellBridge)。
//!
//! 线程模型(对齐 `macos::bridge::MacShellBridge`):桥接是 `Send + Sync` 的意图队列;
//! `Win32Surface` 为 `!Send + !Sync`,所有窗口标题、DWM 背景材质、原生菜单栏与环境偏好
//! 同步意图均由 [`Win32ShellBridge::drain_into`] 在窗口所属线程消费。

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};

use forma_kernel::{
    AccessKitTreeUpdate, ColorScheme, CommandTree, ContrastMode, CursorIcon, EnvSignalSink,
    EnvironmentSignal, FileDialogRequest, FilePickerRequest, FormaError, NativeBackdrop,
    OsShellBridge, PickerFuture, Rect, WindowChromeSpec,
};
use forma_runtime::{Surface, WindowId};

use crate::win32::Win32Surface;
use crate::win32::decode::{EnvironmentEvent, MAX_ENV_EVENT_QUEUE, push_bounded_fifo};

/// 按 FIFO 顺序将桥接排空的 AccessKit v3 载荷逐条转发给目标回调,仅统计成功应用的条数。
pub(crate) fn forward_accesskit_updates(
    updates: Vec<AccessKitTreeUpdate>,
    mut apply: impl FnMut(&[u8]) -> Result<(), FormaError>,
) -> usize {
    let mut count = 0;
    for update in updates {
        if apply(&update.serialized).is_ok() {
            count += 1;
        }
    }
    count
}

/// Win32 无障碍偏好快照(`SPI_GETHIGHCONTRAST` + `SPI_GETCLIENTAREAANIMATION`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Win32SignalSnapshot {
    /// 系统高对比度开关。
    pub contrast: bool,
    /// 系统减少动效偏好(关闭客户区动画时为 `true`)。
    pub reduce_motion: bool,
}

/// 纯函数 diff 语义:首拍产出全部两轴以对齐系统现状,后续仅产出发生变化的轴。
pub(crate) fn diff_snapshot(
    cache: Option<Win32SignalSnapshot>,
    snap: Win32SignalSnapshot,
) -> Vec<EnvironmentSignal> {
    let mut signals = Vec::new();
    let Some(prev) = cache else {
        signals.push(EnvironmentSignal::ContrastModeChanged(if snap.contrast {
            ContrastMode::ForcedColors
        } else {
            ContrastMode::Standard
        }));
        signals.push(EnvironmentSignal::ReducedMotionChanged(snap.reduce_motion));
        return signals;
    };
    if prev.contrast != snap.contrast {
        signals.push(EnvironmentSignal::ContrastModeChanged(if snap.contrast {
            ContrastMode::ForcedColors
        } else {
            ContrastMode::Standard
        }));
    }
    if prev.reduce_motion != snap.reduce_motion {
        signals.push(EnvironmentSignal::ReducedMotionChanged(snap.reduce_motion));
    }
    signals
}

type BackdropQueue = Vec<(Rect, f32, NativeBackdrop)>;
type PickerRequestQueue = Vec<(u64, FilePickerRequest)>;
type PickerResultMap = BTreeMap<u64, Vec<String>>;

/// Win32 桥接:跨线程收集壳层意图,在窗口线程通过 [`Self::drain_into`] 应用到 [`Win32Surface`]。
pub struct Win32ShellBridge {
    active_window: Mutex<Option<WindowId>>,
    active_hwnd: AtomicIsize,
    pending_chrome: Mutex<Option<WindowChromeSpec>>,
    backdrops: Mutex<BackdropQueue>,
    menu_requests: Mutex<Vec<CommandTree>>,
    picker_requests: Mutex<PickerRequestQueue>,
    picker_counter: Mutex<u64>,
    picker_results: Mutex<PickerResultMap>,
    signal_cache: Mutex<Option<Win32SignalSnapshot>>,
    pending_signals: Mutex<VecDeque<EnvironmentSignal>>,
    pending_env_events: Mutex<VecDeque<EnvironmentEvent>>,
    accesskit_updates: Mutex<Vec<AccessKitTreeUpdate>>,
    dropped_accesskit_updates: AtomicU64,
    ime_caret_rect: Mutex<Option<Rect>>,
    clipboard_authorized: AtomicBool,
    file_dialog_authorized: AtomicBool,
    dark_mode: AtomicBool,
    high_contrast: AtomicBool,
    reduced_motion: AtomicBool,
    pending_cursor: Mutex<Option<CursorIcon>>,
    pending_shell_errors: Mutex<VecDeque<FormaError>>,
}

impl Default for Win32ShellBridge {
    fn default() -> Self {
        Self {
            active_window: Mutex::default(),
            active_hwnd: AtomicIsize::new(0),
            pending_chrome: Mutex::default(),
            backdrops: Mutex::default(),
            menu_requests: Mutex::default(),
            picker_requests: Mutex::default(),
            picker_counter: Mutex::default(),
            picker_results: Mutex::default(),
            signal_cache: Mutex::default(),
            pending_signals: Mutex::default(),
            pending_env_events: Mutex::default(),
            accesskit_updates: Mutex::default(),
            dropped_accesskit_updates: AtomicU64::new(0),
            ime_caret_rect: Mutex::default(),
            clipboard_authorized: AtomicBool::new(true),
            file_dialog_authorized: AtomicBool::new(false),
            dark_mode: AtomicBool::new(false),
            high_contrast: AtomicBool::new(false),
            reduced_motion: AtomicBool::new(false),
            pending_cursor: Mutex::default(),
            pending_shell_errors: Mutex::default(),
        }
    }
}

impl Win32ShellBridge {
    /// 设置桥接默认目标窗口(未设置或已关闭时回退至 `surface.first_open_window()`)。
    pub fn set_active_window(&self, window: Option<WindowId>) {
        if let Ok(mut slot) = self.active_window.lock() {
            *slot = window;
        }
    }

    /// 消费全部挂起意图并应用到 `Win32Surface`(须在窗口所属线程调用)。
    pub fn drain_into(&self, surface: &mut Win32Surface) {
        let target = self
            .active_window
            .lock()
            .ok()
            .and_then(|slot| *slot)
            .filter(|&id| surface.is_open(id))
            .or_else(|| surface.first_open_window());
        if let Some(id) = target {
            self.active_hwnd
                .store(surface.handle(id).unwrap_or(0), Ordering::Relaxed);
            if let Some(spec) = self.take_window_chrome()
                && let Err(err) = crate::shell::OsShell::apply_window_chrome(surface, id, &spec)
            {
                self.push_shell_error(err);
            }
            for (_region, _radius, material) in self.take_backdrops() {
                if let Err(err) = surface.set_backdrop(id, material) {
                    self.push_shell_error(err);
                }
            }
            if let Some(tree) = self.take_last_menu() {
                let _ = surface.apply_menu(id, &tree);
            }
            if let Some(cursor) = self
                .pending_cursor
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
            {
                let _ = surface.set_cursor(id, cursor);
            }
        } else {
            self.active_hwnd.store(0, Ordering::Relaxed);
        }
        self.drain_pickers(surface, target);
        self.drain_environment_signals(surface);
        if let Some(rect) = self.take_ime_caret_rect() {
            surface.update_ime_caret_rect(forma_runtime::ImeCursorRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            });
        }
        // Forward AccessKit updates in FIFO order so Win32 UIA mirrors MacShellBridge parity.
        let updates = self.take_accesskit_updates();
        let _ = forward_accesskit_updates(updates, |bytes| surface.apply_accesskit(bytes));
    }

    /// 查询最近采样的 Win32 深色模式状态(Windows 下实时读取注册表并刷新缓存)。
    #[must_use]
    pub fn is_dark_mode(&self) -> bool {
        #[cfg(windows)]
        {
            let dark = crate::win32::ffi::is_dark_mode();
            self.dark_mode.store(dark, Ordering::Relaxed);
            dark
        }
        #[cfg(not(windows))]
        {
            self.dark_mode.load(Ordering::Relaxed)
        }
    }

    /// 查询 Win32 高对比度偏好(Windows 下实时读取并刷新缓存)。
    #[must_use]
    pub fn prefers_high_contrast(&self) -> bool {
        #[cfg(windows)]
        {
            let hc = crate::win32::ffi::prefers_high_contrast();
            self.high_contrast.store(hc, Ordering::Relaxed);
            hc
        }
        #[cfg(not(windows))]
        {
            self.high_contrast.load(Ordering::Relaxed)
        }
    }

    /// 查询 Win32 减少动效偏好(Windows 下实时读取并刷新缓存)。
    #[must_use]
    pub fn prefers_reduced_motion(&self) -> bool {
        #[cfg(windows)]
        {
            let rm = crate::win32::ffi::prefers_reduced_motion();
            self.reduced_motion.store(rm, Ordering::Relaxed);
            rm
        }
        #[cfg(not(windows))]
        {
            self.reduced_motion.load(Ordering::Relaxed)
        }
    }

    /// 设置剪贴板授权状态(非授信上下文应设为 `false`)。
    pub fn set_clipboard_authorized(&self, authorized: bool) {
        self.clipboard_authorized
            .store(authorized, Ordering::Relaxed);
    }

    /// 设置原生文件对话框授权状态(默认 `false`)。
    pub fn set_file_dialog_authorized(&self, authorized: bool) {
        self.file_dialog_authorized
            .store(authorized, Ordering::Relaxed);
    }

    /// 取走一次异步文件选择结果(按 `request_id`,取后即删)。
    #[must_use]
    pub fn take_picker_result(&self, request_id: u64) -> Option<Vec<String>> {
        self.picker_results.lock().ok()?.remove(&request_id)
    }

    /// 取走最后一条挂起的窗口壳层规格(覆盖式,仅保留最新)。
    #[must_use]
    pub fn take_window_chrome(&self) -> Option<WindowChromeSpec> {
        self.pending_chrome.lock().ok()?.take()
    }

    /// 取走最后一条挂起的标题同步请求(委托 [`Self::take_window_chrome`])。
    #[must_use]
    pub fn take_last_title(&self) -> Option<String> {
        self.take_window_chrome().map(|spec| spec.title)
    }

    /// 取走最后一条挂起的菜单同步请求(覆盖式,仅保留最新)。
    #[must_use]
    pub fn take_last_menu(&self) -> Option<CommandTree> {
        self.menu_requests.lock().ok()?.pop()
    }

    /// 一次性取走全部挂起 AccessKit 更新(FIFO)。
    #[must_use]
    pub fn take_accesskit_updates(&self) -> Vec<AccessKitTreeUpdate> {
        self.accesskit_updates
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// 一次性取走累计丢弃的 AccessKit 更新数。
    #[must_use]
    pub fn take_accesskit_dropped(&self) -> u64 {
        self.dropped_accesskit_updates.swap(0, Ordering::Relaxed)
    }

    /// 排空 `drain_into` 期间记录的壳层/DWM 错误(FIFO,容量 256),避免静默吞错。
    #[must_use]
    pub fn take_shell_errors(&self) -> Vec<FormaError> {
        self.pending_shell_errors
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    fn push_shell_error(&self, err: FormaError) {
        if let Ok(mut q) = self.pending_shell_errors.lock() {
            push_bounded_fifo(&mut q, err, MAX_ENV_EVENT_QUEUE);
        }
    }

    /// 取走最近一次更新的 IME 光标矩形。
    #[must_use]
    pub fn take_ime_caret_rect(&self) -> Option<Rect> {
        self.ime_caret_rect.lock().ok().and_then(|mut g| g.take())
    }

    /// 排空累积的 Win32 环境事件队列(FIFO,容量 256)。
    #[must_use]
    pub fn take_environment_events(&self) -> Vec<EnvironmentEvent> {
        self.pending_env_events
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    fn drain_pickers(&self, surface: &mut Win32Surface, target: Option<WindowId>) {
        let authorized = self.file_dialog_authorized.load(Ordering::Relaxed);
        for (request_id, req) in self.take_picker_requests() {
            let paths = if !authorized {
                Vec::new()
            } else {
                #[cfg(windows)]
                {
                    let dialog_req = FileDialogRequest {
                        title: "Open".to_owned(),
                        allow_multiple: req.allow_multiple,
                        extensions: Vec::new(),
                    };
                    let hwnd = target.and_then(|id| surface.handle(id)).unwrap_or(0);
                    crate::win32::ffi::open_file_dialog(hwnd, &dialog_req).unwrap_or_default()
                }
                #[cfg(not(windows))]
                {
                    let _ = (&surface, target, req);
                    Vec::new()
                }
            };
            if let Ok(mut results) = self.picker_results.lock() {
                results.insert(request_id, paths);
            }
        }
    }

    fn drain_environment_signals(&self, surface: &mut Win32Surface) {
        let mut saw_contrast_event = false;
        let mut saw_motion_event = false;
        let events = surface.take_environment_events();
        if !events.is_empty() {
            for ev in events {
                match ev {
                    EnvironmentEvent::ColorSchemeChanged(scheme) => {
                        self.dark_mode
                            .store(scheme == ColorScheme::Dark, Ordering::Relaxed);
                    }
                    EnvironmentEvent::Signal(EnvironmentSignal::ContrastModeChanged(_)) => {
                        saw_contrast_event = true;
                        self.push_pending_signal(match ev {
                            EnvironmentEvent::Signal(sig) => sig,
                            EnvironmentEvent::ColorSchemeChanged(_) => continue,
                        });
                    }
                    EnvironmentEvent::Signal(EnvironmentSignal::ReducedMotionChanged(_)) => {
                        saw_motion_event = true;
                        self.push_pending_signal(match ev {
                            EnvironmentEvent::Signal(sig) => sig,
                            EnvironmentEvent::ColorSchemeChanged(_) => continue,
                        });
                    }
                    EnvironmentEvent::Signal(sig) => self.push_pending_signal(sig),
                }
                if let Ok(mut q) = self.pending_env_events.lock() {
                    push_bounded_fifo(&mut q, ev, MAX_ENV_EVENT_QUEUE);
                }
            }
        }
        let dark = surface.is_dark_mode();
        self.dark_mode.store(dark, Ordering::Relaxed);
        let snap = Win32SignalSnapshot {
            contrast: surface.prefers_high_contrast(),
            reduce_motion: surface.prefers_reduced_motion(),
        };
        self.high_contrast.store(snap.contrast, Ordering::Relaxed);
        self.reduced_motion
            .store(snap.reduce_motion, Ordering::Relaxed);
        let Ok(mut cache) = self.signal_cache.lock() else {
            return;
        };
        let signals = diff_snapshot(cache.take(), snap);
        *cache = Some(snap);
        drop(cache);
        for sig in signals {
            // Skip duplicate emission when WM_SETTINGCHANGE already delivered the same axis this tick.
            let already_emitted = (saw_contrast_event
                && matches!(sig, EnvironmentSignal::ContrastModeChanged(_)))
                || (saw_motion_event && matches!(sig, EnvironmentSignal::ReducedMotionChanged(_)));
            if !already_emitted {
                self.push_pending_signal(sig);
            }
        }
    }

    fn push_pending_signal(&self, sig: EnvironmentSignal) {
        if let Ok(mut q) = self.pending_signals.lock() {
            push_bounded_fifo(&mut q, sig, MAX_ENV_EVENT_QUEUE);
        }
    }

    fn take_backdrops(&self) -> BackdropQueue {
        self.backdrops
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    fn take_picker_requests(&self) -> PickerRequestQueue {
        self.picker_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    #[cfg(windows)]
    fn live_active_hwnd(&self) -> isize {
        let raw = self.active_hwnd.load(Ordering::Relaxed);
        if crate::win32::ffi::is_hwnd_live(raw) {
            raw
        } else {
            0
        }
    }
}

impl OsShellBridge for Win32ShellBridge {
    fn sync_window_chrome(&self, spec: &WindowChromeSpec) {
        // 窗口壳层是覆盖式状态:连续同步只保留最后一条。
        if let Ok(mut slot) = self.pending_chrome.lock() {
            *slot = Some(spec.clone());
        }
    }

    fn attach_compositor_backdrop(
        &self,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool {
        if let Ok(mut q) = self.backdrops.lock() {
            q.push((region, radius, material));
        }
        true
    }

    fn sync_global_menu_bar(&self, commands: &CommandTree) {
        // 菜单是覆盖式状态:同帧多次同步只保留最后一条。
        if let Ok(mut q) = self.menu_requests.lock() {
            q.clear();
            q.push(commands.clone());
        }
    }

    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture {
        let id = self
            .picker_counter
            .lock()
            .map(|mut c| {
                *c += 1;
                *c
            })
            .unwrap_or(0);
        if let Ok(mut q) = self.picker_requests.lock() {
            q.push((id, req));
        }
        PickerFuture { request_id: id }
    }

    fn update_ime_caret_rect(&self, rect: Rect) {
        if let Ok(mut slot) = self.ime_caret_rect.lock() {
            *slot = Some(rect);
        }
    }

    fn read_clipboard(&self) -> Option<String> {
        if !self.clipboard_authorized.load(Ordering::Relaxed) {
            return None;
        }
        #[cfg(windows)]
        {
            crate::win32::ffi::read_clipboard_text(self.live_active_hwnd())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        let authorized = self.clipboard_authorized.load(Ordering::Relaxed);
        crate::guard_clipboard_write(authorized, text)?;
        #[cfg(windows)]
        {
            crate::win32::ffi::write_clipboard_text(self.live_active_hwnd(), text, authorized)
        }
        #[cfg(not(windows))]
        {
            Err(forma_runtime::capability_denied(
                "clipboard",
                "Win32 clipboard requires Windows",
            ))
        }
    }

    fn read_clipboard_payload(&self) -> Option<forma_kernel::ClipboardPayload> {
        if !self.clipboard_authorized.load(Ordering::Relaxed) {
            return None;
        }
        #[cfg(windows)]
        {
            crate::win32::ffi::read_clipboard_payload(self.live_active_hwnd())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn write_clipboard_payload(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        let authorized = self.clipboard_authorized.load(Ordering::Relaxed);
        crate::guard_clipboard_payload_write(authorized, payload)?;
        #[cfg(windows)]
        {
            crate::win32::ffi::write_clipboard_payload(self.live_active_hwnd(), payload, authorized)
        }
        #[cfg(not(windows))]
        {
            Err(forma_runtime::capability_denied(
                "clipboard",
                "Win32 clipboard requires Windows",
            ))
        }
    }

    fn open_file_dialog(&mut self, req: &FileDialogRequest) -> Result<Vec<String>, FormaError> {
        let authorized = self.file_dialog_authorized.load(Ordering::Relaxed);
        crate::guard_file_dialog(authorized, req)?;
        #[cfg(windows)]
        {
            crate::win32::ffi::open_file_dialog(self.live_active_hwnd(), req)
        }
        #[cfg(not(windows))]
        {
            Err(forma_runtime::capability_denied(
                "file_dialog",
                "Win32 file dialog requires Windows",
            ))
        }
    }

    fn push_accesskit_update(&self, update: &AccessKitTreeUpdate) {
        let Ok(mut q) = self.accesskit_updates.lock() else {
            return;
        };
        if q.len() >= forma_kernel::MAX_PENDING_ACCESSKIT_UPDATES {
            let _ = q.remove(0);
            self.dropped_accesskit_updates
                .fetch_add(1, Ordering::Relaxed);
        }
        q.push(update.clone());
    }

    fn subscribe_environment_signals(&self, _sink: EnvSignalSink) {}

    fn take_environment_signals(&self) -> Vec<EnvironmentSignal> {
        self.pending_signals
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }

    fn set_cursor(&self, cursor: CursorIcon) -> Result<(), FormaError> {
        #[cfg(windows)]
        {
            if let Ok(mut slot) = self.pending_cursor.lock() {
                *slot = Some(cursor);
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = cursor;
            Err(forma_runtime::capability_denied(
                "cursor",
                "Win32 cursor requires Windows",
            ))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::CommandItem;

    #[test]
    fn win32_shell_bridge_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Win32ShellBridge>();
    }

    #[test]
    fn snapshot_diff_emits_both_axes_first_then_only_changes() {
        let first = diff_snapshot(
            None,
            Win32SignalSnapshot {
                contrast: true,
                reduce_motion: false,
            },
        );
        assert_eq!(
            first,
            vec![
                EnvironmentSignal::ContrastModeChanged(ContrastMode::ForcedColors),
                EnvironmentSignal::ReducedMotionChanged(false),
            ]
        );
        assert!(
            diff_snapshot(
                Some(Win32SignalSnapshot {
                    contrast: true,
                    reduce_motion: false,
                }),
                Win32SignalSnapshot {
                    contrast: true,
                    reduce_motion: false,
                },
            )
            .is_empty()
        );
        let changed = diff_snapshot(
            Some(Win32SignalSnapshot {
                contrast: true,
                reduce_motion: false,
            }),
            Win32SignalSnapshot {
                contrast: true,
                reduce_motion: true,
            },
        );
        assert_eq!(changed, vec![EnvironmentSignal::ReducedMotionChanged(true)]);
    }

    #[test]
    fn title_menu_and_backdrop_intents_queue_with_expected_semantics() {
        let bridge = Win32ShellBridge::default();
        bridge.sync_window_chrome(&WindowChromeSpec::with_title("First"));
        bridge.sync_window_chrome(&WindowChromeSpec::with_title("Second"));
        assert_eq!(bridge.take_last_title().as_deref(), Some("Second"));
        assert_eq!(bridge.take_last_title(), None);

        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![CommandItem::leaf("q", "Quit", true)],
        });
        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![CommandItem::submenu(
                "File",
                vec![CommandItem::leaf("open", "Open", true)],
            )],
        });
        let menu = bridge.take_last_menu().expect("menu queued");
        assert_eq!(menu.items[0].children[0].id, "open");
        assert_eq!(bridge.take_last_menu(), None);

        assert!(bridge.attach_compositor_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 40.0,
            },
            8.0,
            NativeBackdrop::Mica,
        ));
        assert_eq!(bridge.take_backdrops().len(), 1);
    }

    #[test]
    fn clipboard_and_file_dialog_gates_enforce_authorization_and_size_limit() {
        let mut bridge = Win32ShellBridge::default();
        bridge.set_clipboard_authorized(false);
        assert_eq!(bridge.read_clipboard(), None);
        assert!(matches!(
            bridge.write_clipboard("blocked"),
            Err(FormaError::CapabilityDenied { .. })
        ));

        bridge.set_clipboard_authorized(true);
        let oversized = "x".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            bridge.write_clipboard(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        #[cfg(not(windows))]
        {
            assert_eq!(bridge.read_clipboard(), None);
            assert!(matches!(
                bridge.write_clipboard("hello"),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }

        let req = FileDialogRequest {
            title: "Open".to_owned(),
            allow_multiple: false,
            extensions: vec!["rs".to_owned()],
        };
        assert!(matches!(
            bridge.open_file_dialog(&req),
            Err(FormaError::CapabilityDenied { .. })
        ));
        bridge.set_file_dialog_authorized(true);
        #[cfg(not(windows))]
        assert!(matches!(
            bridge.open_file_dialog(&req),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn picker_requests_and_accesskit_backpressure_match_macos_parity() {
        let bridge = Win32ShellBridge::default();
        let f1 = bridge.open_native_file_picker(FilePickerRequest {
            allow_multiple: false,
        });
        let f2 = bridge.open_native_file_picker(FilePickerRequest {
            allow_multiple: true,
        });
        assert_eq!(f2.request_id, f1.request_id + 1);
        #[cfg(windows)]
        let mut surface = Win32Surface::default();
        #[cfg(not(windows))]
        let mut surface = Win32Surface;
        // Unauthorized picker drain resolves cleanly to empty results without popping UI.
        bridge.drain_into(&mut surface);
        assert_eq!(bridge.take_picker_result(f1.request_id), Some(Vec::new()));
        assert_eq!(bridge.take_picker_result(f2.request_id), Some(Vec::new()));
        assert_eq!(bridge.take_picker_result(f1.request_id), None);

        for i in 0..6u8 {
            bridge.push_accesskit_update(&AccessKitTreeUpdate {
                serialized: vec![i],
            });
        }
        let updates = bridge.take_accesskit_updates();
        assert_eq!(
            updates.iter().map(|u| u.serialized[0]).collect::<Vec<_>>(),
            vec![2, 3, 4, 5]
        );
        assert_eq!(bridge.take_accesskit_dropped(), 2);
        assert_eq!(bridge.take_accesskit_dropped(), 0);
    }

    #[test]
    fn pending_signals_queue_enforces_256_fifo_cap() {
        let bridge = Win32ShellBridge::default();
        for idx in 0..(MAX_ENV_EVENT_QUEUE + 10) {
            bridge.push_pending_signal(EnvironmentSignal::ReducedMotionChanged(idx % 2 == 0));
        }
        let signals = bridge.take_environment_signals();
        assert_eq!(signals.len(), MAX_ENV_EVENT_QUEUE);
        assert!(bridge.take_environment_signals().is_empty());
    }

    #[test]
    fn drain_into_forwards_accesskit_updates_in_fifo_order() {
        use crate::win32::decode::Win32HostAxState;
        use forma_kernel::{AccessibilityTree, NodeId, Role};

        let mut tree = AccessibilityTree::default();
        let n1 = NodeId {
            index: 1,
            generation: 1,
        };
        let n2 = NodeId {
            index: 2,
            generation: 1,
        };
        let packed2 = (u64::from(n2.index) << 32) | u64::from(n2.generation);

        tree.register(n1, Role::Button, "OK").unwrap();
        let bytes1 = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        tree.register(n2, Role::TextInput, "Email").unwrap();
        tree.set_focus(Some(n2)).unwrap();
        let bytes2 = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        let bridge = Win32ShellBridge::default();
        bridge.push_accesskit_update(&AccessKitTreeUpdate {
            serialized: bytes1.clone(),
        });
        bridge.push_accesskit_update(&AccessKitTreeUpdate {
            serialized: bytes2.clone(),
        });

        let mut host_ax = Win32HostAxState::new();
        let forwarded = forward_accesskit_updates(bridge.take_accesskit_updates(), |bytes| {
            host_ax.apply_accesskit(bytes).map(|_| ())
        });
        assert_eq!(forwarded, 2);
        assert_eq!(host_ax.elements().len(), 2);
        assert_eq!(host_ax.focus(), Some(packed2));

        // Verify drain_into empties the bridge queue and forwards into Win32Surface.
        bridge.push_accesskit_update(&AccessKitTreeUpdate { serialized: bytes1 });
        bridge.push_accesskit_update(&AccessKitTreeUpdate { serialized: bytes2 });
        #[cfg(windows)]
        let mut surface = Win32Surface::default();
        #[cfg(not(windows))]
        let mut surface = Win32Surface;
        bridge.drain_into(&mut surface);
        assert!(bridge.take_accesskit_updates().is_empty());
        #[cfg(windows)]
        {
            assert_eq!(surface.accessibility_elements().len(), 2);
            assert_eq!(surface.accessibility_focus(), Some(packed2));
        }
    }

    #[test]
    fn forward_accesskit_updates_skips_counting_corrupt_payloads_and_applies_valid_ones() {
        use crate::win32::decode::Win32HostAxState;
        use forma_kernel::{AccessibilityTree, NodeId, Role};

        let mut tree = AccessibilityTree::default();
        let node = NodeId {
            index: 7,
            generation: 1,
        };
        tree.register(node, Role::Button, "Retry").unwrap();
        let valid_bytes =
            forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        let updates = vec![
            AccessKitTreeUpdate {
                serialized: vec![0xDE, 0xAD, 0xBE, 0xEF],
            },
            AccessKitTreeUpdate {
                serialized: valid_bytes,
            },
            AccessKitTreeUpdate {
                serialized: vec![0xFF],
            },
        ];

        let mut host_ax = Win32HostAxState::new();
        let applied =
            forward_accesskit_updates(updates, |bytes| host_ax.apply_accesskit(bytes).map(|_| ()));
        assert_eq!(applied, 1);
        assert_eq!(host_ax.elements().len(), 1);
    }
}
