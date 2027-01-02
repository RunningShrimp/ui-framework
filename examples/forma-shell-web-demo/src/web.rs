//! wasm 门面:挂载完整 `forma-workbench` v2 (`WorkbenchApp`) 到真实 Web 平台表面。
//!
//! 呈现链路（`SPEC-V4-03-R3`）:
//! - `WorkbenchApp` 以 `1120×700` 逻辑 dp 运行完整三栏 IDE 壳层(`WebAdaptivePack`),
//!   经 `set_surface_scale` 按原生 `devicePixelRatio` 直接光栅化至物理后备像素;
//! - `WebGpuCanvasTarget::attach("stage")` 延迟获取上下文,经 `negotiate_backend()`
//!   按 `WebGPU` → `WebGL2` → 原生 DPR `Canvas2d` 顺序协商并直接呈现。

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use forma_design::{Platform, SafeAreaInsets};
use forma_kernel::{
    ColorScheme, ColorSpace, ContrastMode, EnvironmentSignal, FormaError, RecordedSceneFrame, Rect,
    SceneItem, WideColor,
};
use forma_platform::web::worker::{
    BrowserWorkerTransport, WebWorkerTelemetryHandle, WebWorkerTelemetrySnapshot,
    probe_web_compute_capabilities, run_worker_cancel_smoke_promise, run_worker_task_promise,
    worker_kind,
};
use forma_platform::web::{
    WebCanvasBackend, WebEnvironmentEvent, WebGpuCanvasTarget, WebNavigationHost, WebSurface,
    backing_size, closure_live_count, filter_frame_inputs, sanitize_dpr,
};
use forma_runtime::{
    PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Size, WaitMode, WindowId,
    WorkerComputePool, check_shared_memory_ready,
};
use forma_workbench::{ThemeMode, WorkbenchApp};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use crate::{VIEWPORT_HEIGHT, VIEWPORT_WIDTH};

struct NegotiationTask {
    future: Option<Pin<Box<dyn Future<Output = ()>>>>,
    scheduled: bool,
    poll_cb: Option<Closure<dyn FnMut(JsValue)>>,
}

// 单线程 wasm 下的宿主状态持有(页面 rAF 每帧调用 `tick()` 驱动)。
thread_local! {
    static DEMO: RefCell<Option<Rc<RefCell<Demo>>>> = const { RefCell::new(None) };
    static NEGOTIATION: RefCell<NegotiationTask> = const {
        RefCell::new(NegotiationTask {
            future: None,
            scheduled: false,
            poll_cb: None,
        })
    };
    static WORKER_POOL: RefCell<Option<Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>>> =
        const { RefCell::new(None) };
    static WORKER_TELEMETRY: RefCell<Option<WebWorkerTelemetryHandle>> =
        const { RefCell::new(None) };
}

/// 零尺寸安全微任务唤醒器（避免引入 `wasm-bindgen-futures`）。
struct MicrotaskWaker;

impl Wake for MicrotaskWaker {
    fn wake(self: Arc<Self>) {
        schedule_negotiation_poll();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        schedule_negotiation_poll();
    }
}

fn schedule_negotiation_poll() {
    let cb_fn = NEGOTIATION.with(|cell| {
        if let Ok(mut task) = cell.try_borrow_mut() {
            if task.scheduled {
                return None;
            }
            task.scheduled = true;
            let cb = task.poll_cb.get_or_insert_with(|| {
                Closure::wrap(Box::new(|_val: JsValue| {
                    poll_negotiation_once();
                }) as Box<dyn FnMut(JsValue)>)
            });
            Some(cb.as_ref().unchecked_ref::<js_sys::Function>().clone())
        } else {
            None
        }
    });
    let Some(cb_fn) = cb_fn else {
        return;
    };
    let resolved = js_sys::Promise::resolve(&JsValue::UNDEFINED);
    if let Ok(then_val) = js_sys::Reflect::get(&resolved, &JsValue::from_str("then"))
        && let Ok(then_fn) = then_val.dyn_into::<js_sys::Function>()
    {
        let _ = then_fn.call1(&resolved, &cb_fn);
    }
}

