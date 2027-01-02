//! FormaUI 统一跨平台壳层后端(ADR-018):纯 `rlib` 聚合 macOS、Win32、Linux(GTK4)、
//! iOS、Android、HarmonyOS 与 Web(Canvas2D)七端实现。
//!
//! 安全边界(ADR-018 §5):
//! - 全 crate 默认 `unsafe_code = "deny"`;
//! - 仅各原生平台子模块的 `ffi.rs` 允许 `#![allow(unsafe_code)]`;
//! - `web` 子模块零 `unsafe`;
//! - 非目标平台编译为签名一致、能力恒返回 `CapabilityDenied` 的空壳,纯 Rust 逻辑全平台可测。

use std::num::NonZeroUsize;

/// 安全的非空不透明原生窗口句柄(禁止在 crate 外由安全代码伪造地址)。
///
/// 外部仅能通过目标平台提供的 `unsafe fn window_handle_from_raw(ptr)` 构造。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueWindowHandle(NonZeroUsize);

impl OpaqueWindowHandle {
    #[cfg_attr(
        not(any(
            target_os = "android",
            all(target_os = "linux", target_env = "ohos"),
            all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生层句柄(如 `CALayer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueLayerHandle(NonZeroUsize);

impl OpaqueLayerHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生输入队列句柄(如 `AInputQueue`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueInputQueueHandle(NonZeroUsize);

impl OpaqueInputQueueHandle {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生帧缓冲句柄(如 `CVPixelBuffer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueBufferHandle(NonZeroUsize);

impl OpaqueBufferHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// Android NDK 平台后端。
pub mod android;
/// 跨平台后端共享的零 `unsafe` 辅助模块(空壳宏、像素拷贝与窗口表核心)。
pub(crate) mod common;
/// HarmonyOS NativeWindow 平台后端。
pub mod harmonyos;
/// Platform-agnostic hybrid native view geometry, RAII handles, and registry (`SPEC-V4-06-R1`).
pub mod hybrid;
/// iOS CoreVideo/CoreFoundation 平台后端。
pub mod ios;
/// Linux GTK4 桌面平台后端。
pub mod linux;
/// macOS Cocoa/AppKit 平台后端。
pub mod macos;
/// Unified desktop/OS shell integration trait, specs, and sound RAII handles (`SPEC-V4-04-R5`).
pub mod shell;
/// Web Canvas2D/WebGPU 平台后端(零 `unsafe`)。
pub mod web;
/// Windows Win32 平台后端。
pub mod win32;

pub use hybrid::{
    NativeViewHandle, NativeViewRegistry, ResolvedNativeGeometry, resolve_native_geometry,
};
pub use shell::{
    GlobalHotkeyHandle, GlobalHotkeySpec, MAX_DEEP_LINK_URI_BYTES, MAX_SHELL_EVENT_QUEUE,
    NativePopupHandle, NativePopupKind, NativePopupSpec, NotificationSpec, OsPermissionBridge,
    OsShell, PermissionKind, PermissionStatus, SaveFileDialogSpec, TrayHandle, TrayMenuItem,
    TraySpec, parse_deep_link_uri,
};

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub use common::{DisplaySubpixelInfo, SubpixelSource};

/// Query the active host display LCD subpixel order plus diagnostic fallback flag (`SPEC-V6-05-R3`, `IC-02`).
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
#[must_use]
pub fn query_display_subpixel_info() -> DisplaySubpixelInfo {
    #[cfg(target_os = "macos")]
    {
        macos::query_display_subpixel_info()
    }
    #[cfg(windows)]
    {
        win32::query_display_subpixel_info()
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        linux::query_display_subpixel_info()
    }
    #[cfg(not(any(
        target_os = "macos",
        windows,
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
        common::resolve_display_subpixel_info(None, None, env_val.as_deref())
    }
}

/// Apply the host display subpixel order (or an explicit override) to a [`forma_render::CpuBackend`].
#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub fn apply_display_subpixel_order(
    backend: &mut forma_render::CpuBackend,
    explicit: Option<forma_render::subpixel::SubpixelOrder>,
) -> DisplaySubpixelInfo {
    #[cfg(target_os = "macos")]
    {
        macos::configure_cpu_subpixel_order(backend, explicit)
    }
    #[cfg(windows)]
    {
        win32::configure_cpu_subpixel_order(backend, explicit)
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        linux::configure_cpu_subpixel_order(backend, explicit)
    }
    #[cfg(not(any(
        target_os = "macos",
        windows,
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let env_val = std::env::var("FORMA_SUBPIXEL_ORDER").ok();
        let info = common::resolve_display_subpixel_info(None, explicit, env_val.as_deref());
        common::apply_subpixel_order(backend, info)
    }
}

/// 查询当前宿主系统区域（规范化非空 BCP 47 标签，如 `"en-US"`、`"zh-CN"`、`"ar-SA"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(target_os = "macos")]
    {
        macos::query_system_locale()
    }
    #[cfg(windows)]
    {
        win32::query_system_locale()
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        linux::query_system_locale()
    }
    #[cfg(target_os = "ios")]
    {
        ios::query_system_locale()
    }
    #[cfg(target_os = "android")]
    {
        android::query_system_locale()
    }
    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    {
        harmonyos::query_system_locale()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::query_system_locale()
    }
    #[cfg(not(any(
        target_os = "macos",
        windows,
        target_os = "linux",
        target_os = "ios",
        target_os = "android",
        target_arch = "wasm32"
    )))]
    {
        common::locale::FALLBACK_LOCALE.to_owned()
    }
}

