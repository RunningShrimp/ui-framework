//! wasm 门面:挂载完整 `forma-workbench` v2 (`WorkbenchApp`) 到真实 Web 平台表面。
//!
//! 呈现链路:
//! - `WorkbenchApp` 以 `1120×700` 逻辑 dp 运行完整三栏 IDE 壳层(`WebAdaptivePack`),
//!   确保坐标空间与 CSS `#stage` (`1120px×700px`) 1:1 对齐;
//! - `CanvasTarget::attach("forma-logical-buffer")` 将 `1120×700` RGBA 帧提交至离屏画布,
//!   再经 `drawImage` 整帧拉伸至按 `backing_size(1120, 700, dpr)` 配置的 `2240×1400`
//!   高分屏 `#stage` 后备缓冲(避免把 `2240×1400` 当作逻辑 dp 造成微缩 UI)。

use std::cell::RefCell;
use std::rc::Rc;

use forma_design::{Platform, SafeAreaInsets};
use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal, FormaError};
use forma_platform::web::{CanvasTarget, WebEnvironmentEvent, WebNavigationHost, WebSurface};
use forma_runtime::{PresentFrame, PresentTarget, ShellEvent, WindowId};
use forma_workbench::{ThemeMode, WorkbenchApp};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::{VIEWPORT_HEIGHT, VIEWPORT_WIDTH};

// 单线程 wasm 下的宿主状态持有(页面 rAF 每帧调用 `tick()` 驱动)。
thread_local! {
    static DEMO: RefCell<Option<Rc<RefCell<Demo>>>> = const { RefCell::new(None) };
}

/// Web Workbench 宿主状态。
struct Demo {
    app: WorkbenchApp,
    surface: WebSurface,
    target: CanvasTarget,
    logical_canvas: HtmlCanvasElement,
    stage_ctx: CanvasRenderingContext2d,
    backing_w: u32,
    backing_h: u32,
    nav: WebNavigationHost,
    last_route: String,
    prefers_dark: bool,
    search_query: String,
    preedit: String,
    dirty: bool,
    frames: u64,
    rendered_frames: u64,
    skipped_frames: u64,
    last_tick_ms: f64,
}

impl Demo {
    /// 单帧:消费 IME/壳事件 → 消费环境/辅助队列 → 同步 hash → 消费指针/键盘输入 → 按需重绘并同步 ARIA / URL hash。
    fn frame(&mut self) -> Result<(), FormaError> {
        sync_monotonic_clock();
        let t0 = now_ms();
        self.frames = self.frames.saturating_add(1);

        let events = self.surface.take_events();
        let mut search_changed = false;
        let mut state_changed = false;

        for env_event in self.surface.take_environment_events() {
            match env_event {
                WebEnvironmentEvent::ColorSchemeChanged(scheme) => {
                    self.prefers_dark = matches!(scheme, ColorScheme::Dark);
                    let current = self.app.preview().addons().theme;
                    let target = if self.prefers_dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    if current != ThemeMode::HighContrast && current != target {
                        self.app.set_theme(target)?;
                        state_changed = true;
                    }
                }
                WebEnvironmentEvent::Signal(EnvironmentSignal::ContrastModeChanged(mode)) => {
                    let current = self.app.preview().addons().theme;
                    if matches!(mode, ContrastMode::High | ContrastMode::ForcedColors) {
                        if current != ThemeMode::HighContrast {
                            self.app.set_theme(ThemeMode::HighContrast)?;
                            state_changed = true;
                        }
                    } else if current == ThemeMode::HighContrast {
                        let target = if self.prefers_dark {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        };
                        self.app.set_theme(target)?;
                        state_changed = true;
                    }
                }
                WebEnvironmentEvent::Signal(_) => {}
            }
        }
        // Drain bounded side queues every frame so 256-slot FIFOs stay serviced.
        let _ = self.surface.take_pointer_button_events();
        let _ = self.surface.take_key_modifier_events();
        let _ = self.surface.take_touch_batches();

        let current_route = self.nav.current_route();
        if let Some(fragment) = route_fragment(&current_route)
            && fragment != self.last_route
        {
            if let Ok(mut restored) =
                WorkbenchApp::from_router_hash(fragment, VIEWPORT_WIDTH, VIEWPORT_HEIGHT)
            {
                let _ = restored.set_safe_area(SafeAreaInsets::zero());
                self.app = restored;
                self.last_route = self.app.router_hash();
                if self.last_route != fragment {
                    // Sandboxed iframes or file:// origins may reject replaceState; keep rendering.
                    let _ = self.nav.replace_route(&self.last_route);
                }
                state_changed = true;
            } else {
                self.last_route = fragment.to_owned();
            }
        }

        for event in events {
            match event {
                ShellEvent::CompositionBegan { .. } => {
                    self.preedit.clear();
                    state_changed = true;
                }
                ShellEvent::CompositionUpdated { text, .. } => {
                    self.preedit = text;
                    state_changed = true;
                }
                ShellEvent::CompositionEnded { text, .. } => {
                    self.preedit.clear();
                    if !text.is_empty() {
                        self.search_query.push_str(&text);
                        search_changed = true;
                    }
                    state_changed = true;
                }
                ShellEvent::CompositionCancelled { .. } => {
                    self.preedit.clear();
                    state_changed = true;
                }
                ShellEvent::TextInput { text, .. } => {
                    if !text.is_empty() {
                        self.search_query.push_str(&text);
                        search_changed = true;
                    }
                    state_changed = true;
                }
                ShellEvent::Resized { .. }
                | ShellEvent::ScaleChanged { .. }
                | ShellEvent::FocusChanged { .. }
                | ShellEvent::RedrawRequested { .. } => {
                    state_changed = true;
                }
                ShellEvent::Opened { .. } | ShellEvent::CloseRequested { .. } => {}
            }
        }

        let inputs = self.surface.take_inputs();
        if !inputs.is_empty() {
            self.app.dispatch_shell_inputs(&inputs)?;
            state_changed = true;
        }

        if search_changed {
            self.app.set_search_query(&self.search_query)?;
        }

        if self.dirty || state_changed {
            self.dirty = false;
            let frame = self.app.render_frame()?;
            self.target.present_frame(
                WindowId(1),
                PresentFrame::CpuPixels {
                    pixels: std::sync::Arc::new(frame),
                    damage: Vec::new(),
                },
            )?;
            self.stage_ctx.set_image_smoothing_enabled(false);
            self.stage_ctx
                .draw_image_with_html_canvas_element_and_dw_and_dh(
                    &self.logical_canvas,
                    0.0,
                    0.0,
                    f64::from(self.backing_w),
                    f64::from(self.backing_h),
                )
                .map_err(|_| FormaError::InvalidOperation {
                    reason: String::from("drawImage blit 到 2x DPR 画布失败"),
                })?;
            self.surface
                .sync_aria_tree(self.app.shell_ax(), self.app.shell_focus())?;
            let route = self.app.router_hash();
            if route != self.last_route {
                // Sandboxed iframes or file:// origins may reject replaceState; keep rendering.
                let _ = self.nav.replace_route(&route);
                self.last_route = route;
            }
            self.rendered_frames = self.rendered_frames.saturating_add(1);
        } else {
            self.skipped_frames = self.skipped_frames.saturating_add(1);
        }

        self.last_tick_ms = (now_ms() - t0).max(0.0);
        Ok(())
    }
}