fn poll_negotiation_once() {
    let mut fut = NEGOTIATION.with(|cell| {
        if let Ok(mut task) = cell.try_borrow_mut() {
            task.scheduled = false;
            task.future.take()
        } else {
            None
        }
    });
    let Some(mut pinned) = fut.take() else {
        return;
    };
    let waker = Waker::from(Arc::new(MicrotaskWaker));
    let mut cx = Context::from_waker(&waker);
    if matches!(pinned.as_mut().poll(&mut cx), Poll::Pending) {
        NEGOTIATION.with(|cell| {
            if let Ok(mut task) = cell.try_borrow_mut() {
                task.future = Some(pinned);
            }
        });
    }
}

fn apply_surface_dpr(
    app: &mut WorkbenchApp,
    backing_w: u32,
    backing_h: u32,
    dpr: f32,
) -> Result<(), FormaError> {
    app.set_surface_scale(backing_w.max(1), backing_h.max(1), dpr)
}

/// Web Workbench 宿主状态。
struct Demo {
    app: WorkbenchApp,
    surface: WebSurface,
    target: Option<WebGpuCanvasTarget>,
    active_backend: WebCanvasBackend,
    dpr: f32,
    backing_w: u32,
    backing_h: u32,
    nav: WebNavigationHost,
    last_route: String,
    prefers_dark: bool,
    search_query: String,
    preedit: String,
    window_focused: bool,
    context_lost: bool,
    context_restored_count: u32,
    context_loss_message: String,
    dirty: bool,
    frames: u64,
    rendered_frames: u64,
    partial_frames: u64,
    skipped_frames: u64,
    last_tick_ms: f64,
    last_counters: forma_platform::web::scene_gpu::WebPresentCounters,
}