/// Idempotently registers `forma_platform::query_system_locale` into `forma_runtime`.
pub(crate) fn install_system_locale_provider() {
    let _ = forma_runtime::register_system_locale_provider(query_system_locale);
}

/// 校验字符串是否符合基础 BCP 47 语言标签语法。
#[must_use]
pub fn is_valid_bcp47(tag: &str) -> bool {
    common::locale::is_valid_bcp47(tag)
}

/// 桌面 CJK 输入法纯安全状态机（macOS / Win32 / Linux / Wayland 共用，SPEC-V3-02-R2）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeBridgeState {
    composing: bool,
    preedit: String,
    cursor_utf16: u32,
    cursor_rect: Option<forma_runtime::ImeCursorRect>,
    committed: Vec<String>,
    undo_snapshots: Vec<String>,
    text: String,
}

impl ImeBridgeState {
    /// 构造空闲输入法状态机。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            composing: false,
            preedit: String::new(),
            cursor_utf16: 0,
            cursor_rect: None,
            committed: Vec::new(),
            undo_snapshots: Vec::new(),
            text: String::new(),
        }
    }

    /// 更新预编辑文本；空串视为取消组合并清理高亮，不污染撤销栈。
    pub fn set_preedit(&mut self, text: &str, cursor_utf16: u32) -> forma_runtime::ImeEvent {
        if text.is_empty() {
            let was_composing = self.composing || !self.preedit.is_empty();
            self.composing = false;
            self.preedit.clear();
            self.cursor_utf16 = 0;
            if was_composing {
                return forma_runtime::ImeEvent::Cancel;
            }
            return forma_runtime::ImeEvent::Preedit(String::new());
        }
        self.composing = true;
        self.preedit = text.to_owned();
        self.cursor_utf16 = cursor_utf16.min(text.encode_utf16().count() as u32);
        forma_runtime::ImeEvent::Preedit(self.preedit.clone())
    }

    /// 提交最终文本（单步入撤销栈），并清空当前预编辑。
    pub fn commit(&mut self, text: &str) -> forma_runtime::ImeEvent {
        self.undo_snapshots.push(self.text.clone());
        self.text.push_str(text);
        self.committed.push(text.to_owned());
        self.composing = false;
        self.preedit.clear();
        self.cursor_utf16 = 0;
        forma_runtime::ImeEvent::Commit(text.to_owned())
    }

    /// 显式取消组合并保留原文本与撤销栈。
    pub fn cancel(&mut self) -> forma_runtime::ImeEvent {
        self.composing = false;
        self.preedit.clear();
        self.cursor_utf16 = 0;
        forma_runtime::ImeEvent::Cancel
    }

    /// 撤销最近一次提交。
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_snapshots.pop() else {
            return false;
        };
        self.text = prev;
        true
    }

    /// 更新来自引擎 P7 的候选窗光标矩形。
    pub fn set_cursor_rect(&mut self, rect: forma_runtime::ImeCursorRect) {
        self.cursor_rect = Some(rect);
    }

    /// 当前是否处于预编辑组合态。
    #[must_use]
    pub const fn is_composing(&self) -> bool {
        self.composing
    }

    /// 当前预编辑文本副本。
    #[must_use]
    pub fn preedit(&self) -> String {
        self.preedit.clone()
    }

    /// 当前 UTF-16 光标偏移。
    #[must_use]
    pub const fn cursor_utf16(&self) -> u32 {
        self.cursor_utf16
    }

    /// 当前文本内容副本。
    #[must_use]
    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// 最新候选窗光标矩形。
    #[must_use]
    pub const fn cursor_rect(&self) -> Option<forma_runtime::ImeCursorRect> {
        self.cursor_rect
    }

    /// 已提交历史条数。
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo_snapshots.len()
    }
}