/// 入口(`#[wasm_bindgen(start)]`,模块实例化即执行)。
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    start_impl()
}

fn start_impl() -> Result<(), JsValue> {
    sync_monotonic_clock();
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;

    let mut surface = WebSurface::attach("stage").map_err(err)?;
    let target = CanvasTarget::attach("forma-logical-buffer")?;
    target.set_backing_size(VIEWPORT_WIDTH, VIEWPORT_HEIGHT);

    let logical_canvas: HtmlCanvasElement = document
        .get_element_by_id("forma-logical-buffer")
        .ok_or_else(|| JsValue::from_str("logical buffer canvas not found"))?
        .dyn_into()
        .map_err(|_| JsValue::from_str("forma-logical-buffer is not a canvas"))?;

    let stage_canvas: HtmlCanvasElement = surface.canvas().clone();
    let dpr = window.device_pixel_ratio();
    let (backing_w, backing_h) =
        forma_platform::web::backing_size(VIEWPORT_WIDTH as f32, VIEWPORT_HEIGHT as f32, dpr);
    stage_canvas.set_width(backing_w.max(1));
    stage_canvas.set_height(backing_h.max(1));

    let stage_ctx: CanvasRenderingContext2d = stage_canvas
        .get_context("2d")
        .map_err(|_| JsValue::from_str("stage get_context failed"))?
        .ok_or_else(|| JsValue::from_str("stage has no 2d context"))?
        .dyn_into()
        .map_err(|_| JsValue::from_str("stage context is not CanvasRenderingContext2d"))?;

    let nav = WebNavigationHost::attach().map_err(err)?;
    let initial_route = nav.current_route();
    let initial_fragment = route_fragment(&initial_route);
    let mut prefers_dark = false;
    let app = if let Some(fragment) = initial_fragment {
        match WorkbenchApp::from_router_hash(fragment, VIEWPORT_WIDTH, VIEWPORT_HEIGHT) {
            Ok(mut restored) => {
                // Keep Web platform semantics when restoring a generic hash.
                let _ = restored.set_safe_area(SafeAreaInsets::zero());
                // Preserve explicitly restored hash theme over initial matchMedia snapshot,
                // while still capturing OS dark preference for HighContrast recovery.
                for env_event in surface.take_environment_events() {
                    if let WebEnvironmentEvent::ColorSchemeChanged(scheme) = env_event {
                        prefers_dark = matches!(scheme, ColorScheme::Dark);
                    }
                }
                restored
            }
            Err(_) => WorkbenchApp::new_for_platform(
                Platform::Web,
                VIEWPORT_WIDTH,
                VIEWPORT_HEIGHT,
                SafeAreaInsets::zero(),
            )
            .map_err(err)?,
        }
    } else {
        WorkbenchApp::new_for_platform(
            Platform::Web,
            VIEWPORT_WIDTH,
            VIEWPORT_HEIGHT,
            SafeAreaInsets::zero(),
        )
        .map_err(err)?
    };
    let last_route = app.router_hash();
    if initial_fragment != Some(last_route.as_str()) {
        // Sandboxed iframes or file:// origins may reject replaceState; keep rendering.
        let _ = nav.replace_route(&last_route);
    }

    let mut demo = Demo {
        app,
        surface,
        target,
        logical_canvas,
        stage_ctx,
        backing_w: backing_w.max(1),
        backing_h: backing_h.max(1),
        nav,
        last_route,
        prefers_dark,
        search_query: String::new(),
        preedit: String::new(),
        dirty: true,
        frames: 0,
        rendered_frames: 0,
        skipped_frames: 0,
        last_tick_ms: 0.0,
    };
    demo.frame().map_err(err)?;

    DEMO.with(|d| *d.borrow_mut() = Some(Rc::new(RefCell::new(demo))));
    Ok(())
}

