//! Web 平台表面(`Surface` 实现,壳层 M5 / `SPEC-04-R2`):DOM 事件 → [`ShellEvent`] / [`EngineInput`]。
//!
//! 关键改进(`SPEC-04-R2`):
//! - 挂载隐藏 `<input>` IME 桥接元素并监听 `compositionstart` / `compositionupdate` /
//!   `compositionend` / `input`,修复裸 `<canvas>` 无法弹出/接收中文 IME 组合的问题;
//! - 挂载隐藏 DOM/ARIA 语义镜像容器,可通过 [`WebSurface::sync_aria_tree`] 同步 `AccessibilityTree`;
//! - `Drop` 精确调用 `remove_event_listener_with_callback` 解绑全部监听器并清理辅助节点;
//! - 显式报告 `PlatformCapabilities::PRESENT_PIXELS | IME | ACCESSIBILITY`。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use forma_kernel::{
    AccessibilityTree, ClipboardPayload, DragDropEvent, EventType, FormaError, Key, KeyModifiers,
    NodeId, PointerButton, TouchBatch, TouchPoint,
};
use forma_runtime::{
    EngineInput, PlatformCapabilities, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    Blob, BlobPropertyBag, ClipboardItem, CompositionEvent, DragEvent, EventTarget,
    HtmlCanvasElement, HtmlInputElement, InputEvent, KeyboardEvent, MediaQueryListEvent,
    PointerEvent, TouchEvent, WheelEvent,
};

use crate::web::aria_mirror::{build_aria_mirror, sync_aria_dom};
use crate::web::clipboard_dnd::WebClipboardDndState;
use crate::web::{
    MEDIA_QUERY_DARK, MEDIA_QUERY_FORCED_COLORS, MEDIA_QUERY_HIGH_CONTRAST,
    MEDIA_QUERY_REDUCED_MOTION, MediaQuerySnapshot, MediaQueryWatcher, WebEnvironmentEvent,
};

/// 本平台表面固定单窗口句柄。
const WINDOW_ID: WindowId = WindowId(1);
/// 辅助队列(指针按键/修饰键/触控/环境事件)FIFO 上限,防止宿主未排空时无界增长。
const MAX_SIDE_QUEUE_EVENTS: usize = 256;

fn push_bounded<T>(queue: &mut Vec<T>, item: T) {
    if queue.len() >= MAX_SIDE_QUEUE_EVENTS {
        let overflow = queue.len() + 1 - MAX_SIDE_QUEUE_EVENTS;
        queue.drain(..overflow);
    }
    queue.push(item);
}