/// 跨端剪贴板写入守卫：校验授权上下文与 `<= 4 MiB` 字节上限（SPEC-V3-02-R3）。
///
/// # Errors
/// 未授权返回 [`forma_kernel::FormaError::CapabilityDenied`]；
/// 载荷超过 [`forma_kernel::MAX_CLIPBOARD_BYTES`] 返回 [`forma_kernel::FormaError::InvalidOperation`]。
pub fn guard_clipboard_write(authorized: bool, text: &str) -> Result<(), forma_kernel::FormaError> {
    if !authorized {
        return Err(forma_runtime::capability_denied(
            "clipboard",
            "clipboard write denied for unauthorized context",
        ));
    }
    forma_kernel::validate_clipboard_text(text)
}

/// 跨端富剪贴板写入守卫：校验授权上下文与 [`forma_kernel::ClipboardPayload`] 全部字段边界（`SPEC-V4-04-R2`）。
///
/// # Errors
/// 未授权返回 [`forma_kernel::FormaError::CapabilityDenied`]；
/// 载荷非法或超限返回 [`forma_kernel::FormaError::InvalidOperation`]。
pub fn guard_clipboard_payload_write(
    authorized: bool,
    payload: &forma_kernel::ClipboardPayload,
) -> Result<(), forma_kernel::FormaError> {
    if !authorized {
        return Err(forma_runtime::capability_denied(
            "clipboard",
            "clipboard write denied for unauthorized context",
        ));
    }
    payload.validate()
}

/// 跨端文件对话框授权守卫（SPEC-V3-02-R3）。
///
/// # Errors
/// 未授权返回 [`forma_kernel::FormaError::CapabilityDenied`]。
pub fn guard_file_dialog(
    authorized: bool,
    req: &forma_kernel::FileDialogRequest,
) -> Result<(), forma_kernel::FormaError> {
    if !authorized {
        return Err(forma_runtime::capability_denied(
            "file_dialog",
            "file dialog denied for unauthorized context",
        ));
    }
    if req.title.is_empty() {
        return Err(forma_kernel::FormaError::InvalidOperation {
            reason: "file dialog title must not be empty".to_owned(),
        });
    }
    Ok(())
}

/// 过滤并解析原生无障碍反向动作；过期/未挂载节点 ID 安全忽略返回 `None`（SPEC-V3-02-R4）。
#[must_use]
pub fn resolve_a11y_reverse_action(
    node_id: u64,
    live_nodes: &[u64],
    action: forma_runtime::AxAction,
) -> Option<(forma_kernel::NodeId, forma_runtime::AxAction)> {
    if !live_nodes.contains(&node_id) {
        return None;
    }
    let unpacked = forma_kernel::NodeId {
        index: (node_id >> 32) as u32,
        generation: node_id as u32,
    };
    Some((unpacked, action))
}

/// 跨端 VSync 帧节拍调度器（桌面 display-link / frame callback 纯安全抽象）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VsyncScheduler {
    interval_ns: u64,
    last_present_ns: Option<u64>,
}

