//! FormaUI 壳层 · Web 平台适配(L1)。
//!
//! 本 crate 是 [`forma_runtime::PresentTarget`] 的**唯一 Web 实现**:把引擎光栅化产出的
//! RGBA8 帧提交到 `<canvas>` 的 2D 上下文(规范锚点:core-engine §4.1 P6、§5.2 着色回读;
//! 总纲 L213-216)。
//!
//! 边界纪律:
//! - 只做「像素 → 画布」的拷贝,不布局、不缩放(缩放属 DLP/自适应层)。
//! - 平台栈(wasm-bindgen/web-sys)只在 `wasm32` 目标编译;宿主构建保持零平台依赖。
//! - 纯尺寸逻辑([`backing_size`])与平台无关,宿主侧也可测试。
#![deny(missing_docs)]
#![deny(unsafe_code)]

pub mod aria_mirror;
pub mod clipboard_dnd;
pub mod fuic_host;
pub mod hybrid;
pub mod mapping;
pub mod navigation;
pub mod scene_gpu;

#[cfg(target_arch = "wasm32")]
pub mod canvas;

pub mod worker;

#[cfg(target_arch = "wasm32")]
pub mod web_surface;

#[cfg(target_arch = "wasm32")]
pub use canvas::{CanvasTarget, WebGpuCanvasTarget};

#[cfg(all(target_arch = "wasm32", feature = "fuic-wasm-exports"))]
pub use fuic_host::{
    check_write_guard, drain_events, init_fuic_web_host, submit_fuic, tick_fuic_web_host,
};

#[cfg(all(target_arch = "wasm32", feature = "cpu", feature = "fuic-wasm-exports"))]
pub use fuic_host::{
    attach_fuic_canvas, dispatch_fuic_key, dispatch_fuic_pointer, register_fuic_font,
    render_fuic_frame,
};

#[cfg(target_arch = "wasm32")]
pub use web_surface::WebSurface;

pub use aria_mirror::{AriaMirrorNode, build_aria_mirror, role_to_aria};
pub use clipboard_dnd::{WebClipboardDndState, normalize_web_drop_uris};
pub use fuic_host::FuicWebHost;
pub use navigation::{RouteSubscription, WebNavigationHost, normalize_route};

use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};