type EventClosure = Closure<dyn FnMut(web_sys::Event)>;
type JsValueClosure = Closure<dyn FnMut(wasm_bindgen::JsValue)>;
type ListenerEntry = (EventTarget, &'static str, EventClosure);
type ResizeObserverHandle = (wasm_bindgen::JsValue, JsValueClosure);

struct ResolutionWatcherState {
    mql: Option<web_sys::MediaQueryList>,
    callback_fn: Option<js_sys::Function>,
    closure: Option<EventClosure>,
}

/// 共享事件队列(闭包写入,宿主经 `drain_frame_events` 原子排空)。
type Queues = crate::web::WebEventQueues;

/// Web 表面状态。
pub struct WebSurface {
    /// 画布元素(尺寸来源与指针目标)。
    canvas: HtmlCanvasElement,
    /// 隐藏 `<input>` IME 桥接元素。
    ime_input: HtmlInputElement,
    /// DOM/ARIA 语义镜像容器。
    aria_container: web_sys::Element,
    /// 逻辑宽(px,来自画布 CSS 尺寸)。
    width: Rc<Cell<u32>>,
    /// 逻辑高(px)。
    height: Rc<Cell<u32>>,
    /// 设备像素比(窗口级)。
    scale: Rc<Cell<f64>>,
    /// 焦点状态。
    focused: Rc<Cell<bool>>,
    /// 窗口是否打开。
    open: Rc<Cell<bool>>,
    /// 事件/输入队列(闭包与宿主共享)。
    queues: Rc<RefCell<Queues>>,
    /// 最近一次键盘修饰键位掩码。
    last_modifiers: Rc<Cell<KeyModifiers>>,
    /// 最近一次指针按键。
    last_pointer_button: Rc<Cell<Option<PointerButton>>>,
    /// 已注册监听器列表(`Drop` 时精确移除,零泄漏)。
    listeners: Vec<ListenerEntry>,
    /// Optional canvas `ResizeObserver` handle (`disconnect()` + closure release on `Drop`).
    resize_observer: Option<ResizeObserverHandle>,
    /// Dynamic `matchMedia('(resolution: ...dppx)')` listener re-armed across DPR changes.
    resolution_watcher: Rc<RefCell<ResolutionWatcherState>>,
    /// 富剪贴板缓存与跨应用拖放状态机。
    clip_dnd: Rc<RefCell<WebClipboardDndState>>,
    /// 最近一次异步 `navigator.clipboard.write` 拒绝原因。
    last_clipboard_error: Rc<RefCell<Option<String>>>,
    /// 异步 Promise `.catch` 回调（单实例持久化复用，避免在途 Promise 被提前释放）。
    clipboard_catch: RefCell<Option<JsValueClosure>>,
    /// 隐藏 IME `<input>` 上次写入的量化样式键 `(left_10, top_10, width_10, height_10)`。
    last_ime_style_key: Cell<Option<(i32, i32, i32, i32)>>,
}

impl Drop for WebSurface {
    fn drop(&mut self) {
        disconnect_resize_observer(&mut self.resize_observer);
        cleanup_resolution_watcher(&self.resolution_watcher);
        for (target, name, closure) in self.listeners.drain(..) {
            let _ =
                target.remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
        }
        self.ime_input.remove();
        self.aria_container.remove();
    }
}

impl WebSurface {
    /// 附着到指定 id 的画布,创建隐藏 `<input>` IME 桥与 ARIA 镜像容器并注册事件监听。
    ///
    /// # Errors
    /// 画布不存在/上下文初始化失败/事件注册失败 → [`FormaError::InvalidOperation`]。
    pub fn attach(canvas_id: &str) -> Result<Self, FormaError> {
        crate::install_system_locale_provider();
        let window = web_sys::window().ok_or_else(|| invalid("window 不可用"))?;
        let document = window
            .document()
            .ok_or_else(|| invalid("document 不可用"))?;
        let element = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| invalid("画布元素不存在"))?;
        let canvas: HtmlCanvasElement = element
            .dyn_into()
            .map_err(|_| invalid("元素不是 <canvas>"))?;

        let ime_input: HtmlInputElement = document
            .create_element("input")
            .map_err(|_| invalid("创建隐藏 IME <input> 失败"))?
            .dyn_into()
            .map_err(|_| invalid("IME 元素不是 HtmlInputElement"))?;
        let _ = ime_input.set_attribute("type", "text");
        let _ = ime_input.set_attribute("aria-hidden", "true");
        let _ = ime_input.set_attribute("autocomplete", "off");
        let _ = ime_input.set_attribute(
            "style",
            "position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none;",
        );

        let aria_container = document
            .create_element("div")
            .map_err(|_| invalid("创建 ARIA 镜像容器失败"))?;
        let _ = aria_container.set_attribute("data-forma-aria-mirror", "true");
        let _ = aria_container.set_attribute(
            "style",
            "position:fixed;left:-9999px;top:0;width:1px;height:1px;overflow:hidden;",
        );

        if let Some(body) = document.body() {
            let _ = body.append_child(&ime_input);
            let _ = body.append_child(&aria_container);
        }

        let initial_w = canvas.client_width().max(1) as u32;
        let initial_h = canvas.client_height().max(1) as u32;
        let initial_dpr = crate::web::sanitize_dpr(window.device_pixel_ratio());
        let width = Rc::new(Cell::new(initial_w));
        let height = Rc::new(Cell::new(initial_h));
        let scale = Rc::new(Cell::new(initial_dpr));
        let metrics = Rc::new(RefCell::new(crate::web::WebSurfaceMetrics::new(
            initial_w,
            initial_h,
            initial_dpr,
        )));
        let focused = Rc::new(Cell::new(true));
        let open = Rc::new(Cell::new(true));
        let composing = Rc::new(Cell::new(false));
        let queues = Rc::new(RefCell::new(Queues::default()));
        let media_watcher = Rc::new(RefCell::new(MediaQueryWatcher::new()));
        let resolution_watcher = Rc::new(RefCell::new(ResolutionWatcherState {
            mql: None,
            callback_fn: None,
            closure: None,
        }));
        let mut resize_observer: Option<ResizeObserverHandle> = None;
        let clip_dnd = Rc::new(RefCell::new(WebClipboardDndState::new(false)));
        let last_clipboard_error = Rc::new(RefCell::new(None));
        let last_modifiers = Rc::new(Cell::new(KeyModifiers::default()));
        let last_pointer_button = Rc::new(Cell::new(None));

        let mut listeners: Vec<ListenerEntry> = Vec::new();
        let attach_res: Result<(), FormaError> = (|| {
            let canvas_target: &EventTarget = canvas.as_ref();
            let ime_target: &EventTarget = ime_input.as_ref();

            register(&mut listeners, canvas_target, "pointerdown", {
                let queues = Rc::clone(&queues);
                let ime_input = ime_input.clone();
                let last_pointer_button = Rc::clone(&last_pointer_button);
                move |event: web_sys::Event| {
                    // 点击画布时聚焦隐藏 <input>,确保浏览器弹出中文 IME 候选窗。
                    let _ = ime_input.focus();
                    if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                        let button = crate::web::mapping::pointer_button(pointer.button());
                        let x = f64::from(pointer.offset_x());
                        let y = f64::from(pointer.offset_y());
                        let sample = crate::web::mapping::pointer_sample(
                            pointer.pointer_id().max(0) as u32,
                            crate::web::mapping::pointer_kind_from_dom(&pointer.pointer_type()),
                            Some(button),
                            pointer.buttons(),
                            x,
                            y,
                            pointer.pressure(),
                            pointer.tilt_x() as f32,
                            pointer.tilt_y() as f32,
                            pointer.twist() as f32,
                        );
                        let mods = crate::web::mapping::modifiers(
                            pointer.shift_key(),
                            pointer.ctrl_key(),
                            pointer.alt_key(),
                            pointer.meta_key(),
                        );
                        last_pointer_button.set(Some(button));
                        let mut q = queues.borrow_mut();
                        push_bounded(
                            &mut q.pointer_buttons,
                            (EventType::PointerDown, button, x, y),
                        );
                        push_bounded(
                            &mut q.extended_inputs,
                            forma_runtime::ExtendedEngineInput::PointerEvent {
                                event_type: EventType::PointerDown,
                                sample,
                                modifiers: mods,
                                source: forma_kernel::InputSource::Human,
                            },
                        );
                        drop(q);
                        push_input(&queues, EventType::PointerDown, x, y, 0.0);
                    }
                }
            })?;
            register(&mut listeners, canvas_target, "pointerup", {
                let queues = Rc::clone(&queues);
                let last_pointer_button = Rc::clone(&last_pointer_button);
                move |event: web_sys::Event| {
                    if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                        let button = crate::web::mapping::pointer_button(pointer.button());
                        let x = f64::from(pointer.offset_x());
                        let y = f64::from(pointer.offset_y());
                        let sample = crate::web::mapping::pointer_sample(
                            pointer.pointer_id().max(0) as u32,
                            crate::web::mapping::pointer_kind_from_dom(&pointer.pointer_type()),
                            Some(button),
                            pointer.buttons(),
                            x,
                            y,
                            pointer.pressure(),
                            pointer.tilt_x() as f32,
                            pointer.tilt_y() as f32,
                            pointer.twist() as f32,
                        );
                        let mods = crate::web::mapping::modifiers(
                            pointer.shift_key(),
                            pointer.ctrl_key(),
                            pointer.alt_key(),
                            pointer.meta_key(),
                        );
                        last_pointer_button.set(Some(button));
                        let mut q = queues.borrow_mut();
                        push_bounded(&mut q.pointer_buttons, (EventType::PointerUp, button, x, y));
                        push_bounded(
                            &mut q.extended_inputs,
                            forma_runtime::ExtendedEngineInput::PointerEvent {
                                event_type: EventType::PointerUp,
                                sample,
                                modifiers: mods,
                                source: forma_kernel::InputSource::Human,
                            },
                        );
                        drop(q);
                        push_input(&queues, EventType::PointerUp, x, y, 0.0);
                    }
                }
            })?;
            register(&mut listeners, canvas_target, "pointermove", {
                let queues = Rc::clone(&queues);
                move |event: web_sys::Event| {
                    if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                        let x = f64::from(pointer.offset_x());
                        let y = f64::from(pointer.offset_y());
                        let sample = crate::web::mapping::pointer_sample(
                            pointer.pointer_id().max(0) as u32,
                            crate::web::mapping::pointer_kind_from_dom(&pointer.pointer_type()),
                            None,
                            pointer.buttons(),
                            x,
                            y,
                            pointer.pressure(),
                            pointer.tilt_x() as f32,
                            pointer.tilt_y() as f32,
                            pointer.twist() as f32,
                        );
                        let mods = crate::web::mapping::modifiers(
                            pointer.shift_key(),
                            pointer.ctrl_key(),
                            pointer.alt_key(),
                            pointer.meta_key(),
                        );
                        push_bounded(
                            &mut queues.borrow_mut().extended_inputs,
                            forma_runtime::ExtendedEngineInput::PointerEvent {
                                event_type: EventType::PointerMove,
                                sample,
                                modifiers: mods,
                                source: forma_kernel::InputSource::Human,
                            },
                        );
                        push_input(&queues, EventType::PointerMove, x, y, 0.0);
                    }
                }
            })?;
            register(&mut listeners, canvas_target, "pointercancel", {
                let queues = Rc::clone(&queues);
                move |event: web_sys::Event| {
                    if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                        push_bounded(
                            &mut queues.borrow_mut().extended_inputs,
                            forma_runtime::ExtendedEngineInput::CancelPointer {
                                pointer_id: pointer.pointer_id().max(0) as u32,
                            },
                        );
                    }
                }
            })?;
            for touch_event_name in ["touchstart", "touchmove", "touchend"] {
                register(&mut listeners, canvas_target, touch_event_name, {
                    let queues = Rc::clone(&queues);
                    move |event: web_sys::Event| {
                        if let Some(touch_ev) = event.dyn_ref::<TouchEvent>() {
                            let list = touch_ev.touches();
                            let count = list.length().min(forma_kernel::MAX_TOUCH_POINTS as u32);
                            let mut pts = Vec::with_capacity(count as usize);
                            for idx in 0..count {
                                if let Some(t) = list.item(idx) {
                                    pts.push(TouchPoint {
                                        id: t.identifier() as u32,
                                        x: t.client_x() as f32,
                                        y: t.client_y() as f32,
                                        pressure: t.force(),
                                    });
                                }
                            }
                            let batch = crate::web::mapping::touch_batch(&pts);
                            let mut q = queues.borrow_mut();
                            push_bounded(&mut q.touches, batch);
                            push_bounded(
                                &mut q.extended_inputs,
                                forma_runtime::ExtendedEngineInput::Touch(batch),
                            );
                        }
                    }
                })?;
            }
            register(&mut listeners, canvas_target, "touchcancel", {
                let queues = Rc::clone(&queues);
                move |event: web_sys::Event| {
                    if let Some(touch_ev) = event.dyn_ref::<TouchEvent>() {
                        let list = touch_ev.changed_touches();
                        let mut q = queues.borrow_mut();
                        for idx in 0..list.length() {
                            if let Some(t) = list.item(idx) {
                                push_bounded(
                                    &mut q.extended_inputs,
                                    forma_runtime::ExtendedEngineInput::CancelPointer {
                                        pointer_id: t.identifier().max(0) as u32,
                                    },
                                );
                            }
                        }
                    }
                }
            })?;
            register(&mut listeners, canvas_target, "wheel", {
                let queues = Rc::clone(&queues);
                move |event: web_sys::Event| {
                    if let Some(wheel) = event.dyn_ref::<WheelEvent>() {
                        let x = f64::from(wheel.offset_x());
                        let y = f64::from(wheel.offset_y());
                        let delta = crate::web::mapping::scroll_delta(
                            wheel.delta_x(),
                            wheel.delta_y(),
                            forma_kernel::ScrollPhase::Update,
                        );
                        let mods = crate::web::mapping::modifiers(
                            wheel.shift_key(),
                            wheel.ctrl_key(),
                            wheel.alt_key(),
                            wheel.meta_key(),
                        );
                        push_bounded(
                            &mut queues.borrow_mut().extended_inputs,
                            forma_runtime::ExtendedEngineInput::Scroll {
                                at: forma_runtime::Point {
                                    x: x as f32,
                                    y: y as f32,
                                },
                                delta,
                                modifiers: mods,
                                source: forma_kernel::InputSource::Human,
                            },
                        );
                        push_input(&queues, EventType::Wheel, x, y, wheel.delta_y() as f32);
                    }
                }
            })?;

            // 键盘事件同时在画布与隐藏 IME <input> 上监听;IME <input> 由 input/composition
            // 事件提交文本,避免与 keydown 重复投递 TextInput。
            for (target, is_ime_input) in [(canvas_target, false), (ime_target, true)] {
                register(&mut listeners, target, "keydown", {
                    let queues = Rc::clone(&queues);
                    let composing = Rc::clone(&composing);
                    let last_modifiers = Rc::clone(&last_modifiers);
                    move |event: web_sys::Event| {
                        if composing.get() {
                            return;
                        }
                        if let Some(keyboard) = event.dyn_ref::<KeyboardEvent>() {
                            let mods = crate::web::mapping::key_modifiers(
                                keyboard.shift_key(),
                                keyboard.ctrl_key(),
                                keyboard.alt_key(),
                                keyboard.meta_key(),
                            );
                            last_modifiers.set(mods);
                            let key = keyboard.key();
                            let mapped = map_key(&key);
                            if matches!(mapped, Some(Key::Tab)) {
                                keyboard.prevent_default();
                            }
                            push_bounded(
                                &mut queues.borrow_mut().key_modifiers,
                                (EventType::KeyDown, mapped, mods),
                            );
                            push_bounded(
                                &mut queues.borrow_mut().extended_inputs,
                                forma_runtime::ExtendedEngineInput::Key {
                                    key: mapped,
                                    key_name: Some(key.clone()),
                                    modifiers: mods,
                                    pressed: true,
                                    source: forma_kernel::InputSource::Human,
                                },
                            );
                            push_key(&queues, EventType::KeyDown, mapped, keyboard.shift_key());
                            let modifiers =
                                keyboard.ctrl_key() || keyboard.alt_key() || keyboard.meta_key();
                            if !is_ime_input && key.chars().count() == 1 && key != " " && !modifiers
                            {
                                queues.borrow_mut().events.push(ShellEvent::TextInput {
                                    id: WINDOW_ID,
                                    text: key,
                                });
                            }
                        }
                    }
                })?;
                register(&mut listeners, target, "keyup", {
                    let queues = Rc::clone(&queues);
                    let last_modifiers = Rc::clone(&last_modifiers);
                    move |event: web_sys::Event| {
                        if let Some(keyboard) = event.dyn_ref::<KeyboardEvent>() {
                            let mods = crate::web::mapping::key_modifiers(
                                keyboard.shift_key(),
                                keyboard.ctrl_key(),
                                keyboard.alt_key(),
                                keyboard.meta_key(),
                            );
                            let mapped = map_key(&keyboard.key());
                            last_modifiers.set(mods);
                            push_bounded(
                                &mut queues.borrow_mut().key_modifiers,
                                (EventType::KeyUp, mapped, mods),
                            );
                            push_bounded(
                                &mut queues.borrow_mut().extended_inputs,
                                forma_runtime::ExtendedEngineInput::Key {
                                    key: mapped,
                                    key_name: Some(keyboard.key()),
                                    modifiers: mods,
                                    pressed: false,
                                    source: forma_kernel::InputSource::Human,
                                },
                            );
                            push_key(&queues, EventType::KeyUp, mapped, keyboard.shift_key());
                        }
                    }
                })?;
            }

            // 隐藏 <input> 上的 IME 组合监听(真实浏览器唯一可靠入口)。
            register(&mut listeners, ime_target, "compositionstart", {
                let queues = Rc::clone(&queues);
                let composing = Rc::clone(&composing);
                move |_event: web_sys::Event| {
                    composing.set(true);
                    queues
                        .borrow_mut()
                        .events
                        .push(ShellEvent::CompositionBegan { id: WINDOW_ID });
                }
            })?;
            register(&mut listeners, ime_target, "compositionupdate", {
                let queues = Rc::clone(&queues);
                move |event: web_sys::Event| {
                    if let Some(composition) = event.dyn_ref::<CompositionEvent>() {
                        queues
                            .borrow_mut()
                            .events
                            .push(ShellEvent::CompositionUpdated {
                                id: WINDOW_ID,
                                text: composition.data().unwrap_or_default(),
                            });
                    }
                }
            })?;
            register(&mut listeners, ime_target, "compositionend", {
                let queues = Rc::clone(&queues);
                let composing = Rc::clone(&composing);
                let ime_input = ime_input.clone();
                move |event: web_sys::Event| {
                    composing.set(false);
                    let text = event
                        .dyn_ref::<CompositionEvent>()
                        .and_then(|composition| composition.data())
                        .unwrap_or_default();
                    ime_input.set_value("");
                    queues
                        .borrow_mut()
                        .events
                        .push(ShellEvent::CompositionEnded {
                            id: WINDOW_ID,
                            text,
                        });
                }
            })?;
            register(&mut listeners, ime_target, "input", {
                let queues = Rc::clone(&queues);
                let composing = Rc::clone(&composing);
                let ime_input = ime_input.clone();
                move |event: web_sys::Event| {
                    if composing.get() {
                        return;
                    }
                    if let Some(input_ev) = event.dyn_ref::<InputEvent>()
                        && !input_ev.is_composing()
                        && let Some(data) = input_ev.data()
                        && !data.is_empty()
                    {
                        queues.borrow_mut().events.push(ShellEvent::TextInput {
                            id: WINDOW_ID,
                            text: data,
                        });
                        ime_input.set_value("");
                    }
                }
            })?;

            let window_target: &EventTarget = window.as_ref();
            register(&mut listeners, window_target, "resize", {
                let queues = Rc::clone(&queues);
                let canvas = canvas.clone();
                let width = Rc::clone(&width);
                let height = Rc::clone(&height);
                let scale = Rc::clone(&scale);
                let metrics = Rc::clone(&metrics);
                let watcher = Rc::clone(&resolution_watcher);
                move |_event: web_sys::Event| {
                    apply_surface_resize(
                        &canvas, &metrics, &watcher, &width, &height, &scale, &queues,
                    );
                }
            })?;
            resize_observer = attach_resize_observer(
                &window,
                &canvas,
                Rc::clone(&metrics),
                Rc::clone(&resolution_watcher),
                Rc::clone(&width),
                Rc::clone(&height),
                Rc::clone(&scale),
                Rc::clone(&queues),
            );
            attach_resolution_watcher(
                &window,
                initial_dpr,
                &resolution_watcher,
                Rc::clone(&metrics),
                Rc::clone(&scale),
                Rc::clone(&queues),
            );
            register(&mut listeners, window_target, "focus", {
                let queues = Rc::clone(&queues);
                let focused = Rc::clone(&focused);
                move |_event: web_sys::Event| {
                    focused.set(true);
                    queues.borrow_mut().events.push(ShellEvent::FocusChanged {
                        id: WINDOW_ID,
                        focused: true,
                    });
                }
            })?;
            register(&mut listeners, window_target, "blur", {
                let queues = Rc::clone(&queues);
                let focused = Rc::clone(&focused);
                move |_event: web_sys::Event| {
                    focused.set(false);
                    queues.borrow_mut().events.push(ShellEvent::FocusChanged {
                        id: WINDOW_ID,
                        focused: false,
                    });
                }
            })?;
            register(&mut listeners, window_target, "beforeunload", {
                let queues = Rc::clone(&queues);
                move |_event: web_sys::Event| {
                    queues
                        .borrow_mut()
                        .events
                        .push(ShellEvent::CloseRequested { id: WINDOW_ID });
                }
            })?;

            // 实时事件驱动 matchMedia 监听（无轮询空转，Drop 精确解绑）。
            let mut initial = MediaQuerySnapshot::default();
            for query in [
                MEDIA_QUERY_DARK,
                MEDIA_QUERY_REDUCED_MOTION,
                MEDIA_QUERY_HIGH_CONTRAST,
                MEDIA_QUERY_FORCED_COLORS,
            ] {
                if let Ok(Some(mql)) = window.match_media(query) {
                    let matched = mql.matches();
                    match query {
                        MEDIA_QUERY_DARK => initial.dark_scheme = matched,
                        MEDIA_QUERY_REDUCED_MOTION => initial.reduced_motion = matched,
                        MEDIA_QUERY_HIGH_CONTRAST => initial.high_contrast = matched,
                        MEDIA_QUERY_FORCED_COLORS => initial.forced_colors = matched,
                        _ => {}
                    }
                    let mql_target: &EventTarget = mql.as_ref();
                    let watcher = Rc::clone(&media_watcher);
                    let queues = Rc::clone(&queues);
                    register(&mut listeners, mql_target, "change", move |event| {
                        if let Some(ev) = event.dyn_ref::<MediaQueryListEvent>() {
                            let drained = {
                                let mut w = watcher.borrow_mut();
                                w.on_change(query, ev.matches());
                                w.take_events()
                            };
                            let mut q = queues.borrow_mut();
                            for item in drained {
                                push_bounded(&mut q.env_events, item);
                            }
                        }
                    })?;
                }
            }
            let initial_events = {
                let mut w = media_watcher.borrow_mut();
                w.init_snapshot(initial);
                w.take_events()
            };
            {
                let mut q = queues.borrow_mut();
                for item in initial_events {
                    push_bounded(&mut q.env_events, item);
                }
            }
            let canvas_target: &EventTarget = canvas.as_ref();
            {
                let st = Rc::clone(&clip_dnd);
                register(&mut listeners, canvas_target, "dragenter", move |event| {
                    if let Some(ev) = event.dyn_ref::<DragEvent>() {
                        ev.prevent_default();
                        let items = ev
                            .data_transfer()
                            .map(|dt| {
                                let arr = dt.types();
                                (0..arr.length())
                                    .filter_map(|i| arr.get(i).as_string())
                                    .collect()
                            })
                            .unwrap_or_default();
                        let _ = st.borrow_mut().on_drag_enter(
                            items,
                            ev.offset_x() as f32,
                            ev.offset_y() as f32,
                        );
                    }
                })?;
            }
            {
                let st = Rc::clone(&clip_dnd);
                register(&mut listeners, canvas_target, "dragover", move |event| {
                    if let Some(ev) = event.dyn_ref::<DragEvent>() {
                        ev.prevent_default();
                        let _ = st
                            .borrow_mut()
                            .on_drag_over(ev.offset_x() as f32, ev.offset_y() as f32);
                    }
                })?;
            }
            {
                let st = Rc::clone(&clip_dnd);
                register(&mut listeners, canvas_target, "dragleave", move |_event| {
                    st.borrow_mut().on_drag_leave();
                })?;
            }
            {
                let st = Rc::clone(&clip_dnd);
                register(&mut listeners, canvas_target, "drop", move |event| {
                    if let Some(ev) = event.dyn_ref::<DragEvent>() {
                        ev.prevent_default();
                        let (mut text, mut html, mut uri_list) = (None, None, None);
                        let mut file_names = Vec::new();
                        if let Some(dt) = ev.data_transfer() {
                            text = dt.get_data("text/plain").ok();
                            html = dt.get_data("text/html").ok();
                            uri_list = dt.get_data("text/uri-list").ok();
                            if let Some(files) = dt.files() {
                                for i in 0..files.length() {
                                    if let Some(f) = files.item(i) {
                                        file_names.push(f.name());
                                    }
                                }
                            }
                        }
                        let _ = st.borrow_mut().on_drag_drop(
                            text,
                            html,
                            uri_list.as_deref(),
                            &file_names,
                            ev.offset_x() as f32,
                            ev.offset_y() as f32,
                        );
                    }
                })?;
            }
            Ok(())
        })();
        if let Err(err) = attach_res {
            disconnect_resize_observer(&mut resize_observer);
            cleanup_resolution_watcher(&resolution_watcher);
            for (target, name, closure) in listeners.drain(..) {
                let _ = target
                    .remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
            }
            ime_input.remove();
            aria_container.remove();
            return Err(err);
        }

        Ok(Self {
            canvas,
            ime_input,
            aria_container,
            width,
            height,
            scale,
            focused,
            open,
            queues,
            last_modifiers,
            last_pointer_button,
            listeners,
            resize_observer,
            resolution_watcher,
            clip_dnd,
            last_clipboard_error,
            clipboard_catch: RefCell::new(None),
            last_ime_style_key: Cell::new(Some((-99990, 0, 10, 10))),
        })
    }

    /// 设置 Web 剪贴板授权开关。
    pub fn set_clipboard_authorized(&mut self, authorized: bool) {
        self.clip_dnd.borrow_mut().set_authorized(authorized);
    }

    /// 排空自上次调用以来的跨应用拖放事件。
    pub fn take_drag_drop_events(&mut self) -> Vec<DragDropEvent> {
        self.clip_dnd.borrow_mut().drain_drag_drop_events()
    }

    /// 读取最近缓存的剪贴板载荷（未授权恒返回 `None`）。
    #[must_use]
    pub fn read_clipboard_payload(&self) -> Option<ClipboardPayload> {
        self.clip_dnd.borrow().read_cached_payload()
    }

    /// 同步写入在 Web 端恒诚实返回 `CapabilityDenied`（须使用异步 [`Self::write_clipboard_payload_async`]）。
    ///
    /// # Errors
    /// 恒返回 [`FormaError::CapabilityDenied`]。
    pub fn write_clipboard_payload(&self, _payload: &ClipboardPayload) -> Result<(), FormaError> {
        Err(forma_runtime::capability_denied(
            "clipboard",
            "navigator.clipboard.write is async",
        ))
    }

    /// 异步写入 `navigator.clipboard.write` 并挂接 `.catch` 处理拒绝，避免未捕获 Promise 拒绝。
    ///
    /// # Errors
    /// 未授权、安全上下文缺失 `navigator.clipboard` 或载荷非法时返回 [`FormaError`]。
    pub fn write_clipboard_payload_async(
        &self,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        self.clip_dnd.borrow().prepare_write_payload(payload)?;
        let window = web_sys::window().ok_or_else(|| invalid("window"))?;
        let clip = window.navigator().clipboard();
        if clip.is_undefined() || clip.is_null() {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "navigator.clipboard unavailable",
            ));
        }
        let rec = js_sys::Object::new();
        let add_text = |mime: &str, data: &str| -> Result<(), FormaError> {
            let bag = BlobPropertyBag::new();
            bag.set_type(mime);
            let parts = js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(data));
            let blob = Blob::new_with_str_sequence_and_options(&parts, &bag)
                .map_err(|_| invalid("blob"))?;
            let _ = js_sys::Reflect::set(&rec, &mime.into(), &blob);
            Ok(())
        };
        if let Some(t) = payload.plain_text.as_deref() {
            add_text("text/plain", t)?;
        }
        if let Some(h) = payload.html.as_deref() {
            add_text("text/html", h)?;
        }
        if let Some(img) = payload.image_rgba.as_ref() {
            let png = crate::common::clipboard_codec::encode_png_rgba(img)?;
            let bag = BlobPropertyBag::new();
            bag.set_type("image/png");
            let u8a = js_sys::Uint8Array::from(png.as_slice());
            let parts = js_sys::Array::of1(&u8a);
            let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &bag)
                .map_err(|_| invalid("blob"))?;
            let _ = js_sys::Reflect::set(&rec, &"image/png".into(), &blob);
        }
        let item = ClipboardItem::new_with_record_from_str_to_blob_promise(&rec)
            .map_err(|_| invalid("ClipboardItem"))?;
        let items = js_sys::Array::of1(&item);
        let promise = clip.write(&items);
        let mut catch_slot = self.clipboard_catch.borrow_mut();
        let cb = catch_slot.get_or_insert_with(|| {
            let err_slot = Rc::clone(&self.last_clipboard_error);
            Closure::wrap(Box::new(move |err: wasm_bindgen::JsValue| {
                *err_slot.borrow_mut() =
                    Some(err.as_string().unwrap_or_else(|| "rejected".to_owned()));
            }) as Box<dyn FnMut(wasm_bindgen::JsValue)>)
        });
        let _ = promise.catch(cb);
        Ok(())
    }

    /// 排空由浏览器 `matchMedia` 实时 `change` 事件推送的环境偏好变更。
    pub fn take_environment_events(&mut self) -> Vec<WebEnvironmentEvent> {
        std::mem::take(&mut self.queues.borrow_mut().env_events)
    }

    /// 排空无损扩展引擎输入队列（多模态指针/取消/双轴滚动/修饰键，`SPEC-V4-04-R1`）。
    pub fn take_extended_inputs(&mut self) -> Vec<forma_runtime::ExtendedEngineInput> {
        std::mem::take(&mut self.queues.borrow_mut().extended_inputs)
    }

    /// 最近一次键盘事件修饰键位掩码。
    #[must_use]
    pub fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers.get()
    }

    /// 最近一次指针事件按键。
    #[must_use]
    pub fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button.get()
    }

    /// 排空逐事件保留的指针按键快照。
    pub fn take_pointer_button_events(&mut self) -> Vec<(EventType, PointerButton, f64, f64)> {
        std::mem::take(&mut self.queues.borrow_mut().pointer_buttons)
    }

    /// 排空逐事件保留的键盘修饰键快照。
    pub fn take_key_modifier_events(&mut self) -> Vec<(EventType, Option<Key>, KeyModifiers)> {
        std::mem::take(&mut self.queues.borrow_mut().key_modifiers)
    }

    /// 排空逐事件保留的有界多指触控批次队列。
    pub fn take_touch_batches(&mut self) -> Vec<TouchBatch> {
        std::mem::take(&mut self.queues.borrow_mut().touches)
    }

    /// 同步内核 [`AccessibilityTree`] 到隐藏 DOM/ARIA 镜像容器。
    ///
    /// # Errors
    /// DOM 操作失败时返回 [`FormaError::InvalidOperation`]。
    pub fn sync_aria_tree(
        &self,
        tree: &AccessibilityTree,
        focus: Option<NodeId>,
    ) -> Result<(), FormaError> {
        let window = web_sys::window().ok_or_else(|| invalid("window 不可用"))?;
        let document = window
            .document()
            .ok_or_else(|| invalid("document 不可用"))?;
        let nodes = build_aria_mirror(tree, focus);
        sync_aria_dom(&document, &self.aria_container, &nodes)
    }

    /// 主动聚焦隐藏 IME `<input>` 桥接元素。
    pub fn focus_ime(&self) {
        let _ = self.ime_input.focus();
    }

    /// Atomically drains every Web queue for one frame (`SPEC-V5-04-R3`, `IC-10`).
    pub fn drain_frame_events(&mut self) -> crate::web::WebEventBatch {
        let drag_drop = self.clip_dnd.borrow_mut().drain_drag_drop_events();
        self.queues.borrow_mut().drain_all(drag_drop)
    }

    /// 排空自上次调用以来的引擎输入。
    #[deprecated(
        note = "use drain_frame_events() so shell, matchMedia, extended, and drag-drop queues are never bypassed"
    )]
    pub fn take_inputs(&mut self) -> Vec<EngineInput> {
        std::mem::take(&mut self.queues.borrow_mut().inputs)
    }

    /// 排空自上次调用以来的壳事件(组合输入/尺寸/焦点/重绘)。
    pub fn take_events(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.queues.borrow_mut().events)
    }

    /// 队列中尚未消费的壳事件数。
    #[must_use]
    pub fn queued_event_count(&self) -> u32 {
        u32::try_from(self.queues.borrow().events.len()).unwrap_or(u32::MAX)
    }

    /// 画布元素(供宿主绑定 `CanvasTarget` 时复用)。
    #[must_use]
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// 隐藏 IME `<input>` 元素。
    #[must_use]
    pub fn ime_input(&self) -> &HtmlInputElement {
        &self.ime_input
    }

    /// Update the hidden `<input>` IME anchor position in viewport CSS pixels.
    pub fn update_ime_caret_rect(&self, rect: Option<forma_runtime::ImeCursorRect>) {
        self.update_ime_caret_rect_in_viewport(
            rect,
            self.width.get().max(1) as f32,
            self.height.get().max(1) as f32,
        );
    }

    /// Update the hidden `<input>` IME anchor position scaled from logical viewport coordinates
    /// to the canvas bounding client rect (uses `js_sys::Reflect` to avoid extra `web-sys` features).
    pub fn update_ime_caret_rect_in_viewport(
        &self,
        rect: Option<forma_runtime::ImeCursorRect>,
        logical_w: f32,
        logical_h: f32,
    ) {
        let (canvas_origin, canvas_css_size) = canvas_client_rect(&self.canvas).unwrap_or((
            (0.0, 0.0),
            (
                f64::from(self.width.get().max(1)),
                f64::from(self.height.get().max(1)),
            ),
        ));
        let (key, style) = crate::web::format_ime_input_style(
            canvas_origin,
            canvas_css_size,
            (logical_w, logical_h),
            rect,
        );
        if self.last_ime_style_key.get() != Some(key) {
            let _ = self.ime_input.set_attribute("style", &style);
            self.last_ime_style_key.set(Some(key));
        }
    }

    /// 窗口是否聚焦。
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.focused.get()
    }
}

