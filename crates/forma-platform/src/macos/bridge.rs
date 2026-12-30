//! macOS 壳层桥接:实现内核 [`OsShellBridge`](forma_kernel::OsShellBridge)。
//!
//! 线程模型(E-M12j §2.3):桥接是 `Send + Sync` 的意图队列;NSWindow 非 Send,
//! 意图由 [`MacShellBridge::drain_into`] 在主线程泵循环中应用到表面。
//! 当前已落地合成器背景(E-M12j)与文件选择器(E-M12k);其余契约方法为无副作用占位(逐里程碑实装)。

use std::collections::BTreeMap;
use std::sync::Mutex;

use forma_kernel::{
    AccessKitTreeUpdate, CommandTree, ContrastMode, EnvSignalSink, EnvironmentSignal,
    FileDialogRequest, FilePickerRequest, FormaError, NativeBackdrop, OsShellBridge, PickerFuture,
    Rect, WindowChromeSpec,
};

use crate::macos::surface::MacSurface;

/// macOS 桥接:跨线程收集意图,主线程消费。
pub struct MacShellBridge {
    /// 挂起的窗口壳层规格（标题等，覆盖式）。
    pending_chrome: Mutex<Option<WindowChromeSpec>>,
    /// 挂起的合成器背景意图(区域、圆角、材质)。
    backdrops: Mutex<BackdropQueue>,
    /// 挂起的文件选择器请求(与 request_id 出队顺序一一对应)。
    picker_requests: Mutex<PickerRequestQueue>,
    /// 文件选择器请求计数(request_id 生成,单调递增)。
    picker_counter: Mutex<u64>,
    /// 已完成的选择结果(按 request_id 索引,一次性取走)。
    picker_results: Mutex<PickerResultMap>,
    /// 挂起的菜单同步请求(覆盖式:每次消费取走最后一条)。
    menu_requests: Mutex<Vec<CommandTree>>,
    /// 上次无障碍偏好快照(None=尚未轮询过;E-M12l diff 基准)。
    signal_cache: Mutex<Option<SignalSnapshot>>,
    /// 平台侧累积的环境信号(take_environment_signals 一次性取走)。
    pending_signals: Mutex<Vec<EnvironmentSignal>>,
    /// 挂起的 AccessKit 更新(有界 FIFO,队满丢最旧;E-M12n §2.1)。
    accesskit_updates: Mutex<Vec<AccessKitTreeUpdate>>,
    /// 累计丢弃的 AccessKit 更新数(遥测,一次性取走)。
    dropped_accesskit_updates: std::sync::atomic::AtomicU64,
    /// 最近一次 P7 同步的 IME 光标矩形(供候选窗定位)。
    ime_caret_rect: Mutex<Option<Rect>>,
    /// 剪贴板写入是否已获授权（默认对交互壳层放行；沙箱/非授信上下文可关闭）。
    clipboard_authorized: std::sync::atomic::AtomicBool,
    /// 文件对话框是否已获授权（默认拒绝以守护最小权限）。
    file_dialog_authorized: std::sync::atomic::AtomicBool,
    /// 最近一次在主线程采样到的 macOS 深色外观状态。
    dark_mode: std::sync::atomic::AtomicBool,
    /// 内存剪贴板覆盖槽（仅测试使用，避免单测污染用户真实剪贴板）。
    #[cfg(test)]
    test_clipboard: Mutex<Option<String>>,
}

impl Default for MacShellBridge {
    fn default() -> Self {
        Self {
            pending_chrome: Mutex::default(),
            backdrops: Mutex::default(),
            picker_requests: Mutex::default(),
            picker_counter: Mutex::default(),
            picker_results: Mutex::default(),
            menu_requests: Mutex::default(),
            signal_cache: Mutex::default(),
            pending_signals: Mutex::default(),
            accesskit_updates: Mutex::default(),
            dropped_accesskit_updates: std::sync::atomic::AtomicU64::new(0),
            ime_caret_rect: Mutex::default(),
            clipboard_authorized: std::sync::atomic::AtomicBool::new(true),
            file_dialog_authorized: std::sync::atomic::AtomicBool::new(false),
            dark_mode: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            test_clipboard: Mutex::default(),
        }
    }
}