static WEB_CLOSURE_LIVE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Number of live managed JS `Closure` handles held by Web `canvas`/`worker` slots
/// (`SPEC-V6-02-R5.4`). Shared single source of truth with `web::worker`.
#[must_use]
pub fn closure_live_count() -> usize {
    WEB_CLOSURE_LIVE_COUNT.load(Ordering::Relaxed)
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn track_closure_created() {
    WEB_CLOSURE_LIVE_COUNT.fetch_add(1, Ordering::Relaxed);
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn track_closure_dropped() {
    // Use compare_exchange_weak instead of fetch_update (deprecated in 1.99) or try_update (post-1.96 MSRV).
    let mut current = WEB_CLOSURE_LIVE_COUNT.load(Ordering::Relaxed);
    while current > 0 {
        match WEB_CLOSURE_LIVE_COUNT.compare_exchange_weak(
            current,
            current - 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(next) => current = next,
        }
    }
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
struct OnceClosurePairInner<T> {
    primary: Option<T>,
    secondary: Option<T>,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
fn clear_pair_inner<T>(cell: &RefCell<OnceClosurePairInner<T>>) {
    let removed = if let Ok(mut slot) = cell.try_borrow_mut() {
        let first = slot.primary.take();
        let second = slot.secondary.take();
        if first.is_some() {
            track_closure_dropped();
        }
        if second.is_some() {
            track_closure_dropped();
        }
        Some((first, second))
    } else {
        None
    };
    // Drop removed callbacks after releasing `RefMut` to avoid re-entrant borrow panics.
    drop(removed);
}

/// Non-`Clone` owner for a mutually exclusive pair of managed JS callbacks (`SPEC-V6-02-R5.4`).
/// Clearing via either callback or dropping the owner releases both callbacks immediately.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) struct OnceClosurePair<T> {
    inner: Rc<RefCell<OnceClosurePairInner<T>>>,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl<T> OnceClosurePair<T> {
    pub(crate) fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(OnceClosurePairInner {
                primary: None,
                secondary: None,
            })),
        }
    }

    pub(crate) fn downgrade(&self) -> OnceClosurePairWeak<T> {
        OnceClosurePairWeak {
            inner: Rc::downgrade(&self.inner),
        }
    }

    pub(crate) fn install(&self, primary: T, secondary: T) -> bool {
        let Ok(mut slot) = self.inner.try_borrow_mut() else {
            return false;
        };
        let prev_first = slot.primary.replace(primary);
        let prev_second = slot.secondary.replace(secondary);
        drop(slot);
        if prev_first.is_some() {
            track_closure_dropped();
        }
        if prev_second.is_some() {
            track_closure_dropped();
        }
        track_closure_created();
        track_closure_created();
        drop((prev_first, prev_second));
        true
    }

    pub(crate) fn inspect<R>(&self, f: impl FnOnce(Option<&T>, Option<&T>) -> R) -> Option<R> {
        let slot = self.inner.try_borrow().ok()?;
        Some(f(slot.primary.as_ref(), slot.secondary.as_ref()))
    }

    pub(crate) fn clear(&self) {
        clear_pair_inner(&self.inner);
    }

    #[cfg(test)]
    pub(crate) fn live_count(&self) -> usize {
        self.inner
            .try_borrow()
            .map(|slot| usize::from(slot.primary.is_some()) + usize::from(slot.secondary.is_some()))
            .unwrap_or(0)
    }
}

impl<T> Drop for OnceClosurePair<T> {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) struct OnceClosurePairWeak<T> {
    inner: Weak<RefCell<OnceClosurePairInner<T>>>,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl<T> OnceClosurePairWeak<T> {
    pub(crate) fn clear(&self) {
        if let Some(inner) = self.inner.upgrade() {
            clear_pair_inner(&inner);
        }
    }
}

/// Active presenter slot inside `WebGpuCanvasTarget` (independent of temporary `CpuPixels` 2D).
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebNegotiationSlot {
    Uninitialized,
    WebGpu,
    WebGl2,
    Canvas2d,
}

/// Pure-Rust plan emitted by [`plan_web_negotiation`].
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WebNegotiationPlan {
    Skip,
    Run(&'static [WebCanvasBackend]),
}

/// Single-tier probe/init outcome consumed by [`fold_web_negotiation_outcomes`].
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebTierOutcome {
    Ready,
    Unavailable,
    Error(String),
}

/// Folded state transition produced by [`fold_web_negotiation_outcomes`].
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebNegotiationResult {
    pub(crate) next_slot: WebNegotiationSlot,
    pub(crate) active_backend: WebCanvasBackend,
    pub(crate) implicit_canvas2d_from_cpu: bool,
    pub(crate) last_negotiation_error: Option<String>,
    pub(crate) mark_context_lost: Option<String>,
    pub(crate) mark_context_restored: bool,
}

/// Single source of truth for Web canvas backend negotiation state (`SPEC-V6-02-R3`).
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebNegotiationState {
    pub(crate) slot: WebNegotiationSlot,
    pub(crate) active_backend: WebCanvasBackend,
    pub(crate) implicit_canvas2d_from_cpu: bool,
    pub(crate) last_negotiation_error: Option<String>,
}

impl Default for WebNegotiationState {
    fn default() -> Self {
        Self {
            slot: WebNegotiationSlot::Uninitialized,
            active_backend: WebCanvasBackend::Canvas2d,
            implicit_canvas2d_from_cpu: false,
            last_negotiation_error: None,
        }
    }
}

const TIERS_ALL: &[WebCanvasBackend] = &[
    WebCanvasBackend::WebGpu,
    WebCanvasBackend::WebGl2,
    WebCanvasBackend::Canvas2d,
];
const TIERS_FROM_WEBGL2: &[WebCanvasBackend] =
    &[WebCanvasBackend::WebGl2, WebCanvasBackend::Canvas2d];
const TIERS_CANVAS2D_ONLY: &[WebCanvasBackend] = &[WebCanvasBackend::Canvas2d];

/// Decide which fallback tiers should run for the current negotiation slot and loss state.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) const fn plan_web_negotiation(
    slot: WebNegotiationSlot,
    _implicit_canvas2d_from_cpu: bool,
    context_lost: bool,
) -> WebNegotiationPlan {
    match (slot, context_lost) {
        (WebNegotiationSlot::Uninitialized, false) => WebNegotiationPlan::Run(TIERS_ALL),
        (WebNegotiationSlot::Uninitialized, true) => WebNegotiationPlan::Skip,
        (WebNegotiationSlot::WebGpu, true) => WebNegotiationPlan::Run(TIERS_FROM_WEBGL2),
        (WebNegotiationSlot::WebGl2, true) => WebNegotiationPlan::Run(TIERS_CANVAS2D_ONLY),
        (WebNegotiationSlot::WebGpu, false)
        | (WebNegotiationSlot::WebGl2, false)
        | (WebNegotiationSlot::Canvas2d, _) => WebNegotiationPlan::Skip,
    }
}

/// Fold ordered tier outcomes into the next negotiation state and loss-state transitions.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn fold_web_negotiation_outcomes(
    current_slot: WebNegotiationSlot,
    was_lost_gpu: bool,
    prior_loss_message: Option<String>,
    outcomes: &[(WebCanvasBackend, WebTierOutcome)],
) -> WebNegotiationResult {
    let mut last_error = prior_loss_message.filter(|s| !s.is_empty());
    for (tier, outcome) in outcomes {
        match outcome {
            WebTierOutcome::Ready => {
                let next_slot = match tier {
                    WebCanvasBackend::WebGpu => WebNegotiationSlot::WebGpu,
                    WebCanvasBackend::WebGl2 => WebNegotiationSlot::WebGl2,
                    WebCanvasBackend::Canvas2d => WebNegotiationSlot::Canvas2d,
                };
                return WebNegotiationResult {
                    next_slot,
                    active_backend: *tier,
                    implicit_canvas2d_from_cpu: false,
                    last_negotiation_error: last_error,
                    mark_context_lost: None,
                    mark_context_restored: was_lost_gpu,
                };
            }
            WebTierOutcome::Unavailable => {}
            WebTierOutcome::Error(msg) => {
                if !msg.is_empty() || last_error.is_none() {
                    last_error = Some(msg.clone());
                }
                if *tier == WebCanvasBackend::Canvas2d {
                    if current_slot == WebNegotiationSlot::WebGl2 {
                        return WebNegotiationResult {
                            next_slot: WebNegotiationSlot::WebGl2,
                            active_backend: WebCanvasBackend::WebGl2,
                            implicit_canvas2d_from_cpu: false,
                            last_negotiation_error: last_error,
                            mark_context_lost: Some(msg.clone()),
                            mark_context_restored: false,
                        };
                    }
                    return WebNegotiationResult {
                        next_slot: WebNegotiationSlot::Uninitialized,
                        active_backend: WebCanvasBackend::Canvas2d,
                        implicit_canvas2d_from_cpu: false,
                        last_negotiation_error: last_error,
                        mark_context_lost: Some(msg.clone()),
                        mark_context_restored: false,
                    };
                }
            }
        }
    }
    // Defensive fallback if a slice ends without `Ready` or a `Canvas2d` error.
    let (next_slot, active_backend) = if current_slot == WebNegotiationSlot::WebGl2 {
        (WebNegotiationSlot::WebGl2, WebCanvasBackend::WebGl2)
    } else {
        (
            WebNegotiationSlot::Uninitialized,
            WebCanvasBackend::Canvas2d,
        )
    };
    WebNegotiationResult {
        next_slot,
        active_backend,
        implicit_canvas2d_from_cpu: false,
        last_negotiation_error: last_error,
        mark_context_lost: None,
        mark_context_restored: false,
    }
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl WebNegotiationState {
    pub(crate) const fn plan(&self, context_lost: bool) -> WebNegotiationPlan {
        plan_web_negotiation(self.slot, self.implicit_canvas2d_from_cpu, context_lost)
    }

    pub(crate) fn on_cpu_pixels_present(&mut self) -> bool {
        if self.slot == WebNegotiationSlot::Uninitialized {
            self.implicit_canvas2d_from_cpu = true;
            self.active_backend = WebCanvasBackend::Canvas2d;
            true
        } else {
            false
        }
    }

    pub(crate) fn apply_result(&mut self, res: WebNegotiationResult, loss: &mut ContextLossState) {
        let mark_lost = res.mark_context_lost;
        let mark_restored = res.mark_context_restored;
        self.slot = res.next_slot;
        self.active_backend = res.active_backend;
        self.implicit_canvas2d_from_cpu = res.implicit_canvas2d_from_cpu;
        self.last_negotiation_error = res.last_negotiation_error;
        if let Some(msg) = mark_lost {
            loss.on_context_lost(Some(msg));
        } else if mark_restored {
            loss.on_context_restored();
        }
    }
}

/// Owned snapshot of all Web queues drained atomically for a single frame (`SPEC-V5-04-R3`, `IC-10`).
#[derive(Clone, Debug, Default)]
pub struct WebEventBatch {
    /// Shell lifecycle/window/IME events.
    pub shell_events: Vec<forma_runtime::ShellEvent>,
    /// `matchMedia` environment preference change events.
    pub env_events: Vec<WebEnvironmentEvent>,
    /// Legacy engine inputs (pointer/key/wheel).
    pub inputs: Vec<forma_runtime::EngineInput>,
    /// Lossless extended engine inputs (pointercancel/touch/2D scroll/stylus).
    pub extended_inputs: Vec<forma_runtime::ExtendedEngineInput>,
    /// Per-event pointer button snapshots.
    pub pointer_buttons: Vec<(
        forma_kernel::EventType,
        forma_kernel::PointerButton,
        f64,
        f64,
    )>,
    /// Per-event key modifier snapshots.
    pub key_modifiers: Vec<(
        forma_kernel::EventType,
        Option<forma_kernel::Key>,
        forma_kernel::KeyModifiers,
    )>,
    /// Multi-touch batches (up to 10 points).
    pub touches: Vec<forma_kernel::TouchBatch>,
    /// Cross-app drag-drop events.
    pub drag_drop_events: Vec<forma_kernel::DragDropEvent>,
}

impl WebEventBatch {
    /// Returns `true` iff every queue in this frame batch is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.shell_events.is_empty()
            && self.env_events.is_empty()
            && self.inputs.is_empty()
            && self.extended_inputs.is_empty()
            && self.pointer_buttons.is_empty()
            && self.key_modifiers.is_empty()
            && self.touches.is_empty()
            && self.drag_drop_events.is_empty()
    }
}

/// Shared Web event queues drained atomically via [`WebEventQueues::drain_all`].
#[derive(Default)]
pub struct WebEventQueues {
    pub(crate) events: Vec<forma_runtime::ShellEvent>,
    pub(crate) env_events: Vec<WebEnvironmentEvent>,
    pub(crate) inputs: Vec<forma_runtime::EngineInput>,
    pub(crate) extended_inputs: Vec<forma_runtime::ExtendedEngineInput>,
    pub(crate) pointer_buttons: Vec<(
        forma_kernel::EventType,
        forma_kernel::PointerButton,
        f64,
        f64,
    )>,
    pub(crate) key_modifiers: Vec<(
        forma_kernel::EventType,
        Option<forma_kernel::Key>,
        forma_kernel::KeyModifiers,
    )>,
    pub(crate) touches: Vec<forma_kernel::TouchBatch>,
}

impl WebEventQueues {
    /// Atomically drains every queue using `std::mem::take`, preventing partial-drain loss.
    pub fn drain_all(
        &mut self,
        drag_drop_events: Vec<forma_kernel::DragDropEvent>,
    ) -> WebEventBatch {
        WebEventBatch {
            shell_events: std::mem::take(&mut self.events),
            env_events: std::mem::take(&mut self.env_events),
            inputs: std::mem::take(&mut self.inputs),
            extended_inputs: std::mem::take(&mut self.extended_inputs),
            pointer_buttons: std::mem::take(&mut self.pointer_buttons),
            key_modifiers: std::mem::take(&mut self.key_modifiers),
            touches: std::mem::take(&mut self.touches),
            drag_drop_events,
        }
    }
}

/// Splits a drained [`WebEventBatch`] into legacy inputs (dropping `EventType::Wheel` so
/// 2D `ExtendedEngineInput::Scroll` never double-scrolls vertically) and non-legacy-duplicated
/// extended inputs for a single P0–P7 frame tick.
#[must_use]
pub fn filter_frame_inputs(
    batch: &WebEventBatch,
) -> (
    Vec<forma_runtime::EngineInput>,
    Vec<forma_runtime::ExtendedEngineInput>,
) {
    let legacy = batch
        .inputs
        .iter()
        .copied()
        .filter(|input| input.event_type != forma_kernel::EventType::Wheel)
        .collect();
    let extended = batch
        .extended_inputs
        .iter()
        .filter(|input| {
            matches!(
                input,
                forma_runtime::ExtendedEngineInput::CancelPointer { .. }
                    | forma_runtime::ExtendedEngineInput::Touch(_)
                    | forma_runtime::ExtendedEngineInput::Scroll { .. }
                    | forma_runtime::ExtendedEngineInput::ImePreedit { .. }
                    | forma_runtime::ExtendedEngineInput::ImeCommit { .. }
                    | forma_runtime::ExtendedEngineInput::SemanticAction { .. }
            )
        })
        .cloned()
        .collect();
    (legacy, extended)
}

/// 当前编译是否启用 `web-slim` 瘦身模式（禁用内联大字体与分词词典；分包与 `gzip-9` 预算见 `ADR-026`）。
pub const WEB_SLIM_ENABLED: bool = cfg!(feature = "web-slim");

/// Returns the desktop shell capabilities exposed by the Web backend (none of the native OS
/// chrome, tray, global hotkey, save dialog, popup, notification, or permission APIs).
#[must_use]
pub const fn web_shell_capabilities() -> forma_runtime::PlatformCapabilities {
    forma_runtime::PlatformCapabilities::NONE
}

/// 查询浏览器首选区域（`navigator.languages[0]` → `navigator.language` → `"en-US"`）。
#[must_use]
pub fn query_system_locale() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(window) = web_sys::window()
            && let Ok(navigator) =
                js_sys::Reflect::get(&window, &js_sys::JsString::from("navigator"))
            && !navigator.is_null()
            && !navigator.is_undefined()
        {
            if let Ok(languages) =
                js_sys::Reflect::get(&navigator, &js_sys::JsString::from("languages"))
                && js_sys::Array::is_array(&languages)
            {
                let first = js_sys::Array::from(&languages).get(0);
                if let Some(raw) = first.as_string()
                    && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
                {
                    return tag;
                }
            }
            if let Ok(language) =
                js_sys::Reflect::get(&navigator, &js_sys::JsString::from("language"))
                && let Some(raw) = language.as_string()
                && let Some(tag) = crate::common::locale::normalize_bcp47_tag(&raw)
            {
                return tag;
            }
        }
    }
    crate::common::locale::FALLBACK_LOCALE.to_owned()
}