impl crate::shell::OsShell for WebSurface {}

impl Surface for WebSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.open.get() {
            return Err(FormaError::CapabilityDenied {
                extension: "platform.web".to_owned(),
                reason: "WebSurface supports a single open window".to_owned(),
            });
        }
        self.open.set(true);
        self.width.set(spec.width.max(1));
        self.height.set(spec.height.max(1));
        self.scale
            .set(crate::web::sanitize_dpr(f64::from(spec.scale_factor)));
        self.queues
            .borrow_mut()
            .events
            .push(ShellEvent::Opened { id: WINDOW_ID });
        Ok(WINDOW_ID)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.queues.borrow_mut().events)
    }

    fn close(&mut self, _id: WindowId) -> Result<(), FormaError> {
        self.open.set(false);
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        if id != WINDOW_ID || !self.open.get() {
            return Err(invalid("窗口未打开"));
        }
        let window = web_sys::window().ok_or_else(|| invalid("window 不可用"))?;
        let document = window
            .document()
            .ok_or_else(|| invalid("document 不可用"))?;
        document.set_title(title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if id != WINDOW_ID || !self.open.get() {
            return Err(invalid("窗口未打开"));
        }
        self.queues
            .borrow_mut()
            .events
            .push(ShellEvent::RedrawRequested { id: WINDOW_ID });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        if id == WINDOW_ID && self.open.get() {
            Some(Size {
                width: self.width.get() as f32,
                height: self.height.get() as f32,
            })
        } else {
            None
        }
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        if id == WINDOW_ID && self.open.get() {
            Some(self.scale.get() as f32)
        } else {
            None
        }
    }

    fn is_open(&self, id: WindowId) -> bool {
        id == WINDOW_ID && self.open.get()
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::IME
            | PlatformCapabilities::ACCESSIBILITY
            | PlatformCapabilities::CURSOR
    }

    fn set_cursor(
        &mut self,
        id: WindowId,
        cursor: forma_kernel::CursorIcon,
    ) -> Result<(), FormaError> {
        if id != WINDOW_ID || !self.open.get() {
            return Err(invalid("窗口未打开"));
        }
        self.canvas
            .style()
            .set_property("cursor", crate::web::mapping::cursor_to_css(cursor))
            .map_err(|_| invalid("无法更新 CSS cursor 属性"))?;
        Ok(())
    }
}