impl VsyncScheduler {
    /// 按目标刷新率（Hz）构造调度器；非法值钳制为 `60 Hz`。
    #[must_use]
    pub const fn new(refresh_hz: u32) -> Self {
        let hz = if refresh_hz == 0 { 60 } else { refresh_hz };
        Self {
            interval_ns: 1_000_000_000 / hz as u64,
            last_present_ns: None,
        }
    }

    /// 返回单帧目标间隔（纳秒）。
    #[must_use]
    pub const fn interval_ns(&self) -> u64 {
        self.interval_ns
    }

    /// 判断 `now_ns` 是否已到达下一呈现节拍。
    #[must_use]
    pub const fn should_present(&self, now_ns: u64) -> bool {
        match self.last_present_ns {
            None => true,
            Some(prev) => now_ns.saturating_sub(prev) >= self.interval_ns,
        }
    }

    /// 记录本次呈现时间戳并返回下一理想截止时间（纳秒）。
    pub fn mark_presented(&mut self, now_ns: u64) -> u64 {
        self.last_present_ns = Some(now_ns);
        now_ns.saturating_add(self.interval_ns)
    }

    /// 更新目标刷新率（Hz）并保留 `last_present_ns`；非法值 `0` 钳制为 `60 Hz`。
    pub fn set_refresh_hz(&mut self, refresh_hz: u32) {
        let hz = if refresh_hz == 0 { 60 } else { refresh_hz };
        self.interval_ns = (1_000_000_000 / hz as u64).max(1);
    }

    /// 以显式纳秒间隔构造调度器，并钳制为 `>= 1 ns`（`SPEC-V4-01-R4`）。
    #[must_use]
    pub const fn with_interval_ns(interval_ns: u64) -> Self {
        Self {
            interval_ns: if interval_ns == 0 { 1 } else { interval_ns },
            last_present_ns: None,
        }
    }
}

/// 当显示器未提供有效刷新周期时的默认回退刷新率（`SPEC-V4-01-R4`）。
pub const DEFAULT_VSYNC_REFRESH_HZ: f32 = 60.0;
pub(crate) const MIN_VSYNC_REFRESH_HZ: f32 = 1.0;
pub(crate) const MAX_VSYNC_REFRESH_HZ: f32 = 1_000.0;
pub(crate) const MIN_VSYNC_PERIOD_NS: u64 = 1_000_000;
pub(crate) const MAX_VSYNC_PERIOD_NS: u64 = 1_000_000_000;

/// 活动帧节拍源（用于诊断检查，`SPEC-V4-01-R4`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VsyncSource {
    /// 绑定到存活的原生显示同步句柄（`DwmFlush` / `CVDisplayLink` / `OH_NativeVSync`）。
    Native,
    /// 显示句柄不可用或原生调用失败，使用单调时钟 [`VsyncScheduler`] 回退。
    MonotonicFallback,
}

/// 驱动进入 [`VsyncSource::MonotonicFallback`] 的诊断原因（`SPEC-V4-01-R4`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VsyncFallbackReason {
    /// 无活动显示句柄或编译在非目标宿主平台。
    DisplayHandleUnavailable,
    /// 原生 VSync 对象创建或启动失败。
    NativeInitFailed,
    /// 原生周期/刷新率查询不可用、非有限或越界。
    NativePeriodUnavailable,
    /// 运行期 `request_next_tick` / `DwmFlush` 失败。
    NativeRequestFailed,
}

/// 统一原生 VSync 驱动契约（`SPEC-V4-01-R4`）。
pub trait VsyncDriver {
    /// 非阻塞排空下一已到达的 VSync 单调时间戳（ns）；无则 `None`。
    fn poll_tick_ns(&mut self) -> Option<u64>;

    /// 返回有限且为正的目标刷新率（Hz）。
    fn target_refresh_hz(&self) -> f32;

    /// 请求下一 VSync 节拍，或为回退定时器布防一次节拍。
    fn request_next_tick(&mut self);
}

#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;