impl Demo {
    /// 单帧:消费 IME/壳事件 → 消费环境/辅助队列 → 同步 hash → 消费指针/键盘输入 → 按需重绘并同步 ARIA / URL hash。
    fn frame(&mut self) -> Result<(), FormaError> {
        sync_monotonic_clock();
        let t0 = now_ms();
        self.frames = self.frames.saturating_add(1);

        let batch = self.surface.drain_frame_events();
        let mut search_changed = false;
        let mut state_changed = false;

        for env_event in &batch.env_events {
            match *env_event {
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

        let current_route = self.nav.current_route();
        if let Some(fragment) = route_fragment(&current_route)
            && fragment != self.last_route
        {
            if let Ok(mut restored) =
                WorkbenchApp::from_router_hash(fragment, VIEWPORT_WIDTH, VIEWPORT_HEIGHT)
            {
                let _ = restored.set_safe_area(SafeAreaInsets::zero());
                // `from_router_hash` defaults `scale_factor` to 1.0; preserve native DPR.
                apply_surface_dpr(&mut restored, self.backing_w, self.backing_h, self.dpr)?;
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

        for event in batch.shell_events.iter().cloned() {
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
                ShellEvent::Resized { scale_factor, .. }
                | ShellEvent::ScaleChanged { scale_factor, .. } => {
                    let next = sanitize_dpr(f64::from(scale_factor)) as f32;
                    if (next - self.dpr).abs() > f32::EPSILON {
                        let (bw, bh) = backing_size(
                            VIEWPORT_WIDTH as f32,
                            VIEWPORT_HEIGHT as f32,
                            f64::from(next),
                        );
                        apply_surface_dpr(&mut self.app, bw, bh, next)?;
                        self.dpr = next;
                        self.backing_w = bw;
                        self.backing_h = bh;
                        if let Some(target) = self.target.as_ref() {
                            target.set_backing_size(bw, bh);
                        }
                    }
                    state_changed = true;
                }
                ShellEvent::FocusChanged { focused, .. } => {
                    self.window_focused = focused;
                    state_changed = true;
                }
                ShellEvent::RedrawRequested { .. } => {
                    state_changed = true;
                }
                ShellEvent::Opened { .. } | ShellEvent::CloseRequested { .. } => {}
            }
        }

        let (legacy_inputs, extended_inputs) = filter_frame_inputs(&batch);
        if !legacy_inputs.is_empty() || !extended_inputs.is_empty() {
            self.app
                .dispatch_shell_frame_inputs(&legacy_inputs, &extended_inputs)?;
            state_changed = true;
        }

        if search_changed {
            self.app.set_search_query(&self.search_query)?;
        }

        // Sync hidden <input> IME candidate anchor every frame (quantized cache skips redundant DOM writes).
        self.surface.update_ime_caret_rect_in_viewport(
            self.window_focused
                .then(|| self.app.shell_ime_cursor_rect())
                .flatten(),
            VIEWPORT_WIDTH as f32,
            VIEWPORT_HEIGHT as f32,
        );

        if let Some(target) = self.target.as_ref() {
            let is_lost = target.is_context_lost();
            let restored_count = target.context_restored_count();
            if restored_count != self.context_restored_count {
                state_changed = true;
            }
            self.context_lost = is_lost;
            self.context_restored_count = restored_count;
            self.context_loss_message = target.last_context_loss_message();
        }

        if self.dirty || state_changed {
            if self.target.is_none() {
                // Negotiation holds `target` across `.await`; keep `dirty` set until restored.
                self.dirty = true;
                self.skipped_frames = self.skipped_frames.saturating_add(1);
                self.last_tick_ms = (now_ms() - t0).max(0.0);
                return Ok(());
            }
            if self.context_lost {
                // Keep `dirty` set until `webglcontextrestored` clears context loss so rAF ticks stay quiet.
                self.dirty = true;
                self.skipped_frames = self.skipped_frames.saturating_add(1);
                self.last_tick_ms = (now_ms() - t0).max(0.0);
                return Ok(());
            }
            self.dirty = false;
            let use_scene_direct = self
                .target
                .as_ref()
                .is_some_and(PresentTarget::supports_scene_direct);
            if use_scene_direct {
                let scene = self.app.render_scene_frame()?;
                if let Some(target) = self.target.as_mut() {
                    self.context_lost = target.is_context_lost();
                    self.context_restored_count = target.context_restored_count();
                    self.context_loss_message = target.last_context_loss_message();
                    if target.canvas().width() != self.backing_w
                        || target.canvas().height() != self.backing_h
                    {
                        target.set_backing_size(self.backing_w, self.backing_h);
                    }
                    self.app.sync_shell_fonts_to_target(target)?;
                    let outcome = target.present_frame(
                        WindowId(1),
                        PresentFrame::SceneDirect {
                            scene,
                            damage: Vec::new(),
                            viewport: Size {
                                width: VIEWPORT_WIDTH as f32,
                                height: VIEWPORT_HEIGHT as f32,
                            },
                            scale_factor: self.dpr,
                        },
                    )?;
                    if matches!(outcome, PresentOutcome::PresentedPartial { .. }) {
                        self.partial_frames = self.partial_frames.saturating_add(1);
                    }
                    self.last_counters = target.present_counters();
                }
            } else {
                let frame = self.app.render_frame()?;
                if let Some(target) = self.target.as_mut() {
                    self.context_lost = target.is_context_lost();
                    self.context_restored_count = target.context_restored_count();
                    self.context_loss_message = target.last_context_loss_message();
                    if target.canvas().width() != frame.width
                        || target.canvas().height() != frame.height
                    {
                        target.set_backing_size(frame.width, frame.height);
                        self.backing_w = frame.width;
                        self.backing_h = frame.height;
                    }
                    let outcome = target.present_frame(
                        WindowId(1),
                        PresentFrame::CpuPixels {
                            pixels: Arc::new(frame),
                            damage: Vec::new(),
                        },
                    )?;
                    if matches!(outcome, PresentOutcome::PresentedPartial { .. }) {
                        self.partial_frames = self.partial_frames.saturating_add(1);
                    }
                    self.last_counters = target.present_counters();
                }
            }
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

    let mut surface = WebSurface::attach("stage").map_err(err)?;
    let target = WebGpuCanvasTarget::attach("stage")?;

    let eff_dpr = sanitize_dpr(window.device_pixel_ratio());
    let (backing_w, backing_h) =
        backing_size(VIEWPORT_WIDTH as f32, VIEWPORT_HEIGHT as f32, eff_dpr);
    target.set_backing_size(backing_w, backing_h);

    let nav = WebNavigationHost::attach().map_err(err)?;
    let initial_route = nav.current_route();
    let initial_fragment = route_fragment(&initial_route);
    let mut prefers_dark = false;
    let mut app = if let Some(fragment) = initial_fragment {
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
    let dpr_f32 = eff_dpr as f32;
    apply_surface_dpr(&mut app, backing_w, backing_h, dpr_f32).map_err(err)?;
    let last_route = app.router_hash();
    if initial_fragment != Some(last_route.as_str()) {
        // Sandboxed iframes or file:// origins may reject replaceState; keep rendering.
        let _ = nav.replace_route(&last_route);
    }

    // Do NOT call `demo.frame()` here so `#stage` stays unlocked until `negotiate_backend()`.
    let demo = Demo {
        app,
        surface,
        target: Some(target),
        active_backend: WebCanvasBackend::Canvas2d,
        dpr: dpr_f32,
        backing_w: backing_w.max(1),
        backing_h: backing_h.max(1),
        nav,
        last_route,
        prefers_dark,
        search_query: String::new(),
        preedit: String::new(),
        window_focused: true,
        context_lost: false,
        context_restored_count: 0,
        context_loss_message: String::new(),
        dirty: true,
        frames: 0,
        rendered_frames: 0,
        partial_frames: 0,
        skipped_frames: 0,
        last_tick_ms: 0.0,
        last_counters: forma_platform::web::scene_gpu::WebPresentCounters::default(),
    };

    DEMO.with(|d| *d.borrow_mut() = Some(Rc::new(RefCell::new(demo))));
    Ok(())
}

/// 异步协商 `#stage` 渲染后端（`WebGPU` → `WebGL2` → 原生 DPR `Canvas2d`）并提交首帧。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn negotiate_backend() -> js_sys::Promise {
    js_sys::Promise::new(&mut |resolve, reject| {
        let demo_rc = DEMO.with(|d| d.borrow().clone());
        let Some(demo_rc) = demo_rc else {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("demo 未初始化"));
            return;
        };
        let target_opt = match demo_rc.try_borrow_mut() {
            Ok(mut d) => d.target.take(),
            Err(_) => None,
        };
        let Some(mut target) = target_opt else {
            let _ = reject.call1(
                &JsValue::UNDEFINED,
                &JsValue::from_str("backend negotiation already in progress"),
            );
            return;
        };

        let fut: Pin<Box<dyn Future<Output = ()>>> = Box::pin(async move {
            let backend = target.negotiate_backend().await;
            let frame_res = match demo_rc.try_borrow_mut() {
                Ok(mut d) => {
                    // Restore `target` and backend metadata BEFORE calling `frame()`.
                    let is_lost = target.is_context_lost();
                    let restored_count = target.context_restored_count();
                    let loss_msg = target.last_context_loss_message();
                    d.target = Some(target);
                    d.active_backend = backend;
                    d.context_lost = is_lost;
                    d.context_restored_count = restored_count;
                    d.context_loss_message = loss_msg.clone();
                    d.dirty = true;
                    if is_lost {
                        Err(JsValue::from_str(&format!(
                            "graphics backend {} unavailable: {}",
                            backend.as_str(),
                            loss_msg
                        )))
                    } else {
                        d.frame().map_err(err)
                    }
                }
                Err(_) => Err(JsValue::from_str("demo state busy after negotiation")),
            };
            match frame_res {
                Ok(()) => {
                    let _ =
                        resolve.call1(&JsValue::UNDEFINED, &JsValue::from_str(backend.as_str()));
                }
                Err(e) => {
                    let _ = reject.call1(&JsValue::UNDEFINED, &e);
                }
            }
        });

        NEGOTIATION.with(|cell| {
            if let Ok(mut task) = cell.try_borrow_mut() {
                task.future = Some(fut);
                task.scheduled = false;
            }
        });
        poll_negotiation_once();
    })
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

/// 调试探针:返回首个已挂载 `Role::TextInput` 的逻辑坐标中心 `"x,y"`,找不到返回 `""`。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_text_input_center() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(match demo.borrow().app.text_input_center() {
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

fn format_present_stats(d: &Demo) -> String {
    let c = d
        .target
        .as_ref()
        .map_or(d.last_counters, WebGpuCanvasTarget::present_counters);
    let implicit_cpu = d
        .target
        .as_ref()
        .is_some_and(WebGpuCanvasTarget::implicit_canvas2d_from_cpu);
    let last_err = d
        .target
        .as_ref()
        .and_then(WebGpuCanvasTarget::last_negotiation_error)
        .unwrap_or("");
    format!(
        "{{\"frames\":{},\"full\":{},\"partial\":{},\"skipped\":{},\"scene_direct_frames\":{},\"cpu_pixels_uploads\":{},\"cpu_pixels_bytes_uploaded\":{},\"glyph_atlas_hits\":{},\"glyph_atlas_misses\":{},\"glyph_atlas_uploads\":{},\"glyph_atlas_evictions\":{},\"image_cache_hits\":{},\"image_cache_uploads\":{},\"draw_calls\":{},\"dirty_rects_honored\":{},\"backdrop_blur_mode\":\"{}\",\"backdrop_blur_fallbacks\":{},\"wide_color_mode\":\"{}\",\"wide_color_clamped\":{},\"closure_live_count\":{},\"implicit_canvas2d_from_cpu\":{},\"last_negotiation_error\":\"{}\"}}",
        d.frames,
        d.rendered_frames,
        d.partial_frames,
        d.skipped_frames,
        c.scene_direct_frames,
        c.cpu_pixels_uploads,
        c.cpu_pixels_bytes_uploaded,
        c.glyph_atlas_hits,
        c.glyph_atlas_misses,
        c.glyph_atlas_uploads,
        c.glyph_atlas_evictions,
        c.image_cache_hits,
        c.image_cache_uploads,
        c.draw_calls,
        c.dirty_rects_honored,
        c.backdrop_blur_mode.as_str(),
        c.backdrop_blur_fallbacks,
        c.wide_color_mode.as_str(),
        c.wide_color_clamped,
        closure_live_count(),
        implicit_cpu,
        json_escape(last_err),
    )
}

/// 调试探针:返回帧跳过/提交统计及 `WebPresentCounters`(JSON)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_present_stats() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => Ok(format_present_stats(&demo.borrow())),
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

/// 调试探针:在隔离的两帧 `SceneDirect` 序列中验证局部 `damage`、`BackdropBlur` 与 `WideRect` 遥测。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_probe_scene_effects() -> Result<String, JsValue> {
    DEMO.with(|d| match d.borrow().as_ref() {
        Some(demo) => {
            let mut d = demo.borrow_mut();
            let supports_direct = d
                .target
                .as_ref()
                .is_some_and(PresentTarget::supports_scene_direct);
            if !supports_direct {
                return Err(JsValue::from_str("scene_direct unsupported"));
            }
            let viewport = Size {
                width: VIEWPORT_WIDTH as f32,
                height: VIEWPORT_HEIGHT as f32,
            };
            let dpr = d.dpr;
            let base = RecordedSceneFrame {
                frame_index: 1,
                items: vec![SceneItem::WideRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: VIEWPORT_WIDTH as f32,
                        height: VIEWPORT_HEIGHT as f32,
                    },
                    radii: [0.0; 4],
                    color: WideColor {
                        space: ColorSpace::Srgb,
                        r: 0.94,
                        g: 0.95,
                        b: 0.97,
                        alpha: 1.0,
                    },
                    clip: None,
                }],
            };
            let fx = RecordedSceneFrame {
                frame_index: 2,
                items: vec![
                    SceneItem::BackdropBlur {
                        rect: Rect {
                            x: 20.0,
                            y: 20.0,
                            width: 80.0,
                            height: 40.0,
                        },
                        radii: [8.0; 4],
                        sigma: 6.0,
                        tint: [255, 255, 255, 128],
                        clip: None,
                    },
                    SceneItem::WideRect {
                        rect: Rect {
                            x: 24.0,
                            y: 24.0,
                            width: 60.0,
                            height: 30.0,
                        },
                        radii: [4.0; 4],
                        color: WideColor {
                            space: ColorSpace::ExtendedLinear,
                            r: 1.35,
                            g: 0.25,
                            b: 0.05,
                            alpha: 0.9,
                        },
                        clip: None,
                    },
                ],
            };
            let mut partial_inc = 0u64;
            let demo_ref = &mut *d;
            if let Some(target) = demo_ref.target.as_mut() {
                demo_ref
                    .app
                    .sync_shell_fonts_to_target(target)
                    .map_err(err)?;
                let _ = target
                    .present_frame(
                        WindowId(1),
                        PresentFrame::SceneDirect {
                            scene: Arc::new(base),
                            damage: Vec::new(),
                            viewport,
                            scale_factor: dpr,
                        },
                    )
                    .map_err(err)?;
                let outcome = target
                    .present_frame(
                        WindowId(1),
                        PresentFrame::SceneDirect {
                            scene: Arc::new(fx),
                            damage: vec![Rect {
                                x: 16.0,
                                y: 16.0,
                                width: 128.0,
                                height: 96.0,
                            }],
                            viewport,
                            scale_factor: dpr,
                        },
                    )
                    .map_err(err)?;
                if matches!(outcome, PresentOutcome::PresentedPartial { .. }) {
                    partial_inc = 1;
                }
                d.last_counters = target.present_counters();
            }
            d.partial_frames = d.partial_frames.saturating_add(partial_inc);
            d.dirty = true;
            Ok(format_present_stats(&d))
        }
        None => Err(JsValue::from_str("demo 未初始化")),
    })
}

type SharedWorkerPool = Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>;

fn ensure_worker_pool() -> Result<(SharedWorkerPool, WebWorkerTelemetryHandle), FormaError> {
    let existing_pool = WORKER_POOL.with(|cell| cell.borrow().clone());
    let existing_tel = WORKER_TELEMETRY.with(|cell| cell.borrow().clone());
    if let (Some(pool), Some(tel)) = (existing_pool, existing_tel) {
        return Ok((pool, tel));
    }
    let transport = BrowserWorkerTransport::new_default(2)?;
    let telemetry = transport.telemetry_handle();
    let pool = WorkerComputePool::new(transport, 2, 8)?;
    let rc = Rc::new(RefCell::new(pool));
    WORKER_POOL.with(|cell| *cell.borrow_mut() = Some(Rc::clone(&rc)));
    WORKER_TELEMETRY.with(|cell| *cell.borrow_mut() = Some(telemetry.clone()));
    Ok((rc, telemetry))
}

/// 调试探针:返回 Web Worker / `COOP` / `COEP` / `SharedArrayBuffer` 实时探测结果(JSON)。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_worker_status() -> Result<String, JsValue> {
    let caps = probe_web_compute_capabilities();
    let capability = match caps.classify() {
        forma_runtime::ComputeCapabilityStatus::NativeThreads => "native-threads",
        forma_runtime::ComputeCapabilityStatus::SharedMemoryWorkers => "shared-memory-workers",
        forma_runtime::ComputeCapabilityStatus::MessageWorkersOnly => "message-workers-only",
        forma_runtime::ComputeCapabilityStatus::Unavailable { .. } => "unavailable",
    };
    let reason = caps.shared_memory_unavailable_reason().unwrap_or("");
    let snap = WORKER_TELEMETRY
        .with(|cell| {
            cell.borrow()
                .as_ref()
                .map(WebWorkerTelemetryHandle::snapshot)
        })
        .unwrap_or_else(|| WebWorkerTelemetrySnapshot {
            transport_mode: if caps.worker_supported
                && caps.cross_origin_isolated
                && caps.shared_array_buffer
            {
                "atomics-ring"
            } else {
                "post-message"
            },
            ..WebWorkerTelemetrySnapshot::default()
        });
    Ok(format!(
        "{{\"worker_supported\":{},\"shared_array_buffer\":{},\"cross_origin_isolated\":{},\"capability\":\"{}\",\"shared_memory_reason\":\"{}\",\"worker_kind\":\"{}\",\"wait_mode\":\"{}\",\"transport_mode\":\"{}\",\"cancel_mode\":\"{}\",\"atomics_roundtrips\":{},\"cooperative_cancels\":{},\"terminate_fallbacks\":{},\"closure_live_count\":{}}}",
        caps.worker_supported,
        caps.shared_array_buffer,
        caps.cross_origin_isolated,
        capability,
        json_escape(reason),
        worker_kind(),
        WaitMode::current_target().as_str(),
        snap.transport_mode,
        snap.cancel_mode,
        snap.atomics_roundtrips,
        snap.cooperative_cancels,
        snap.terminate_fallbacks,
        closure_live_count(),
    ))
}

/// 调试探针:按模式(`"echo"` / `"panic"` / `"cancel"` / `"shared_memory"`)验证 Web Worker。
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn debug_worker_smoke(mode: &str) -> js_sys::Promise {
    match mode {
        "shared_memory" => {
            let caps = probe_web_compute_capabilities();
            if let Err(e) = check_shared_memory_ready(caps) {
                return js_sys::Promise::reject(&err(e));
            }
            match ensure_worker_pool() {
                Ok((pool, _)) => run_worker_task_promise(&pool, "echo", b"shm-ok", true, 2000),
                Err(e) => js_sys::Promise::reject(&err(e)),
            }
        }
        "echo" => match ensure_worker_pool() {
            Ok((pool, _)) => run_worker_task_promise(&pool, "echo", b"forma-ok", false, 2000),
            Err(e) => js_sys::Promise::reject(&err(e)),
        },
        "panic" => match ensure_worker_pool() {
            Ok((pool, _)) => run_worker_task_promise(&pool, "panic_test", b"", false, 2000),
            Err(e) => js_sys::Promise::reject(&err(e)),
        },
        "cancel" => match ensure_worker_pool() {
            Ok((pool, telemetry)) => run_worker_cancel_smoke_promise(&pool, &telemetry, 1500),
            Err(e) => js_sys::Promise::reject(&err(e)),
        },
        _ => js_sys::Promise::reject(&JsValue::from_str("unknown worker smoke mode")),
    }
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
            let pixel_buffer_bytes = u64::from(d.backing_w)
                .saturating_mul(u64::from(d.backing_h))
                .saturating_mul(4);
            let (
                context_lost,
                context_restored_count,
                context_loss_message,
                implicit_cpu,
                last_err,
            ) = match d.target.as_ref() {
                Some(target) => (
                    target.is_context_lost(),
                    target.context_restored_count(),
                    target.last_context_loss_message(),
                    target.implicit_canvas2d_from_cpu(),
                    target.last_negotiation_error().unwrap_or(""),
                ),
                None => (
                    d.context_lost,
                    d.context_restored_count,
                    d.context_loss_message.clone(),
                    false,
                    "",
                ),
            };
            Ok(format!(
                "{{\"instance_id\":{},\"active_case\":\"{}\",\"theme\":\"{}\",\"brand\":\"{}\",\"mobile_tab\":{},\"command_palette_open\":{},\"search_query\":\"{}\",\"preedit\":\"{}\",\"ax_count\":{},\"logical\":\"{}x{}\",\"backing\":\"{}x{}\",\"tick_ms\":{:.3},\"hash\":\"{}\",\"backend\":\"{}\",\"dpr\":{:.3},\"context_lost\":{},\"context_restored_count\":{},\"context_loss_message\":\"{}\",\"implicit_canvas2d_from_cpu\":{},\"last_negotiation_error\":\"{}\",\"pixel_buffer_bytes\":{},\"retained_scene_bytes\":0}}",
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
                d.active_backend.as_str(),
                d.dpr,
                context_lost,
                context_restored_count,
                json_escape(&context_loss_message),
                implicit_cpu,
                json_escape(last_err),
                pixel_buffer_bytes,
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
    JsValue::from_str(&e.to_string())
}