/// 宿主每帧调用:消费输入/IME 事件 → 按需渲染 Workbench 并同步 ARIA 与 URL hash。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn tick() -> Result<(), JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => demo.borrow_mut().frame().map_err(err),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 动态注册外部字体字节到 Workbench 壳层与隔离预览引擎,并标记下一帧重绘。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn register_font_bytes(bytes: &[u8]) -> Result<(), JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let mut demo = demo.borrow_mut();
            demo.app.register_font_bytes(bytes.to_vec()).map_err(err)?;
            demo.dirty = true;
            Ok(())
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回当前 `WorkbenchApp::router_hash()`。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_hash() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(demo.borrow().app.router_hash()),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回指定 shell action 的逻辑坐标中心 `"x,y"`,找不到返回 `""`。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_action_center(name: &str) -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(match demo.borrow().app.action_center(name) {
            Some((x, y)) => format!("{x:.2},{y:.2}"),
            None => String::new(),
        }),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回 shell AX 树节点数。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_ax_count() -> Result<u32, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            Ok(u32::try_from(demo.borrow().app.shell_ax().entries().count()).unwrap_or(u32::MAX))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回当前目录搜索框查询文本。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_search_query() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(demo.borrow().search_query.clone()),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:直接设置目录搜索框查询文本(用于验证后复位)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_set_search_query(query: &str) -> Result<(), JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let mut demo = demo.borrow_mut();
            demo.search_query = query.to_owned();
            demo.preedit.clear();
            demo.app.set_search_query(query).map_err(err)?;
            demo.dirty = true;
            demo.frame().map_err(err)
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回尚未消费的壳事件数。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_queued() -> Result<u32, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(demo.borrow().surface.queued_event_count()),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回帧跳过/提交统计(JSON)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_present_stats() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let d = demo.borrow();
            Ok(format!(
                "{{\"frames\":{},\"full\":{},\"partial\":0,\"skipped\":{}}}",
                d.frames, d.rendered_frames, d.skipped_frames
            ))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:返回 Workbench 运行态快照(JSON)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_stats() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let d = demo.borrow();
            let preview = d.app.preview();
            let addons = preview.addons();
            let ax_count = d.app.shell_ax().entries().count();
            Ok(format!(
                "{{\"instance_id\":{},\"active_case\":\"{}\",\"theme\":\"{}\",\"brand\":\"{}\",\"mobile_tab\":{},\"command_palette_open\":{},\"search_query\":\"{}\",\"preedit\":\"{}\",\"ax_count\":{},\"logical\":\"{}x{}\",\"backing\":\"{}x{}\",\"tick_ms\":{:.3},\"hash\":\"{}\"}}",
                preview.instance_id(),
                json_escape(&preview.active_case().id),
                json_escape(addons.theme.slug()),
                json_escape(addons.brand.slug()),
                d.app.mobile_tab(),
                d.app.command_palette_open(),
                json_escape(&d.search_query),
                json_escape(&d.preedit),
                ax_count,
                VIEWPORT_WIDTH,
                VIEWPORT_HEIGHT,
                d.backing_w,
                d.backing_h,
                d.last_tick_ms,
                json_escape(&d.app.router_hash()),
            ))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

fn route_fragment(route: &str) -> Option<&str> {
    route
        .find('#')
        .and_then(|i| route.get(i..))
        .filter(|f| *f != "#")
}

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

fn sync_monotonic_clock() {
    let ms = now_ms();
    if ms.is_finite() && ms >= 0.0 {
        let ns = ms * 1_000_000.0;
        let clamped = if ns >= u64::MAX as f64 {
            u64::MAX
        } else {
            ns as u64
        };
        forma_runtime::set_monotonic_clock_ns(clamped);
    }
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// [`forma_kernel::FormaError`] → `JsValue` 错误。
fn err(e: forma_kernel::FormaError) -> JsValue {
    JsValue::from_str(&format!("{e:?}"))
}