/// 供 `Win32VsyncDriver`/`MacVsyncDriver`/`OhosVsyncDriver` 复用的纯安全节拍状态机。
#[derive(Debug)]
pub(crate) struct VsyncPacer {
    source: VsyncSource,
    fallback_reason: Option<VsyncFallbackReason>,
    refresh_hz: f32,
    scheduler: VsyncScheduler,
    fallback_requested: bool,
}

impl VsyncPacer {
    pub(crate) fn sanitize_refresh_hz(hz: f32) -> Option<f32> {
        (hz.is_finite() && (MIN_VSYNC_REFRESH_HZ..=MAX_VSYNC_REFRESH_HZ).contains(&hz))
            .then_some(hz)
    }

    pub(crate) fn period_ns_from_hz(hz: f32) -> Option<u64> {
        let valid_hz = Self::sanitize_refresh_hz(hz)?;
        let ns = (1_000_000_000.0_f64 / f64::from(valid_hz)).round() as u64;
        (MIN_VSYNC_PERIOD_NS..=MAX_VSYNC_PERIOD_NS)
            .contains(&ns)
            .then_some(ns)
    }

    pub(crate) fn hz_from_period_ns(period_ns: u64) -> Option<f32> {
        if !(MIN_VSYNC_PERIOD_NS..=MAX_VSYNC_PERIOD_NS).contains(&period_ns) {
            return None;
        }
        let hz = (1_000_000_000.0_f64 / period_ns as f64) as f32;
        Self::sanitize_refresh_hz(hz)
    }

    pub(crate) fn new_native(period_ns: u64, refresh_hz: f32) -> Self {
        Self {
            source: VsyncSource::Native,
            fallback_reason: None,
            refresh_hz,
            scheduler: VsyncScheduler::with_interval_ns(period_ns),
            fallback_requested: false,
        }
    }

    pub(crate) fn new_fallback(refresh_hz: f32, reason: VsyncFallbackReason) -> Self {
        let hz = Self::sanitize_refresh_hz(refresh_hz).unwrap_or(DEFAULT_VSYNC_REFRESH_HZ);
        let period_ns = Self::period_ns_from_hz(hz).unwrap_or(16_666_667);
        Self {
            source: VsyncSource::MonotonicFallback,
            fallback_reason: Some(reason),
            refresh_hz: hz,
            scheduler: VsyncScheduler::with_interval_ns(period_ns),
            fallback_requested: false,
        }
    }

    pub(crate) fn enter_fallback(&mut self, reason: VsyncFallbackReason) {
        self.source = VsyncSource::MonotonicFallback;
        self.fallback_reason = Some(reason);
        // Reset last_present_ns so switching from boot-time native timestamps to process-relative
        // monotonic_now_ns() cannot stall should_present via saturating subtraction returning 0.
        self.scheduler = VsyncScheduler::with_interval_ns(self.scheduler.interval_ns());
        self.fallback_requested = false;
    }

    pub(crate) const fn source(&self) -> VsyncSource {
        self.source
    }

    pub(crate) const fn fallback_reason(&self) -> Option<VsyncFallbackReason> {
        self.fallback_reason
    }

    pub(crate) const fn refresh_hz(&self) -> f32 {
        self.refresh_hz
    }

    pub(crate) const fn period_ns(&self) -> u64 {
        self.scheduler.interval_ns()
    }

    pub(crate) fn mark_native_tick(&mut self, ts_ns: u64) {
        let _ = self.scheduler.mark_presented(ts_ns);
    }

    pub(crate) fn request_fallback_tick(&mut self) {
        self.fallback_requested = true;
    }

    pub(crate) fn advance_fallback(&mut self, now_ns: u64) -> Option<u64> {
        if !self.fallback_requested || !self.scheduler.should_present(now_ns) {
            return None;
        }
        self.fallback_requested = false;
        let _ = self.scheduler.mark_presented(now_ns);
        Some(now_ns)
    }
}

/// 返回单调递增时间戳（纳秒）。`wasm32-unknown-unknown` 上返回 `0` 以避免
/// `std::time::Instant::now()` 在运行期触发 panic。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn monotonic_now_ns() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    let epoch = EPOCH.get_or_init(std::time::Instant::now);
    epoch.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