/// 窗口设备像素比(事件回调内读取,失败退化为 1.0)。
fn window_scale() -> f64 {
    web_sys::window()
        .map(|window| window.device_pixel_ratio())
        .unwrap_or(1.0)
}

fn reflect_fn(target: &wasm_bindgen::JsValue, name: &str) -> Option<js_sys::Function> {
    js_sys::Reflect::get(target, &wasm_bindgen::JsValue::from_str(name))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()
}

fn apply_surface_resize(
    canvas: &HtmlCanvasElement,
    metrics: &Rc<RefCell<crate::web::WebSurfaceMetrics>>,
    watcher: &Rc<RefCell<ResolutionWatcherState>>,
    width: &Rc<Cell<u32>>,
    height: &Rc<Cell<u32>>,
    scale: &Rc<Cell<f64>>,
    queues: &Rc<RefCell<Queues>>,
) {
    let w = canvas.client_width().max(1) as u32;
    let h = canvas.client_height().max(1) as u32;
    let s = crate::web::sanitize_dpr(window_scale());
    let (ev, stale_query) = {
        let mut m = metrics.borrow_mut();
        let ev = m.on_resize(w, h, s);
        let stale = m.take_stale_resolution_query();
        (ev, stale)
    };
    if let Some(ev) = ev {
        width.set(w);
        height.set(h);
        scale.set(s);
        queues.borrow_mut().events.push(ev);
    }
    if let Some(next_query) = stale_query {
        rearm_resolution_watcher(watcher, &next_query);
    }
}