/// 集成契约常量：Web 宿主/渲染器应通过 `forma_design::icons::IconRegistry` 矢量路径渲染 UI 图标，
/// 禁止依赖 OS 字体绘制 `⌘`/`⌥`/`✓` 等易产生 tofu 的符号。
pub const WEB_PREFER_VECTOR_ICONS: bool = true;

/// Web 画布渲染后端协商结果（`WebGPU` → `WebGL2` → `Canvas2d`，`SPEC-V4-03-R3`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebCanvasBackend {
    /// 浏览器存在可用 `navigator.gpu` 且完成 `adapter`/`device`/管线与画布上下文初始化。
    WebGpu,
    /// 浏览器支持 `WebGL2RenderingContext` 且完成全屏纹理着色管线初始化。
    WebGl2,
    /// 回退至原生 `devicePixelRatio` 的 `CanvasRenderingContext2d` 像素提交。
    Canvas2d,
}

impl WebCanvasBackend {
    /// 返回稳定的小写诊断标签（`"webgpu"` / `"webgl2"` / `"canvas2d"`）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WebGpu => "webgpu",
            Self::WebGl2 => "webgl2",
            Self::Canvas2d => "canvas2d",
        }
    }
}

/// 兼容别名：保留既有 `WebRenderBackendKind` 导入名（`ADR-017` 单一枚举真源）。
pub type WebRenderBackendKind = WebCanvasBackend;

/// 将 `devicePixelRatio` 规范化到 `[1.0, 4.0]`（非有限值回退 `1.0`）。
#[must_use]
pub const fn sanitize_dpr(dpr: f64) -> f64 {
    if !dpr.is_finite() || dpr < 1.0 {
        1.0
    } else if dpr > 4.0 {
        4.0
    } else {
        dpr
    }
}

/// 根据真实能力探测结果选择 Web 画布渲染后端（纯函数，全平台可测；`SPEC-V4-03-R3`）。
#[must_use]
pub const fn select_web_canvas_backend(has_webgpu: bool, has_webgl2: bool) -> WebCanvasBackend {
    if has_webgpu {
        WebCanvasBackend::WebGpu
    } else if has_webgl2 {
        WebCanvasBackend::WebGl2
    } else {
        WebCanvasBackend::Canvas2d
    }
}

/// 兼容既有二值选择辅助函数（委托 [`select_web_canvas_backend`]）。
#[must_use]
pub const fn select_web_render_backend(has_webgpu: bool) -> WebCanvasBackend {
    select_web_canvas_backend(has_webgpu, false)
}

/// `window.matchMedia` 监听的标准媒体查询集合。
pub const MEDIA_QUERY_DARK: &str = "(prefers-color-scheme: dark)";
/// 减少动效媒体查询。
pub const MEDIA_QUERY_REDUCED_MOTION: &str = "(prefers-reduced-motion: reduce)";
/// 高对比度媒体查询。
pub const MEDIA_QUERY_HIGH_CONTRAST: &str = "(prefers-contrast: more)";
/// 强制颜色媒体查询。
pub const MEDIA_QUERY_FORCED_COLORS: &str = "(forced-colors: active)";

/// Web `matchMedia` 实时事件输出（覆盖配色方案与内核 [`EnvironmentSignal`]）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WebEnvironmentEvent {
    /// 配色方案变化（`prefers-color-scheme`）。
    ColorSchemeChanged(ColorScheme),
    /// 直接可注入 `FrameEngine` 的环境偏好信号。
    Signal(EnvironmentSignal),
}