pub(crate) const fn monotonic_now_ns() -> u64 {
    0
}

/// 跨端表面销毁/重建时保留的应用会话快照（SPEC-V4-02-R2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStateSnapshot {
    /// 单调会话标识（跨表面重建保持不变）。
    pub session_id: u64,
    /// 当前活动路由路径或 router hash。
    pub route_path: String,
    /// 当前聚焦节点句柄（`index << 32 | generation`），无焦点时为 `None`。
    pub focus_node_raw: Option<u64>,
    /// 滚动容器偏移表 `(node_raw_id, offset_px)`。
    pub scroll_offsets: Vec<(u64, i32)>,
    /// 序列化应用状态 JSON 载荷。
    pub payload_json: String,
}

/// 跨端宿主投递给应用会话的系统级导航事件（SPEC-V4-02-R2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// 系统返回（如 Android `OnBackInvokedCallback`），请求弹出当前路由栈。
    NavigateBack,
}

/// 跨端表面附着/分离期间幂等保全 [`SessionStateSnapshot`] 的状态槽位（SPEC-V4-02-R2）。
///
/// 不变量：仅当 `attached == true` 时 `detach_and_save` 才采集并更新快照；
/// 已处于分离态时重复调用严格为 no-op，防止第二次销毁用空快照覆盖有效快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSnapshotSlot {
    attached: bool,
    snapshot: Option<SessionStateSnapshot>,
}