fn canvas_client_rect(canvas: &HtmlCanvasElement) -> Option<((f64, f64), (f64, f64))> {
    let func = reflect_fn(canvas.as_ref(), "getBoundingClientRect")?;
    let dom_rect = func.call0(canvas.as_ref()).ok()?;
    let read = |field: &str| {
        js_sys::Reflect::get(&dom_rect, &wasm_bindgen::JsValue::from_str(field))
            .ok()?
            .as_f64()
    };
    Some((
        (read("left")?, read("top")?),
        (read("width")?, read("height")?),
    ))
}

fn push_input(queues: &Rc<RefCell<Queues>>, event_type: EventType, x: f64, y: f64, delta: f32) {
    let input = crate::web::mapping::pointer(event_type, x, y);
    queues
        .borrow_mut()
        .inputs
        .push(EngineInput { delta, ..input });
}

fn push_key(queues: &Rc<RefCell<Queues>>, event_type: EventType, key: Option<Key>, shift: bool) {
    queues
        .borrow_mut()
        .inputs
        .push(crate::web::mapping::key(event_type, key, shift));
}

/// DOM `KeyboardEvent.key` → 内核键位(未知键返回 `None`)。
fn map_key(key: &str) -> Option<Key> {
    match key {
        "Tab" => Some(Key::Tab),
        "Enter" => Some(Key::Enter),
        " " => Some(Key::Space),
        "Escape" => Some(Key::Escape),
        "ArrowUp" => Some(Key::ArrowUp),
        "ArrowDown" => Some(Key::ArrowDown),
        "ArrowLeft" => Some(Key::ArrowLeft),
        "ArrowRight" => Some(Key::ArrowRight),
        "Backspace" => Some(Key::Backspace),
        "Delete" => Some(Key::Delete),
        "Home" => Some(Key::Home),
        "End" => Some(Key::End),
        _ => None,
    }
}