/// Coalesce a batch of Web environment events into one idempotent [`forma_runtime::ThemeProvider::update`] call.
pub fn apply_web_environment_events(
    provider: &mut forma_runtime::ThemeProvider,
    events: &[WebEnvironmentEvent],
) -> bool {
    let mut next = provider.appearance();
    for event in events {
        match *event {
            WebEnvironmentEvent::ColorSchemeChanged(scheme) => next.scheme = scheme,
            WebEnvironmentEvent::Signal(EnvironmentSignal::ContrastModeChanged(contrast)) => {
                next.contrast = contrast;
            }
            WebEnvironmentEvent::Signal(EnvironmentSignal::ReducedMotionChanged(reduced)) => {
                next.reduced_motion = reduced;
            }
            WebEnvironmentEvent::Signal(_) => {}
        }
    }
    provider.update(next)
}

/// 浏览器 `matchMedia` 四轴快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaQuerySnapshot {
    /// `(prefers-color-scheme: dark)`。
    pub dark_scheme: bool,
    /// `(prefers-reduced-motion: reduce)`。
    pub reduced_motion: bool,
    /// `(prefers-contrast: more)`。
    pub high_contrast: bool,
    /// `(forced-colors: active)`。
    pub forced_colors: bool,
}

impl MediaQuerySnapshot {
    /// 解析当前有效对比度模式（`forced-colors` 优先于 `prefers-contrast: more`）。
    #[must_use]
    pub const fn contrast_mode(self) -> ContrastMode {
        if self.forced_colors {
            ContrastMode::ForcedColors
        } else if self.high_contrast {
            ContrastMode::High
        } else {
            ContrastMode::Standard
        }
    }

    /// 解析当前配色方案。
    #[must_use]
    pub const fn color_scheme(self) -> ColorScheme {
        if self.dark_scheme {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }
    }
}

/// 事件驱动 `matchMedia` 监听器状态机（零轮询空转，全平台可测，`SPEC-V3-02-R6`）。
#[derive(Clone, Debug, Default)]
pub struct MediaQueryWatcher {
    state: MediaQuerySnapshot,
    pending: Vec<WebEnvironmentEvent>,
}

impl MediaQueryWatcher {
    /// 构造默认浅色/标准监听器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用初始快照对齐状态并推送初始事件。
    pub fn init_snapshot(&mut self, snapshot: MediaQuerySnapshot) {
        self.state = snapshot;
        self.pending.push(WebEnvironmentEvent::ColorSchemeChanged(
            snapshot.color_scheme(),
        ));
        self.pending.push(WebEnvironmentEvent::Signal(
            EnvironmentSignal::ReducedMotionChanged(snapshot.reduced_motion),
        ));
        self.pending.push(WebEnvironmentEvent::Signal(
            EnvironmentSignal::ContrastModeChanged(snapshot.contrast_mode()),
        ));
    }

    /// 处理一条来自 `MediaQueryList` 的实时 `change` 事件。
    pub fn on_change(&mut self, query: &str, matches: bool) {
        let prev_scheme = self.state.color_scheme();
        let prev_motion = self.state.reduced_motion;
        let prev_contrast = self.state.contrast_mode();
        match query {
            MEDIA_QUERY_DARK => self.state.dark_scheme = matches,
            MEDIA_QUERY_REDUCED_MOTION => self.state.reduced_motion = matches,
            MEDIA_QUERY_HIGH_CONTRAST => self.state.high_contrast = matches,
            MEDIA_QUERY_FORCED_COLORS => self.state.forced_colors = matches,
            _ => return,
        }
        let next_scheme = self.state.color_scheme();
        if next_scheme != prev_scheme {
            self.pending
                .push(WebEnvironmentEvent::ColorSchemeChanged(next_scheme));
        }
        if self.state.reduced_motion != prev_motion {
            self.pending.push(WebEnvironmentEvent::Signal(
                EnvironmentSignal::ReducedMotionChanged(self.state.reduced_motion),
            ));
        }
        let next_contrast = self.state.contrast_mode();
        if next_contrast != prev_contrast {
            self.pending.push(WebEnvironmentEvent::Signal(
                EnvironmentSignal::ContrastModeChanged(next_contrast),
            ));
        }
    }

    /// 当前快照副本。
    #[must_use]
    pub const fn snapshot(&self) -> MediaQuerySnapshot {
        self.state
    }

    /// 一次性取走累积的环境事件队列。
    pub fn take_events(&mut self) -> Vec<WebEnvironmentEvent> {
        core::mem::take(&mut self.pending)
    }
}

/// Web 图形上下文丢失/恢复状态机（宿主全平台可测；SPEC-V4-01-R2）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextLossState {
    lost: bool,
    restored_pending: bool,
    restored_count: u32,
    last_message: String,
}

impl ContextLossState {
    /// Record a context-lost event along with an optional diagnostic message.
    pub fn on_context_lost(&mut self, status_message: Option<String>) {
        self.lost = true;
        self.restored_pending = false;
        self.last_message = status_message.unwrap_or_default();
    }

    /// Record a context-restored event and increment [`Self::restored_count`].
    pub fn on_context_restored(&mut self) {
        self.lost = false;
        self.restored_pending = true;
        self.restored_count = self.restored_count.saturating_add(1);
        self.last_message.clear();
    }

    /// Return `true` while the Web graphics context is currently lost.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// Total number of context-restored transitions observed (saturating).
    #[must_use]
    pub fn restored_count(&self) -> u32 {
        self.restored_count
    }

    /// Consume and return whether a restore transition happened since the last check.
    pub fn take_restored(&mut self) -> bool {
        core::mem::take(&mut self.restored_pending)
    }

    /// Owned status message from the most recent context loss (empty if none or restored).
    #[must_use]
    pub fn last_message(&self) -> String {
        self.last_message.clone()
    }
}