/// AppKit 无障碍偏好快照(E-M12l §2.1 三开关)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalSnapshot {
    /// 「增强对比度」开关。
    pub contrast: bool,
    /// 「减弱动态效果」开关。
    pub reduce_motion: bool,
    /// 「降低透明度」开关。
    pub reduce_transparency: bool,
}

/// 快照 diff 语义(纯函数,E-M12l §2.3):首拍也产出(订阅即对齐系统现状),
/// 之后仅产变化的轴;对照 E-M12i 的四变体映射,GLASS_RESTORED 与内核
/// `AdaptiveEnvironment` 默认 0.6 一致。
pub(crate) const GLASS_RESTORED: f32 = 0.6;

pub(crate) fn diff_snapshot(
    cache: Option<SignalSnapshot>,
    snap: SignalSnapshot,
) -> Vec<EnvironmentSignal> {
    let mut signals = Vec::new();
    let Some(prev) = cache else {
        signals.push(EnvironmentSignal::ContrastModeChanged(if snap.contrast {
            ContrastMode::ForcedColors
        } else {
            ContrastMode::Standard
        }));
        signals.push(EnvironmentSignal::ReducedMotionChanged(snap.reduce_motion));
        signals.push(EnvironmentSignal::GlassOpacityChanged(
            if snap.reduce_transparency {
                0.0
            } else {
                GLASS_RESTORED
            },
        ));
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
    if prev.reduce_transparency != snap.reduce_transparency {
        signals.push(EnvironmentSignal::GlassOpacityChanged(
            if snap.reduce_transparency {
                0.0
            } else {
                GLASS_RESTORED
            },
        ));
    }
    signals
}

/// 待处理的文件选择器请求队列。
type PickerRequestQueue = Vec<(u64, FilePickerRequest)>;

/// 文件选择结果:request_id → 路径列表(取消为空表)。
type PickerResultMap = BTreeMap<u64, Vec<String>>;

/// 待应用的合成器背景意图队列(区域、圆角、材质)。
type BackdropQueue = Vec<(Rect, f32, NativeBackdrop)>;

impl MacShellBridge {
    /// 取走全部挂起壳层/背景/菜单/文件选择/环境信号/IME/无障碍意图并应用到表面(主线程调用)。
    pub fn drain_into(&self, surface: &mut MacSurface) {
        if let Some(spec) = self.take_window_chrome()
            && !surface.apply_window_chrome(&spec)
            && let Ok(mut slot) = self.pending_chrome.lock()
            && slot.is_none()
        {
            // Keep the queued title until a window opens.
            *slot = Some(spec);
        }
        for (region, radius, material) in self.take_backdrops() {
            let _applied = surface.apply_backdrop(region, radius, material);
        }
        if let Some(tree) = self.take_last_menu() {
            surface.apply_menu(&tree);
        }
        self.drain_pickers_if_main();
        self.drain_environment_signals_from_surface(surface);
        if let Some(rect) = self.take_ime_caret_rect() {
            surface.update_ime_caret_rect(forma_runtime::ImeCursorRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            });
        }
        // AccessKit 更新按 FIFO 主线程生效(E-M12n §2.2),由 `MacSurface::apply_accesskit`
        // 同步到 `NSAccessibilityElement` 层级与 VoiceOver 通知。
        for update in self.take_accesskit_updates() {
            surface.apply_accesskit(&update);
        }
    }

    /// 一次性取走全部挂起 AccessKit 更新(FIFO)。
    pub fn take_accesskit_updates(&self) -> Vec<AccessKitTreeUpdate> {
        self.accesskit_updates
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// 一次性取走累计丢弃的 AccessKit 更新数(E-M12n §2.3)。
    pub fn take_accesskit_dropped(&self) -> u64 {
        self.dropped_accesskit_updates
            .swap(0, std::sync::atomic::Ordering::Relaxed)
    }

    /// 通过已绑定主线程的 `MacSurface` 轮询深色外观与 `NSWorkspace` 无障碍偏好并 diff 入队。
    fn drain_environment_signals_from_surface(&self, surface: &MacSurface) {
        let dark = surface.is_dark_mode();
        self.dark_mode
            .store(dark, std::sync::atomic::Ordering::Relaxed);
        let snap = surface.read_accessibility_snapshot();
        let Ok(mut cache) = self.signal_cache.lock() else {
            return;
        };
        let signals = diff_snapshot(cache.take(), snap);
        *cache = Some(snap);
        drop(cache);
        if let Ok(mut m) = self.pending_signals.lock() {
            m.extend(signals);
        }
    }

    /// 处理挂起文件选择请求;非主线程(NSOpenPanel 前提不成立)保留请求返回 false。
    fn drain_pickers_if_main(&self) -> bool {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return false;
        };
        for (request_id, req) in self.take_picker_requests() {
            let paths = crate::macos::ffi::run_open_panel(mtm, &req);
            if let Ok(mut m) = self.picker_results.lock() {
                m.insert(request_id, paths);
            }
        }
        true
    }

    /// 查询当前 macOS 应用有效外观是否为深色模式（主线程实时读取并刷新缓存，非主线程读缓存）。
    pub fn is_dark_mode(&self) -> bool {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let dark = crate::macos::ffi::is_dark_mode(mtm);
            self.dark_mode
                .store(dark, std::sync::atomic::Ordering::Relaxed);
            return dark;
        }
        self.dark_mode.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 取走一次文件选择结果(按 request_id,取后即删)。
    pub fn take_picker_result(&self, request_id: u64) -> Option<Vec<String>> {
        let mut m = self.picker_results.lock().ok()?;
        m.remove(&request_id)
    }

    fn take_backdrops(&self) -> Vec<(Rect, f32, NativeBackdrop)> {
        match self.backdrops.lock() {
            Ok(mut q) => std::mem::take(&mut q),
            Err(_) => Vec::new(),
        }
    }

    fn take_picker_requests(&self) -> Vec<(u64, FilePickerRequest)> {
        match self.picker_requests.lock() {
            Ok(mut q) => std::mem::take(&mut q),
            Err(_) => Vec::new(),
        }
    }

    /// 设置剪贴板授权状态（非授信 Agent 上下文应设为 `false`）。
    #[allow(dead_code)]
    pub fn set_clipboard_authorized(&self, authorized: bool) {
        self.clipboard_authorized
            .store(authorized, std::sync::atomic::Ordering::Relaxed);
    }

    /// 设置原生文件对话框授权状态。
    #[allow(dead_code)]
    pub fn set_file_dialog_authorized(&self, authorized: bool) {
        self.file_dialog_authorized
            .store(authorized, std::sync::atomic::Ordering::Relaxed);
    }

    /// 取走最近一次更新的 IME 光标矩形。
    #[allow(dead_code)]
    pub fn take_ime_caret_rect(&self) -> Option<Rect> {
        self.ime_caret_rect.lock().ok().and_then(|mut g| g.take())
    }

    /// 取走最近一次挂起的窗口壳层规格（标题等，覆盖式）。
    pub fn take_window_chrome(&self) -> Option<WindowChromeSpec> {
        self.pending_chrome.lock().ok().and_then(|mut g| g.take())
    }

    /// 取走最后一条菜单请求(菜单是覆盖式状态,连续同步只保留最新)。
    pub fn take_last_menu(&self) -> Option<CommandTree> {
        let mut q = self.menu_requests.lock().ok()?;
        q.pop()
    }
}