fn register(
    listeners: &mut Vec<ListenerEntry>,
    target: &EventTarget,
    name: &'static str,
    mut handler: impl FnMut(web_sys::Event) + 'static,
) -> Result<(), FormaError> {
    let callback: EventClosure = Closure::wrap(Box::new(move |event: web_sys::Event| {
        handler(event);
    }));
    target
        .add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())
        .map_err(|_| invalid("事件监听注册失败"))?;
    listeners.push((target.clone(), name, callback));
    Ok(())
}

fn attach_resize_observer(
    window: &web_sys::Window,
    canvas: &HtmlCanvasElement,
    metrics: Rc<RefCell<crate::web::WebSurfaceMetrics>>,
    watcher: Rc<RefCell<ResolutionWatcherState>>,
    width: Rc<Cell<u32>>,
    height: Rc<Cell<u32>>,
    scale: Rc<Cell<f64>>,
    queues: Rc<RefCell<Queues>>,
) -> Option<ResizeObserverHandle> {
    let ctor = reflect_fn(window.as_ref(), "ResizeObserver")?;
    let canvas_cb = canvas.clone();
    let cb: JsValueClosure = Closure::wrap(Box::new(move |_entries: wasm_bindgen::JsValue| {
        apply_surface_resize(
            &canvas_cb, &metrics, &watcher, &width, &height, &scale, &queues,
        );
    }));
    let args = js_sys::Array::of1(cb.as_ref());
    let observer = js_sys::Reflect::construct(&ctor, &args).ok()?;
    let observe_fn = reflect_fn(&observer, "observe")?;
    observe_fn.call1(&observer, canvas.as_ref()).ok()?;
    crate::web::track_closure_created();
    Some((observer, cb))
}