/// Format fixed-position CSS for the hidden Web IME `<input>` element.
/// Returns the quantized key `(left_10, top_10, width_10, height_10)` alongside the inline style string.
#[must_use]
pub fn format_ime_input_style(
    canvas_origin: (f64, f64),
    canvas_css_size: (f64, f64),
    logical_size: (f32, f32),
    caret: Option<forma_runtime::ImeCursorRect>,
) -> ((i32, i32, i32, i32), String) {
    let offscreen = (
        (-99990, 0, 10, 10),
        String::from(
            "position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none;",
        ),
    );
    let Some(rect) = caret else {
        return offscreen;
    };
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || !canvas_origin.0.is_finite()
        || !canvas_origin.1.is_finite()
        || !canvas_css_size.0.is_finite()
        || !canvas_css_size.1.is_finite()
        || !logical_size.0.is_finite()
        || !logical_size.1.is_finite()
        || logical_size.0 <= 0.0
        || logical_size.1 <= 0.0
        || canvas_css_size.0 <= 0.0
        || canvas_css_size.1 <= 0.0
    {
        return offscreen;
    }
    let sx = canvas_css_size.0 / f64::from(logical_size.0);
    let sy = canvas_css_size.1 / f64::from(logical_size.1);
    let left = (canvas_origin.0 + f64::from(rect.x) * sx).max(0.0);
    let top = (canvas_origin.1 + f64::from(rect.y) * sy).max(0.0);
    let width = (f64::from(rect.width) * sx).max(1.0);
    let height = (f64::from(rect.height) * sy).max(1.0);
    let q = |v: f64| -> i32 {
        (v * 10.0)
            .round()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    let key = (q(left), q(top), q(width), q(height));
    let style = format!(
        "position:fixed;left:{left:.1}px;top:{top:.1}px;width:{width:.1}px;height:{height:.1}px;opacity:0;pointer-events:none;"
    );
    (key, style)
}

/// Format a `matchMedia` resolution query for the sanitized `devicePixelRatio`
/// (`SPEC-V6-05-R4`, `PG-07`).
#[must_use]
pub fn format_resolution_media_query(dpr: f64) -> String {
    let clamped = sanitize_dpr(dpr);
    let scaled = (clamped * 10_000.0).round() as u32;
    let mut out = String::with_capacity(28);
    out.push_str("(resolution: ");
    push_u32_decimal(&mut out, scaled / 10_000);
    let mut frac = scaled % 10_000;
    if frac > 0 {
        out.push('.');
        let mut div = 1_000u32;
        while frac > 0 && div > 0 {
            out.push(char::from(b'0' + (frac / div) as u8));
            frac %= div;
            div /= 10;
        }
    }
    out.push_str("dppx)");
    out
}

fn push_u32_decimal(out: &mut String, mut val: u32) {
    if val == 0 {
        out.push('0');
        return;
    }
    let mut buf = [0u8; 10];
    let mut len = 0usize;
    while val > 0 {
        buf[len] = b'0' + (val % 10) as u8;
        val /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        out.push(char::from(buf[len]));
    }
}

/// Tracks canvas CSS size and sanitized DPR for `ResizeObserver` and
/// `matchMedia('(resolution: ...dppx)')` callbacks (`SPEC-V6-05-R4`, `PG-07`).
#[derive(Clone, Debug, PartialEq)]
pub struct WebSurfaceMetrics {
    width: u32,
    height: u32,
    dpr: f64,
    watched_query: String,
}

impl WebSurfaceMetrics {
    /// Construct initial sanitized surface metrics (width/height clamped to `>= 1`).
    #[must_use]
    pub fn new(width: u32, height: u32, raw_dpr: f64) -> Self {
        let dpr = sanitize_dpr(raw_dpr);
        Self {
            width: if width == 0 { 1 } else { width },
            height: if height == 0 { 1 } else { height },
            dpr,
            watched_query: format_resolution_media_query(dpr),
        }
    }

    /// Update dimensions and DPR from `ResizeObserver` or `window resize`, emitting
    /// `ShellEvent::Resized` only when size or DPR changed.
    pub fn on_resize(
        &mut self,
        width: u32,
        height: u32,
        raw_dpr: f64,
    ) -> Option<forma_runtime::ShellEvent> {
        let w = width.max(1);
        let h = height.max(1);
        let d = sanitize_dpr(raw_dpr);
        if w == self.width && h == self.height && (d - self.dpr).abs() <= f64::EPSILON {
            return None;
        }
        self.width = w;
        self.height = h;
        self.dpr = d;
        Some(forma_runtime::ShellEvent::Resized {
            id: forma_runtime::WindowId(1),
            width: w,
            height: h,
            scale_factor: d as f32,
        })
    }

    /// Returns the updated `matchMedia` resolution query if `dpr` drifted ahead of the
    /// currently armed listener (e.g. when `resize` raced ahead of `matchMedia` `change`).
    pub fn take_stale_resolution_query(&mut self) -> Option<String> {
        let next = format_resolution_media_query(self.dpr);
        if next == self.watched_query {
            None
        } else {
            self.watched_query = next.clone();
            Some(next)
        }
    }

    /// Update DPR from `matchMedia('(resolution: ...dppx)')`, emitting
    /// `(ShellEvent::ScaleChanged, next_query)` when DPR changed.
    pub fn on_dpr_change(&mut self, raw_dpr: f64) -> Option<(forma_runtime::ShellEvent, String)> {
        let d = sanitize_dpr(raw_dpr);
        if (d - self.dpr).abs() <= f64::EPSILON {
            return None;
        }
        self.dpr = d;
        let next_query = format_resolution_media_query(d);
        self.watched_query = next_query.clone();
        Some((
            forma_runtime::ShellEvent::ScaleChanged {
                id: forma_runtime::WindowId(1),
                scale_factor: d as f32,
            },
            next_query,
        ))
    }
}

/// 由逻辑窗口尺寸与 `devicePixelRatio` 计算画布后备像素尺寸。
///
/// - `dpr` 收敛到 `[1.0, 4.0]`(低于 1 无意义,高于 4 只烧内存);
/// - 每边至少 1 像素;
/// - 四舍五入到整数像素(避免半像素模糊)。
///
/// 规范锚点:core-engine §5.2(P6 提交的尺寸单位是**设备像素**);总纲自适应层负责
/// 把逻辑尺寸换算到设备像素,壳层只消费结果。
pub fn backing_size(
    logical_width: f32,
    logical_height: f32,
    device_pixel_ratio: f64,
) -> (u32, u32) {
    let dpr = sanitize_dpr(device_pixel_ratio);
    let scale = |v: f32| -> u32 {
        let px = (v.max(0.0) as f64 * dpr).round();
        if px < 1.0 {
            1
        } else {
            px.min(u32::MAX as f64) as u32
        }
    };
    (scale(logical_width), scale(logical_height))
}

#[cfg(test)]
mod tests {
    use super::backing_size;

    #[test]
    fn backing_size_scales_by_device_pixel_ratio() {
        assert_eq!(backing_size(480.0, 320.0, 2.0), (960, 640));
    }

    #[test]
    fn backing_size_clamps_ratio_to_valid_range() {
        assert_eq!(backing_size(480.0, 320.0, 0.25), (480, 320), "dpr < 1 → 1x");
        assert_eq!(backing_size(10.0, 10.0, 10.0), (40, 40), "dpr > 4 → 4x");
    }

    #[test]
    fn backing_size_never_returns_zero() {
        assert_eq!(backing_size(0.0, -5.0, 1.0), (1, 1));
    }

    #[test]
    fn media_query_watcher_emits_color_scheme_change_in_one_frame() {
        let mut watcher = super::MediaQueryWatcher::new();
        watcher.on_change(super::MEDIA_QUERY_DARK, true);
        let events = watcher.take_events();
        assert_eq!(
            events,
            vec![super::WebEnvironmentEvent::ColorSchemeChanged(
                forma_kernel::ColorScheme::Dark
            )]
        );
        // Duplicate unchanged event emits nothing.
        watcher.on_change(super::MEDIA_QUERY_DARK, true);
        assert!(watcher.take_events().is_empty());

        watcher.on_change(super::MEDIA_QUERY_REDUCED_MOTION, true);
        assert_eq!(
            watcher.take_events(),
            vec![super::WebEnvironmentEvent::Signal(
                forma_kernel::EnvironmentSignal::ReducedMotionChanged(true)
            )]
        );
    }

    #[test]
    fn web_gpu_fallback_selects_canvas2d_when_unavailable() {
        assert_eq!(
            super::select_web_render_backend(false),
            super::WebRenderBackendKind::Canvas2d
        );
        assert_eq!(
            super::select_web_render_backend(true),
            super::WebRenderBackendKind::WebGpu
        );
        const { assert!(super::WEB_PREFER_VECTOR_ICONS) };
    }

    #[test]
    fn web_context_loss_state_handles_plain_and_gl_events() {
        let mut state = super::ContextLossState::default();
        assert!(!state.is_lost());
        assert_eq!(state.restored_count(), 0);
        assert!(!state.take_restored());

        state.on_context_lost(None);
        assert!(state.is_lost());
        assert!(state.last_message().is_empty());
        assert!(!state.take_restored());

        state.on_context_lost(Some(String::from("driver reset")));
        assert!(state.is_lost());
        assert_eq!(state.last_message(), "driver reset");

        state.on_context_restored();
        assert!(!state.is_lost());
        assert_eq!(state.restored_count(), 1);
        assert!(state.last_message().is_empty());
        assert!(state.take_restored());
        assert!(!state.take_restored());
    }

    #[test]
    fn web_canvas_negotiation_does_not_force_canvas2d() {
        assert_eq!(
            super::select_web_canvas_backend(true, true),
            super::WebCanvasBackend::WebGpu
        );
        assert_eq!(
            super::select_web_canvas_backend(true, false),
            super::WebCanvasBackend::WebGpu
        );
        assert_eq!(
            super::select_web_canvas_backend(false, true),
            super::WebCanvasBackend::WebGl2
        );
        assert_eq!(
            super::select_web_canvas_backend(false, false),
            super::WebCanvasBackend::Canvas2d
        );
        assert_eq!(super::WebCanvasBackend::WebGpu.as_str(), "webgpu");
        assert_eq!(super::WebCanvasBackend::WebGl2.as_str(), "webgl2");
        assert_eq!(super::WebCanvasBackend::Canvas2d.as_str(), "canvas2d");
        assert_eq!(
            super::select_web_render_backend(true),
            super::WebCanvasBackend::WebGpu
        );
        assert_eq!(
            super::select_web_render_backend(false),
            super::WebCanvasBackend::Canvas2d
        );
    }

    #[test]
    fn backing_size_sanitizes_non_finite_and_fractional_dpr() {
        assert_eq!(super::sanitize_dpr(f64::NAN), 1.0);
        assert_eq!(super::sanitize_dpr(f64::INFINITY), 1.0);
        assert_eq!(super::sanitize_dpr(f64::NEG_INFINITY), 1.0);
        assert_eq!(super::sanitize_dpr(0.25), 1.0);
        assert_eq!(super::sanitize_dpr(8.0), 4.0);
        assert_eq!(super::sanitize_dpr(1.5), 1.5);
        assert_eq!(backing_size(1120.0, 700.0, f64::NAN), (1120, 700));
        assert_eq!(backing_size(1120.0, 700.0, f64::INFINITY), (1120, 700));
        assert_eq!(backing_size(1120.0, 700.0, 1.5), (1680, 1050));
        assert_eq!(backing_size(1120.0, 700.0, 2.0), (2240, 1400));
    }

    #[test]
    fn format_ime_input_style_clamps_and_tracks_caret() {
        let (none_key, none_css) =
            super::format_ime_input_style((10.0, 20.0), (560.0, 350.0), (1120.0, 700.0), None);
        assert_eq!(none_key, (-99990, 0, 10, 10));
        assert!(none_css.contains("left:-9999px"));

        let nan_rect = forma_runtime::ImeCursorRect {
            x: f32::NAN,
            y: 10.0,
            width: 2.0,
            height: 16.0,
        };
        let (nan_key, nan_css) = super::format_ime_input_style(
            (10.0, 20.0),
            (560.0, 350.0),
            (1120.0, 700.0),
            Some(nan_rect),
        );
        assert_eq!(nan_key, (-99990, 0, 10, 10));
        assert!(nan_css.contains("left:-9999px"));

        let caret = forma_runtime::ImeCursorRect {
            x: 200.0,
            y: 100.0,
            width: 2.0,
            height: 20.0,
        };
        let (key, css) = super::format_ime_input_style(
            (10.0, 20.0),
            (560.0, 350.0),
            (1120.0, 700.0),
            Some(caret),
        );
        assert_eq!(key, (1100, 700, 10, 100));
        assert!(css.contains("left:110.0px;"), "css={css}");
        assert!(css.contains("top:70.0px;"), "css={css}");
        assert!(css.contains("width:1.0px;"), "css={css}");
        assert!(css.contains("height:10.0px;"), "css={css}");
    }

    #[test]
    fn platform_capabilities_never_fake_ok() {
        use forma_runtime::PlatformCapabilities;

        let caps = super::web_shell_capabilities();
        let forbidden = PlatformCapabilities::WINDOW_CHROME
            | PlatformCapabilities::SYSTEM_TRAY
            | PlatformCapabilities::GLOBAL_HOTKEY
            | PlatformCapabilities::FILE_DIALOG
            | PlatformCapabilities::NATIVE_POPUP
            | PlatformCapabilities::NOTIFICATIONS
            | PlatformCapabilities::PERMISSIONS;
        assert_eq!(caps.bits() & forbidden.bits(), 0);
    }

    #[test]
    fn web_env_batch_dedup_updates_theme_provider_once() {
        use super::{WebEnvironmentEvent, apply_web_environment_events};
        use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal};

        let mut provider = forma_runtime::ThemeProvider::new(
            forma_runtime::Platform::Web,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        assert!(apply_web_environment_events(
            &mut provider,
            &[
                WebEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                WebEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                WebEnvironmentEvent::Signal(EnvironmentSignal::ReducedMotionChanged(true)),
            ],
        ));
        assert_eq!(provider.recompute_count(), 2);
        assert!(!apply_web_environment_events(
            &mut provider,
            &[
                WebEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
                WebEnvironmentEvent::Signal(EnvironmentSignal::ReducedMotionChanged(true)),
            ],
        ));
        assert_eq!(provider.recompute_count(), 2);
    }

    #[test]
    fn web_event_queues_drain_all_preserves_every_queue_without_loss() {
        use forma_kernel::{
            DragDropEvent, EventType, InputSource, Key, KeyModifiers, NodeId, PointerButton,
            ScrollDelta, ScrollPhase, TouchBatch,
        };
        use forma_runtime::{EngineInput, ExtendedEngineInput, Point, ShellEvent, WindowId};

        let mut queues = super::WebEventQueues::default();
        queues
            .events
            .push(ShellEvent::RedrawRequested { id: WindowId(1) });
        queues
            .env_events
            .push(super::WebEnvironmentEvent::ColorSchemeChanged(
                forma_kernel::ColorScheme::Dark,
            ));
        queues.inputs.push(EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Human,
            at: Point { x: 10.0, y: 20.0 },
            delta: 0.0,
            key: None,
            shift: false,
        });
        queues
            .extended_inputs
            .push(ExtendedEngineInput::CancelPointer { pointer_id: 7 });
        queues
            .pointer_buttons
            .push((EventType::PointerDown, PointerButton::Primary, 10.0, 20.0));
        queues.key_modifiers.push((
            EventType::KeyDown,
            Some(Key::Tab),
            KeyModifiers(KeyModifiers::SHIFT),
        ));
        queues.touches.push(TouchBatch::new());
        let dnd = vec![DragDropEvent::Leave];

        let batch = queues.drain_all(dnd);
        assert!(!batch.is_empty());
        assert_eq!(batch.shell_events.len(), 1);
        assert_eq!(batch.env_events.len(), 1);
        assert_eq!(batch.inputs.len(), 1);
        assert_eq!(batch.extended_inputs.len(), 1);
        assert_eq!(batch.pointer_buttons.len(), 1);
        assert_eq!(batch.key_modifiers.len(), 1);
        assert_eq!(batch.touches.len(), 1);
        assert_eq!(batch.drag_drop_events.len(), 1);

        let empty = queues.drain_all(Vec::new());
        assert!(empty.is_empty());

        // Verify wheel dedup + 2D scroll preservation + non-legacy extended filtering.
        let mut mixed = super::WebEventQueues::default();
        mixed.inputs.push(EngineInput {
            event_type: EventType::PointerUp,
            source: InputSource::Human,
            at: Point { x: 5.0, y: 6.0 },
            delta: 0.0,
            key: None,
            shift: false,
        });
        mixed.inputs.push(EngineInput {
            event_type: EventType::Wheel,
            source: InputSource::Human,
            at: Point { x: 12.0, y: 24.0 },
            delta: 40.0,
            key: None,
            shift: false,
        });
        mixed.extended_inputs.push(ExtendedEngineInput::Scroll {
            at: Point { x: 12.0, y: 24.0 },
            delta: ScrollDelta {
                dx: 16.0,
                dy: 40.0,
                phase: ScrollPhase::Update,
            },
            modifiers: forma_kernel::Modifiers::default(),
            source: InputSource::Human,
        });
        mixed.extended_inputs.push(ExtendedEngineInput::Key {
            key: Some(Key::Enter),
            key_name: Some("Enter".to_owned()),
            modifiers: KeyModifiers::default(),
            pressed: true,
            source: InputSource::Human,
        });
        mixed.extended_inputs.push(ExtendedEngineInput::Pointer {
            event_type: EventType::PointerUp,
            button: PointerButton::Primary,
            at: Point { x: 5.0, y: 6.0 },
            source: InputSource::Human,
        });
        mixed
            .extended_inputs
            .push(ExtendedEngineInput::PointerEvent {
                event_type: EventType::PointerUp,
                sample: forma_kernel::PointerSample::default(),
                modifiers: forma_kernel::Modifiers::default(),
                source: InputSource::Human,
            });
        mixed
            .extended_inputs
            .push(ExtendedEngineInput::CancelPointer { pointer_id: 9 });
        mixed
            .extended_inputs
            .push(ExtendedEngineInput::Touch(TouchBatch::new()));
        mixed.extended_inputs.push(ExtendedEngineInput::ImePreedit {
            text: "ni".to_owned(),
            cursor_utf16: 2,
        });
        mixed.extended_inputs.push(ExtendedEngineInput::ImeCommit {
            text: "你".to_owned(),
        });
        mixed
            .extended_inputs
            .push(ExtendedEngineInput::SemanticAction {
                node_id: NodeId {
                    index: 1,
                    generation: 0,
                },
                action: forma_runtime::AxAction::Press,
            });
        let mixed_batch = mixed.drain_all(Vec::new());
        let (legacy, extended) = super::filter_frame_inputs(&mixed_batch);
        assert_eq!(
            legacy.len(),
            1,
            "EventType::Wheel must be dropped from legacy"
        );
        assert_eq!(legacy[0].event_type, EventType::PointerUp);
        assert_eq!(
            extended.len(),
            6,
            "Scroll, CancelPointer, Touch, ImePreedit, ImeCommit, SemanticAction must be kept; Key/Pointer deduped"
        );
        assert!(matches!(
            extended[0],
            ExtendedEngineInput::Scroll { delta, .. }
                if (delta.dx - 16.0).abs() <= f32::EPSILON && (delta.dy - 40.0).abs() <= f32::EPSILON
        ));
    }

    #[test]
    fn web_canvas_negotiation_falls_back_on_error_and_survives_early_cpu_pixels() {
        use super::{
            ContextLossState, WebCanvasBackend, WebNegotiationPlan, WebNegotiationSlot,
            WebNegotiationState, WebTierOutcome, fold_web_negotiation_outcomes,
        };

        // 1. WebGPU Err -> WebGL2 Err -> Canvas2D Ready (no context_loss).
        let mut state = WebNegotiationState::default();
        let mut loss = ContextLossState::default();
        assert_eq!(
            state.plan(loss.is_lost()),
            WebNegotiationPlan::Run(&[
                WebCanvasBackend::WebGpu,
                WebCanvasBackend::WebGl2,
                WebCanvasBackend::Canvas2d,
            ])
        );
        let res = fold_web_negotiation_outcomes(
            state.slot,
            false,
            None,
            &[
                (
                    WebCanvasBackend::WebGpu,
                    WebTierOutcome::Error(String::from("adapter denied")),
                ),
                (
                    WebCanvasBackend::WebGl2,
                    WebTierOutcome::Error(String::from("gl init fail")),
                ),
                (WebCanvasBackend::Canvas2d, WebTierOutcome::Ready),
            ],
        );
        state.apply_result(res, &mut loss);
        assert_eq!(state.slot, WebNegotiationSlot::Canvas2d);
        assert_eq!(state.active_backend, WebCanvasBackend::Canvas2d);
        assert!(!state.implicit_canvas2d_from_cpu);
        assert_eq!(
            state.last_negotiation_error.as_deref(),
            Some("gl init fail")
        );
        assert!(!loss.is_lost());

        // Unavailable does not overwrite prior non-empty error.
        let mut state_keep = WebNegotiationState::default();
        let mut loss_keep = ContextLossState::default();
        let res_keep = fold_web_negotiation_outcomes(
            state_keep.slot,
            false,
            None,
            &[
                (
                    WebCanvasBackend::WebGpu,
                    WebTierOutcome::Error(String::from("gpu err")),
                ),
                (WebCanvasBackend::WebGl2, WebTierOutcome::Unavailable),
                (WebCanvasBackend::Canvas2d, WebTierOutcome::Ready),
            ],
        );
        state_keep.apply_result(res_keep, &mut loss_keep);
        assert_eq!(
            state_keep.last_negotiation_error.as_deref(),
            Some("gpu err")
        );
        assert!(!loss_keep.is_lost());

        // 2. Total Canvas2d failure from Uninitialized marks lost without implicit lock.
        let mut state_fail = WebNegotiationState::default();
        let mut loss_fail = ContextLossState::default();
        let res_fail = fold_web_negotiation_outcomes(
            state_fail.slot,
            false,
            None,
            &[
                (
                    WebCanvasBackend::WebGpu,
                    WebTierOutcome::Error(String::from("gpu err")),
                ),
                (
                    WebCanvasBackend::WebGl2,
                    WebTierOutcome::Error(String::from("gl err")),
                ),
                (
                    WebCanvasBackend::Canvas2d,
                    WebTierOutcome::Error(String::from("no 2d")),
                ),
            ],
        );
        state_fail.apply_result(res_fail, &mut loss_fail);
        assert_eq!(state_fail.slot, WebNegotiationSlot::Uninitialized);
        assert_eq!(state_fail.active_backend, WebCanvasBackend::Canvas2d);
        assert!(!state_fail.implicit_canvas2d_from_cpu);
        assert_eq!(state_fail.last_negotiation_error.as_deref(), Some("no 2d"));
        assert!(loss_fail.is_lost());
        assert_eq!(
            state_fail.plan(loss_fail.is_lost()),
            WebNegotiationPlan::Skip
        );

        // 3. Early CpuPixels while Uninitialized does not lock out later negotiation.
        let mut state_cpu = WebNegotiationState::default();
        let mut loss_cpu = ContextLossState::default();
        assert!(state_cpu.on_cpu_pixels_present());
        assert!(state_cpu.implicit_canvas2d_from_cpu);
        assert_eq!(state_cpu.active_backend, WebCanvasBackend::Canvas2d);
        assert_eq!(state_cpu.slot, WebNegotiationSlot::Uninitialized);
        // Repeated CpuPixels remains idempotent and upgradable.
        assert!(state_cpu.on_cpu_pixels_present());
        assert!(state_cpu.implicit_canvas2d_from_cpu);
        assert_eq!(
            state_cpu.plan(loss_cpu.is_lost()),
            WebNegotiationPlan::Run(&[
                WebCanvasBackend::WebGpu,
                WebCanvasBackend::WebGl2,
                WebCanvasBackend::Canvas2d,
            ])
        );
        let upgrade = fold_web_negotiation_outcomes(
            state_cpu.slot,
            false,
            None,
            &[(WebCanvasBackend::WebGpu, WebTierOutcome::Ready)],
        );
        state_cpu.apply_result(upgrade, &mut loss_cpu);
        assert_eq!(state_cpu.slot, WebNegotiationSlot::WebGpu);
        assert_eq!(state_cpu.active_backend, WebCanvasBackend::WebGpu);
        assert!(!state_cpu.implicit_canvas2d_from_cpu);
        assert!(!state_cpu.on_cpu_pixels_present());

        // 4. Lost WebGPU downgrades to WebGL2 and clears lost; lost WebGL2 stays recoverable on 2D error.
        let mut state_gpu_lost = WebNegotiationState {
            slot: WebNegotiationSlot::WebGpu,
            active_backend: WebCanvasBackend::WebGpu,
            implicit_canvas2d_from_cpu: false,
            last_negotiation_error: None,
        };
        let mut loss_gpu = ContextLossState::default();
        loss_gpu.on_context_lost(Some(String::from("device lost")));
        assert_eq!(
            state_gpu_lost.plan(loss_gpu.is_lost()),
            WebNegotiationPlan::Run(&[WebCanvasBackend::WebGl2, WebCanvasBackend::Canvas2d])
        );
        let downgrade = fold_web_negotiation_outcomes(
            state_gpu_lost.slot,
            true,
            Some(loss_gpu.last_message()),
            &[(WebCanvasBackend::WebGl2, WebTierOutcome::Ready)],
        );
        state_gpu_lost.apply_result(downgrade, &mut loss_gpu);
        assert_eq!(state_gpu_lost.slot, WebNegotiationSlot::WebGl2);
        assert_eq!(state_gpu_lost.active_backend, WebCanvasBackend::WebGl2);
        assert_eq!(
            state_gpu_lost.last_negotiation_error.as_deref(),
            Some("device lost")
        );
        assert!(!loss_gpu.is_lost());
        assert_eq!(loss_gpu.restored_count(), 1);
        assert!(loss_gpu.take_restored());

        // Lost WebGL2 where Canvas2d fails keeps WebGl2 recoverable.
        loss_gpu.on_context_lost(Some(String::from("gl lost")));
        assert_eq!(
            state_gpu_lost.plan(loss_gpu.is_lost()),
            WebNegotiationPlan::Run(&[WebCanvasBackend::Canvas2d])
        );
        let gl_keep = fold_web_negotiation_outcomes(
            state_gpu_lost.slot,
            true,
            Some(loss_gpu.last_message()),
            &[(
                WebCanvasBackend::Canvas2d,
                WebTierOutcome::Error(String::from("canvas locked")),
            )],
        );
        state_gpu_lost.apply_result(gl_keep, &mut loss_gpu);
        assert_eq!(state_gpu_lost.slot, WebNegotiationSlot::WebGl2);
        assert_eq!(state_gpu_lost.active_backend, WebCanvasBackend::WebGl2);
        assert!(loss_gpu.is_lost());
        assert_eq!(
            state_gpu_lost.last_negotiation_error.as_deref(),
            Some("canvas locked")
        );
    }

    #[test]
    fn web_canvas_negotiation_closure_pair_releases_both_on_settle_and_drop() {
        use std::cell::Cell;
        use std::rc::Rc;

        struct DropProbe(Rc<Cell<usize>>);
        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.0.set(self.0.get().saturating_add(1));
            }
        }

        for _ in 0..100 {
            let drops = Rc::new(Cell::new(0usize));

            // (a) Dropping an unsettled pair releases both probes.
            {
                let pair = super::OnceClosurePair::new();
                assert!(pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops))));
                assert_eq!(pair.live_count(), 2);
                assert_eq!(drops.get(), 0);
            }
            assert_eq!(drops.get(), 2);

            // (b) weak.clear() frees both immediately and Drop is a no-op (no double-drop).
            {
                let pair = super::OnceClosurePair::new();
                let weak = pair.downgrade();
                assert!(pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops))));
                weak.clear();
                assert_eq!(pair.live_count(), 0);
                assert_eq!(drops.get(), 4);
            }
            assert_eq!(drops.get(), 4);

            // (c) Calling install twice replaces and drops the first pair cleanly.
            {
                let pair = super::OnceClosurePair::new();
                assert!(pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops))));
                assert!(pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops))));
                assert_eq!(pair.live_count(), 2);
                assert_eq!(drops.get(), 6);
            }
            assert_eq!(drops.get(), 8);

            // (d) install returns false while inspect holds a borrow, without leaking or mutating.
            {
                let pair = super::OnceClosurePair::new();
                assert!(pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops))));
                let busy = pair.inspect(|_, _| {
                    pair.install(DropProbe(Rc::clone(&drops)), DropProbe(Rc::clone(&drops)))
                });
                assert_eq!(busy, Some(false));
                // Rejected pair dropped immediately; original 2 remain live until owner drops.
                assert_eq!(drops.get(), 10);
                assert_eq!(pair.live_count(), 2);
            }
            assert_eq!(drops.get(), 12);
        }
    }

    #[test]
    fn web_resize_observer_dpr() {
        use forma_runtime::{ShellEvent, WindowId};

        assert_eq!(
            super::format_resolution_media_query(1.0),
            "(resolution: 1dppx)"
        );
        assert_eq!(
            super::format_resolution_media_query(1.5),
            "(resolution: 1.5dppx)"
        );
        assert_eq!(
            super::format_resolution_media_query(2.0),
            "(resolution: 2dppx)"
        );
        assert_eq!(
            super::format_resolution_media_query(f64::NAN),
            "(resolution: 1dppx)"
        );
        assert_eq!(
            super::format_resolution_media_query(8.0),
            "(resolution: 4dppx)"
        );

        let mut metrics = super::WebSurfaceMetrics::new(800, 600, 1.0);
        assert_eq!(metrics.on_resize(800, 600, 1.0), None);
        assert_eq!(
            metrics.on_resize(1024, 600, 1.0),
            Some(ShellEvent::Resized {
                id: WindowId(1),
                width: 1024,
                height: 600,
                scale_factor: 1.0,
            })
        );
        // Constant logical size with monitor DPR jump emits ScaleChanged and re-arms media query.
        assert_eq!(metrics.on_dpr_change(1.0), None);
        assert_eq!(
            metrics.on_dpr_change(2.0),
            Some((
                ShellEvent::ScaleChanged {
                    id: WindowId(1),
                    scale_factor: 2.0,
                },
                String::from("(resolution: 2dppx)"),
            ))
        );
        assert_eq!(metrics.on_dpr_change(2.0), None);
        assert_eq!(
            metrics.on_dpr_change(1.5),
            Some((
                ShellEvent::ScaleChanged {
                    id: WindowId(1),
                    scale_factor: 1.5,
                },
                String::from("(resolution: 1.5dppx)"),
            ))
        );

        // Race regression: resize updates DPR 1.5 -> 2.0 before matchMedia change arrives.
        assert_eq!(
            metrics.on_resize(1024, 600, 2.0),
            Some(ShellEvent::Resized {
                id: WindowId(1),
                width: 1024,
                height: 600,
                scale_factor: 2.0,
            })
        );
        assert_eq!(
            metrics.take_stale_resolution_query(),
            Some(String::from("(resolution: 2dppx)"))
        );
        assert_eq!(metrics.take_stale_resolution_query(), None);
        // Late matchMedia change for 2.0 emits no duplicate and leaves watcher armed on 2dppx.
        assert_eq!(metrics.on_dpr_change(2.0), None);
        assert_eq!(
            metrics.on_dpr_change(1.5),
            Some((
                ShellEvent::ScaleChanged {
                    id: WindowId(1),
                    scale_factor: 1.5,
                },
                String::from("(resolution: 1.5dppx)"),
            ))
        );
    }
}