impl SessionSnapshotSlot {
    /// 构造处于分离态且无待恢复快照的初始槽位。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            attached: false,
            snapshot: None,
        }
    }

    /// 当前是否处于已附着有效表面态。
    #[must_use]
    pub const fn is_attached(&self) -> bool {
        self.attached
    }

    /// 标记表面附着并返回待恢复快照的 owned 副本（无 `<'a>` 借用返回）。
    ///
    /// 不在此处清空快照，避免重建/首帧失败时丢失状态；挂载成功后调用 [`Self::clear_snapshot`]。
    #[must_use]
    pub fn attach_and_snapshot(&mut self) -> Option<SessionStateSnapshot> {
        self.attached = true;
        self.snapshot.clone()
    }

    /// 在表面销毁时幂等保存快照。
    ///
    /// 若当前已分离（重复 `onSurfaceDestroyed`），直接返回 `false` 且不调用 `capture`。
    /// 若 `capture()` 返回 `None`，保留先前已保存的快照不被清空。
    pub fn detach_and_save(
        &mut self,
        capture: impl FnOnce() -> Option<SessionStateSnapshot>,
    ) -> bool {
        if !self.attached {
            return false;
        }
        self.attached = false;
        if let Some(snap) = capture() {
            self.snapshot = Some(snap);
        }
        true
    }

    /// 返回当前已保存快照的 owned 副本（无借用生命周期）。
    #[must_use]
    pub fn snapshot(&self) -> Option<SessionStateSnapshot> {
        self.snapshot.clone()
    }

    /// 清空已成功恢复或因永久销毁作废的快照。
    pub fn clear_snapshot(&mut self) {
        self.snapshot = None;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn opaque_handles_reject_zero_address() {
        assert!(OpaqueWindowHandle::from_raw_addr(0).is_none());
        assert!(OpaqueLayerHandle::from_raw_addr(0).is_none());
        assert!(OpaqueInputQueueHandle::from_raw_addr(0).is_none());
        assert!(OpaqueBufferHandle::from_raw_addr(0).is_none());
        assert_eq!(
            OpaqueWindowHandle::from_raw_addr(0x1000).unwrap().addr(),
            0x1000
        );
    }

    #[test]
    fn cjk_ime_preedit_commit_and_cancel_preserve_undo_history() {
        let mut ime = ImeBridgeState::new();
        assert_eq!(
            ime.set_preedit("zhong", 5),
            forma_runtime::ImeEvent::Preedit("zhong".into())
        );
        assert!(ime.is_composing());
        assert_eq!(
            ime.set_preedit("中", 1),
            forma_runtime::ImeEvent::Preedit("中".into())
        );
        assert_eq!(
            ime.commit("中"),
            forma_runtime::ImeEvent::Commit("中".into())
        );
        assert!(!ime.is_composing());
        assert_eq!(ime.text(), "中");
        assert_eq!(ime.undo_depth(), 1);

        // Cancel via empty preedit leaves text and undo stack clean.
        assert_eq!(
            ime.set_preedit("ni", 2),
            forma_runtime::ImeEvent::Preedit("ni".into())
        );
        assert_eq!(ime.set_preedit("", 0), forma_runtime::ImeEvent::Cancel);
        assert!(!ime.is_composing());
        assert_eq!(ime.text(), "中");
        assert_eq!(ime.undo_depth(), 1);
        assert!(ime.undo());
        assert_eq!(ime.text(), "");
    }

    #[test]
    fn a11y_reverse_press_dispatches_target_and_ignores_stale_node_id() {
        let live = [(5u64 << 32) | 2];
        let hit = resolve_a11y_reverse_action(live[0], &live, forma_runtime::AxAction::Press);
        assert_eq!(
            hit,
            Some((
                forma_kernel::NodeId {
                    index: 5,
                    generation: 2,
                },
                forma_runtime::AxAction::Press,
            ))
        );
        assert!(
            resolve_a11y_reverse_action((9u64 << 32) | 1, &live, forma_runtime::AxAction::Press)
                .is_none()
        );
    }

    #[test]
    fn vsync_scheduler_paces_frames_at_refresh_interval() {
        let mut sched = VsyncScheduler::new(60);
        assert!(sched.should_present(0));
        let next = sched.mark_presented(1_000_000);
        assert!(!sched.should_present(1_000_000 + 1_000_000));
        assert!(sched.should_present(next));
        sched.set_refresh_hz(u32::MAX);
        assert!(sched.interval_ns() >= 1);
    }

    #[test]
    fn surface_double_destroy_preserves_session_snapshot_idempotently() {
        fn classify_event(event: SessionEvent) -> &'static str {
            match event {
                SessionEvent::NavigateBack => "navigate_back",
            }
        }

        assert_eq!(classify_event(SessionEvent::NavigateBack), "navigate_back");

        let mut slot = SessionSnapshotSlot::new();
        assert!(!slot.is_attached());
        assert_eq!(slot.snapshot(), None);

        // Spurious destroy before first attach must be a no-op.
        let mut called_before_attach = false;
        assert!(!slot.detach_and_save(|| {
            called_before_attach = true;
            None
        }));
        assert!(!called_before_attach);
        assert_eq!(slot.snapshot(), None);

        // First attach + destroy captures the active snapshot.
        assert_eq!(slot.attach_and_snapshot(), None);
        assert!(slot.is_attached());
        let expected = SessionStateSnapshot {
            session_id: 42,
            route_path: String::from("/detail"),
            focus_node_raw: Some((7u64 << 32) | 3),
            scroll_offsets: vec![(11, 240), (19, 80)],
            payload_json: String::from(r#"{"mobile_tab":2}"#),
        };
        let captured = expected.clone();
        assert!(slot.detach_and_save(move || Some(captured)));
        assert!(!slot.is_attached());
        assert_eq!(slot.snapshot(), Some(expected.clone()));

        // Duplicate destroy while detached must not invoke capture or overwrite snapshot.
        let mut called_on_duplicate = false;
        assert!(!slot.detach_and_save(|| {
            called_on_duplicate = true;
            Some(SessionStateSnapshot {
                session_id: 0,
                route_path: String::new(),
                focus_node_raw: None,
                scroll_offsets: Vec::new(),
                payload_json: String::new(),
            })
        }));
        assert!(!called_on_duplicate);
        assert_eq!(slot.snapshot(), Some(expected.clone()));

        // Re-attach returns exact snapshot without clearing it until restore succeeds.
        assert_eq!(slot.attach_and_snapshot(), Some(expected.clone()));
        assert!(slot.is_attached());
        assert!(slot.detach_and_save(|| None));
        assert_eq!(slot.snapshot(), Some(expected));

        slot.clear_snapshot();
        assert_eq!(slot.snapshot(), None);
    }
}
