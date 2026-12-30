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
pub mod fuic_host;
pub mod mapping;
pub mod navigation;

#[cfg(target_arch = "wasm32")]
pub mod canvas;

#[cfg(target_arch = "wasm32")]
pub mod web_surface;

#[cfg(target_arch = "wasm32")]
pub use canvas::{CanvasTarget, WebGpuCanvasTarget};

#[cfg(target_arch = "wasm32")]
pub use fuic_host::{drain_events, init_fuic_web_host, submit_fuic, tick_fuic_web_host};

#[cfg(all(target_arch = "wasm32", feature = "cpu"))]
pub use fuic_host::{
    attach_fuic_canvas, dispatch_fuic_key, dispatch_fuic_pointer, register_fuic_font,
    render_fuic_frame,
};

#[cfg(target_arch = "wasm32")]
pub use web_surface::WebSurface;

pub use aria_mirror::{AriaMirrorNode, build_aria_mirror, role_to_aria};
pub use fuic_host::FuicWebHost;
pub use navigation::{WebNavigationHost, normalize_route};

use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal};

/// 当前编译是否启用 `web-slim` 瘦身模式（禁用内联大字体与分词词典；`wasm-opt -Oz` / binaryen 134 核心探针实测 `opt_gzip9 = 824,262 B`，`~0.79 MiB < 1.5 MiB`；完整 `examples/forma-shell-web-demo` 为 `5,863,273 B` gzip）。
pub const WEB_SLIM_ENABLED: bool = cfg!(feature = "web-slim");

/// 集成契约常量：Web 宿主/渲染器应通过 `forma_design::icons::IconRegistry` 矢量路径渲染 UI 图标，
/// 禁止依赖 OS 字体绘制 `⌘`/`⌥`/`✓` 等易产生 tofu 的符号。
pub const WEB_PREFER_VECTOR_ICONS: bool = true;

/// Web 渲染后端选择结果（WebGPU 优先，缺失时无感回退 Canvas2D）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebRenderBackendKind {
    /// 浏览器存在可用 `navigator.gpu`。
    WebGpu,
    /// 回退 Canvas2D 像素提交。
    Canvas2d,
}

/// 根据 `navigator.gpu` 探测结果选择 Web 渲染后端（零异常回退）。
#[must_use]
pub const fn select_web_render_backend(has_webgpu: bool) -> WebRenderBackendKind {
    if has_webgpu {
        WebRenderBackendKind::WebGpu
    } else {
        WebRenderBackendKind::Canvas2d
    }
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
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContextLossState {
    lost: bool,
    restored_pending: bool,
    restored_count: u32,
    last_message: String,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl ContextLossState {
    pub(crate) fn on_context_lost(&mut self, status_message: Option<String>) {
        self.lost = true;
        self.restored_pending = false;
        self.last_message = status_message.unwrap_or_default();
    }

    pub(crate) fn on_context_restored(&mut self) {
        self.lost = false;
        self.restored_pending = true;
        self.restored_count = self.restored_count.saturating_add(1);
        self.last_message.clear();
    }

    #[must_use]
    pub(crate) fn is_lost(&self) -> bool {
        self.lost
    }

    #[must_use]
    pub(crate) fn restored_count(&self) -> u32 {
        self.restored_count
    }

    pub(crate) fn take_restored(&mut self) -> bool {
        core::mem::take(&mut self.restored_pending)
    }

    #[must_use]
    pub(crate) fn last_message(&self) -> String {
        self.last_message.clone()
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
    let dpr = device_pixel_ratio.clamp(1.0, 4.0);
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
}