fn disconnect_resize_observer(slot: &mut Option<ResizeObserverHandle>) {
    if let Some((observer, cb)) = slot.take() {
        if let Some(func) = reflect_fn(&observer, "disconnect") {
            let _ = func.call0(&observer);
        }
        drop(cb);
        crate::web::track_closure_dropped();
    }
}

fn rearm_resolution_watcher(watcher: &Rc<RefCell<ResolutionWatcherState>>, next_query: &str) {
    if let Ok(mut st) = watcher.try_borrow_mut() {
        if let (Some(old_mql), Some(cb_fn)) = (st.mql.take(), st.callback_fn.as_ref()) {
            let old_target: &EventTarget = old_mql.as_ref();
            let _ = old_target.remove_event_listener_with_callback("change", cb_fn);
        }
        if let (Some(win), Some(cb_fn)) = (web_sys::window(), st.callback_fn.as_ref())
            && let Ok(Some(new_mql)) = win.match_media(next_query)
        {
            let new_target: &EventTarget = new_mql.as_ref();
            if new_target
                .add_event_listener_with_callback("change", cb_fn)
                .is_ok()
            {
                st.mql = Some(new_mql);
            }
        }
    }
}

fn attach_resolution_watcher(
    window: &web_sys::Window,
    initial_dpr: f64,
    watcher: &Rc<RefCell<ResolutionWatcherState>>,
    metrics: Rc<RefCell<crate::web::WebSurfaceMetrics>>,
    scale: Rc<Cell<f64>>,
    queues: Rc<RefCell<Queues>>,
) {
    let watcher_cb = Rc::clone(watcher);
    let cb: EventClosure = Closure::wrap(Box::new(move |_event: web_sys::Event| {
        let next_dpr = crate::web::sanitize_dpr(window_scale());
        let (update, stale_query) = {
            let mut m = metrics.borrow_mut();
            let update = m.on_dpr_change(next_dpr);
            let stale = if update.is_none() {
                m.take_stale_resolution_query()
            } else {
                None
            };
            (update, stale)
        };
        if let Some((ev, next_query)) = update {
            scale.set(next_dpr);
            queues.borrow_mut().events.push(ev);
            rearm_resolution_watcher(&watcher_cb, &next_query);
        } else if let Some(next_query) = stale_query {
            rearm_resolution_watcher(&watcher_cb, &next_query);
        }
    }));
    let cb_fn = cb.as_ref().unchecked_ref::<js_sys::Function>().clone();
    let initial_query = crate::web::format_resolution_media_query(initial_dpr);
    if let Ok(Some(mql)) = window.match_media(&initial_query) {
        let mql_target: &EventTarget = mql.as_ref();
        if mql_target
            .add_event_listener_with_callback("change", &cb_fn)
            .is_ok()
        {
            let mut st = watcher.borrow_mut();
            st.mql = Some(mql);
            st.callback_fn = Some(cb_fn);
            st.closure = Some(cb);
            crate::web::track_closure_created();
        }
    }
}

fn cleanup_resolution_watcher(watcher: &Rc<RefCell<ResolutionWatcherState>>) {
    let dropped = if let Ok(mut st) = watcher.try_borrow_mut() {
        if let (Some(mql), Some(cb_fn)) = (st.mql.take(), st.callback_fn.take()) {
            let target: &EventTarget = mql.as_ref();
            let _ = target.remove_event_listener_with_callback("change", &cb_fn);
        }
        st.closure.take()
    } else {
        None
    };
    if dropped.is_some() {
        crate::web::track_closure_dropped();
    }
    drop(dropped);
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}
