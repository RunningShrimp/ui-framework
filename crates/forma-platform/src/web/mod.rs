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

#[cfg(target_arch = "wasm32")]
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
pub use navigation::{WebNavigationHost, normalize_route};

use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal};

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
}