impl OsShellBridge for MacShellBridge {
    fn sync_window_chrome(&self, spec: &WindowChromeSpec) {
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
        // macOS 三种意图均可表达(Acrylic/Mica 映射 + None 撤除),恒 true;
        // 队列锁不可用时静默丢弃属降级路径(桥接仅诊断用),保持契约不 panic。
        if let Ok(mut q) = self.backdrops.lock() {
            q.push((region, radius, material));
        }
        true
    }

    fn sync_global_menu_bar(&self, commands: &CommandTree) {
        // 菜单是应用级覆盖式状态:同帧多次同步只需保留最后一条(E-M12m §2.3)。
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
        // Queue for main-thread drain_into so cross-thread calls never miss thread-local IME_STATE.
        if let Ok(mut slot) = self.ime_caret_rect.lock() {
            *slot = Some(rect);
        }
    }

    fn read_clipboard(&self) -> Option<String> {
        if !self
            .clipboard_authorized
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return None;
        }
        #[cfg(test)]
        {
            self.test_clipboard.lock().ok().and_then(|g| g.clone())
        }
        #[cfg(not(test))]
        {
            let mtm = objc2::MainThreadMarker::new()?;
            crate::macos::ffi::read_pasteboard_text(mtm)
        }
    }

    fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        let authorized = self
            .clipboard_authorized
            .load(std::sync::atomic::Ordering::Relaxed);
        crate::guard_clipboard_write(authorized, text)?;
        #[cfg(test)]
        {
            if let Ok(mut slot) = self.test_clipboard.lock() {
                *slot = Some(text.to_owned());
            }
            Ok(())
        }
        #[cfg(not(test))]
        {
            let Some(mtm) = objc2::MainThreadMarker::new() else {
                return Err(forma_runtime::capability_denied(
                    "clipboard",
                    "NSPasteboard requires the main thread",
                ));
            };
            crate::macos::ffi::write_pasteboard_text(mtm, text)
        }
    }

    fn open_file_dialog(&mut self, req: &FileDialogRequest) -> Result<Vec<String>, FormaError> {
        let authorized = self
            .file_dialog_authorized
            .load(std::sync::atomic::Ordering::Relaxed);
        crate::guard_file_dialog(authorized, req)?;
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return Err(forma_runtime::capability_denied(
                "file_dialog",
                "NSOpenPanel requires the main thread",
            ));
        };
        Ok(crate::macos::ffi::run_open_panel_dialog(mtm, req))
    }

    fn push_accesskit_update(&self, update: &AccessKitTreeUpdate) {
        // 背压策略(E-M12n §2.1):队满丢最旧 + 计数,推送线程永不阻塞。
        let Ok(mut q) = self.accesskit_updates.lock() else {
            return;
        };
        if q.len() >= forma_kernel::MAX_PENDING_ACCESSKIT_UPDATES {
            q.remove(0);
            self.dropped_accesskit_updates
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        q.push(update.clone());
    }

    fn subscribe_environment_signals(&self, _sink: EnvSignalSink) {}

    /// 取走平台累积环境信号(内核 trait 覆写,E-M12l §2.3)。
    fn take_environment_signals(&self) -> Vec<EnvironmentSignal> {
        match self.pending_signals.lock() {
            Ok(mut m) => std::mem::take(&mut *m),
            Err(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::CommandItem;

    fn req(allow_multiple: bool) -> FilePickerRequest {
        FilePickerRequest { allow_multiple }
    }

    #[test]
    fn first_snapshot_emits_all_three_axes() {
        let snap = SignalSnapshot {
            contrast: true,
            reduce_motion: true,
            reduce_transparency: true,
        };
        let signals = diff_snapshot(None, snap);
        assert_eq!(signals.len(), 3);
        assert!(matches!(
            signals[0],
            EnvironmentSignal::ContrastModeChanged(ContrastMode::ForcedColors)
        ));
        assert!(matches!(
            signals[1],
            EnvironmentSignal::ReducedMotionChanged(true)
        ));
        assert!(matches!(
            signals[2],
            EnvironmentSignal::GlassOpacityChanged(0.0)
        ));
    }

    #[test]
    fn unchanged_snapshot_emits_nothing() {
        let snap = SignalSnapshot {
            contrast: false,
            reduce_motion: false,
            reduce_transparency: false,
        };
        assert!(diff_snapshot(Some(snap), snap).is_empty());
    }

    #[test]
    fn single_axis_change_emits_only_that_axis() {
        let prev = SignalSnapshot {
            contrast: false,
            reduce_motion: false,
            reduce_transparency: false,
        };
        let next = SignalSnapshot {
            contrast: false,
            reduce_motion: true,
            reduce_transparency: false,
        };
        let signals = diff_snapshot(Some(prev), next);
        assert_eq!(signals.len(), 1);
        assert!(matches!(
            signals[0],
            EnvironmentSignal::ReducedMotionChanged(true)
        ));
    }

    #[test]
    fn transparency_restore_maps_to_default_glass_opacity() {
        let reduced = SignalSnapshot {
            contrast: false,
            reduce_motion: false,
            reduce_transparency: true,
        };
        let restored = SignalSnapshot {
            contrast: false,
            reduce_motion: false,
            reduce_transparency: false,
        };
        let signals = diff_snapshot(Some(reduced), restored);
        assert_eq!(signals.len(), 1);
        assert!(matches!(
            signals[0],
            EnvironmentSignal::GlassOpacityChanged(0.6)
        ));
    }

    #[test]
    fn picker_requests_queue_in_order_with_monotonic_ids() {
        let bridge = MacShellBridge::default();
        let f1 = bridge.open_native_file_picker(req(false));
        let f2 = bridge.open_native_file_picker(req(true));
        assert_eq!(f2.request_id, f1.request_id + 1);
        let q = bridge.take_picker_requests();
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].0, f1.request_id);
        assert_eq!(q[1].0, f2.request_id);
        assert!(q[1].1.allow_multiple);
    }

    #[test]
    fn picker_result_slot_is_take_once_by_request_id() {
        let bridge = MacShellBridge::default();
        if let Ok(mut m) = bridge.picker_results.lock() {
            m.insert(7, vec!["/tmp/a.txt".to_string()]);
        }
        assert_eq!(
            bridge.take_picker_result(7),
            Some(vec!["/tmp/a.txt".to_string()])
        );
        assert_eq!(bridge.take_picker_result(7), None);
        assert_eq!(bridge.take_picker_result(9), None);
    }

    #[test]
    fn menu_requests_keep_only_last_on_drain() {
        let bridge = MacShellBridge::default();
        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![CommandItem::leaf("q", "Quit", true)],
        });
        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![
                CommandItem::leaf("q", "Quit", true),
                CommandItem::submenu("File", vec![CommandItem::leaf("open", "Open…", true)]),
            ],
        });
        let tree = bridge.take_last_menu().expect("menu queued");
        assert_eq!(tree.items.len(), 2);
        assert!(tree.items[1].children.iter().any(|c| c.id == "open"));
        assert_eq!(bridge.take_last_menu(), None);
    }

    #[test]
    fn drain_off_main_thread_defers_picker_requests() {
        // 测试线程不是主线程:drain 必须原样保留请求、不触 NSOpenPanel、不写结果。
        let bridge = MacShellBridge::default();
        let future = bridge.open_native_file_picker(req(false));
        assert!(!bridge.drain_pickers_if_main());
        let q = bridge.take_picker_requests();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].0, future.request_id);
        assert_eq!(bridge.take_picker_result(future.request_id), None);
    }

    #[test]
    fn accesskit_queue_drops_oldest_when_full() {
        let bridge = MacShellBridge::default();
        for i in 0..6u8 {
            bridge.push_accesskit_update(&AccessKitTreeUpdate {
                serialized: vec![i],
            });
        }
        let updates = bridge.take_accesskit_updates();
        assert_eq!(updates.len(), 4, "容量护栏 4 条");
        assert_eq!(
            updates.iter().map(|u| u.serialized[0]).collect::<Vec<_>>(),
            vec![2, 3, 4, 5],
            "队满丢最旧,保留最新 4 条"
        );
        assert_eq!(bridge.take_accesskit_dropped(), 2, "丢弃计数 = 2");
    }

    #[test]
    fn accesskit_updates_apply_in_fifo_order_on_drain() {
        let bridge = MacShellBridge::default();
        for i in 0..3u8 {
            bridge.push_accesskit_update(&AccessKitTreeUpdate {
                serialized: vec![i],
            });
        }
        assert_eq!(bridge.take_accesskit_dropped(), 0, "未超容量无丢弃");
        let updates = bridge.take_accesskit_updates();
        assert_eq!(
            updates.iter().map(|u| u.serialized[0]).collect::<Vec<_>>(),
            vec![0, 1, 2],
            "FIFO 生效序"
        );
        assert!(bridge.take_accesskit_updates().is_empty(), "取走后队列清空");
    }

    #[test]
    fn accesskit_dropped_telemetry_taken_once() {
        let bridge = MacShellBridge::default();
        for _ in 0..6u8 {
            bridge.push_accesskit_update(&AccessKitTreeUpdate {
                serialized: vec![1],
            });
        }
        assert_eq!(bridge.take_accesskit_dropped(), 2);
        assert_eq!(bridge.take_accesskit_dropped(), 0, "计数一次性取走");
    }

    #[test]
    fn clipboard_roundtrips_utf8_and_rejects_over_4mib() {
        let mut bridge = MacShellBridge::default();
        bridge.set_clipboard_authorized(true);
        let sample = "中文剪贴板 UTF-8 ✓";
        bridge.write_clipboard(sample).unwrap();
        assert_eq!(bridge.read_clipboard().as_deref(), Some(sample));

        let oversized = "x".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            bridge.write_clipboard(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(
            bridge.read_clipboard().as_deref(),
            Some(sample),
            "oversized write must leave clipboard unchanged"
        );
    }

    #[test]
    fn open_file_dialog_denies_unauthorized_context() {
        let mut bridge = MacShellBridge::default();
        let req = FileDialogRequest {
            title: "Open".to_owned(),
            allow_multiple: false,
            extensions: vec!["rs".to_owned()],
        };
        assert!(matches!(
            bridge.open_file_dialog(&req),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn macos_a11y_reverse_press_dispatches_target_and_ignores_stale_node_id() {
        let live = [(42u64 << 32) | 3];
        assert!(
            crate::resolve_a11y_reverse_action(live[0], &live, forma_runtime::AxAction::Press)
                .is_some()
        );
        assert!(
            crate::resolve_a11y_reverse_action(
                (99u64 << 32) | 1,
                &live,
                forma_runtime::AxAction::Press
            )
            .is_none()
        );
    }

    #[test]
    fn window_chrome_requests_keep_only_last_on_drain() {
        let bridge = MacShellBridge::default();
        bridge.sync_window_chrome(&WindowChromeSpec {
            title: "First".to_owned(),
        });
        bridge.sync_window_chrome(&WindowChromeSpec {
            title: "Second".to_owned(),
        });
        assert_eq!(
            bridge.take_window_chrome().map(|s| s.title),
            Some("Second".to_owned())
        );
        assert!(bridge.take_window_chrome().is_none());
    }

    #[test]
    fn drain_into_applies_chrome_backdrop_menu_signals_and_accesskit() {
        use forma_kernel::{AccessibilityTree, NodeId, Role};
        use forma_runtime::{Surface, WindowSpec};

        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        let mut surface = MacSurface::new(mtm);
        let bridge = MacShellBridge::default();

        // Chrome queued before a window opens stays pending until drain_into finds an open window.
        bridge.sync_window_chrome(&WindowChromeSpec {
            title: "Wave25B2 Title".to_owned(),
        });
        bridge.drain_into(&mut surface);
        assert_eq!(
            bridge.take_environment_signals().len(),
            3,
            "first snapshot emits all three axes"
        );
        assert_eq!(bridge.is_dark_mode(), surface.is_dark_mode());

        let id = surface
            .open(&WindowSpec {
                title: "Initial".to_owned(),
                width: 320,
                height: 240,
                scale_factor: 1.0,
            })
            .unwrap();
        assert!(bridge.attach_compositor_backdrop(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 80.0,
            },
            8.0,
            NativeBackdrop::Mica,
        ));
        bridge.sync_global_menu_bar(&CommandTree {
            root_label: "App".to_owned(),
            items: vec![CommandItem::leaf("quit", "Quit", true)],
        });
        let mut tree = AccessibilityTree::default();
        tree.register(
            NodeId {
                index: 1,
                generation: 1,
            },
            Role::Button,
            "OK",
        )
        .unwrap();
        let update = tree.take_tree_update().unwrap();
        bridge.push_accesskit_update(&AccessKitTreeUpdate {
            serialized: forma_runtime::encode_tree_update(&update, &tree),
        });

        bridge.drain_into(&mut surface);

        let win = surface.window_state(id).unwrap();
        assert_eq!(win.window.title().to_string(), "Wave25B2 Title");
        assert!(win.effect.is_some());
        assert!(surface.accesskit_live());
        assert_eq!(surface.accessibility_elements().len(), 1);
        assert!(bridge.take_window_chrome().is_none());
        assert!(bridge.take_last_menu().is_none());
        assert!(bridge.take_accesskit_updates().is_empty());
        assert!(
            bridge.take_environment_signals().is_empty(),
            "unchanged snapshot emits no duplicate signals"
        );

        surface.close(id).unwrap();
    }
}
