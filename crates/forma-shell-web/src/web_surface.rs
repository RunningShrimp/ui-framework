//! Web 平台表面(`Surface` 实现,壳层 M5):DOM 事件 → [`ShellEvent`] / [`EngineInput`]。
//!
//! 设计:`docs/design/PHASE-5-SHELL-M5-WEB-EVENT-BRIDGE.md`。
//! 规范锚点:core-engine §4.1 P0(输入源)、§5.2(平台边界 trait)、总纲 L213-216。
//!
//! 职责边界:
//! - 只管「浏览器事件 → 壳层/引擎事件」的翻译与排队,不渲染、不布局;
//!   像素提交由 [`crate::CanvasTarget`](仅 wasm32)负责。
//! - 单画布单窗口(M5 最小面);多窗口留给后续里程碑。
//! - 平台栈只在 `wasm32` 目标编译;宿主构建不引入本模块。
//!
//! 宿主接线(JS 侧 `requestAnimationFrame` 循环):
//! 1. `surface.take_inputs()` → `runtime.tick_with_inputs(id, &graph, &inputs)`;
//! 2. `runtime.present(id, &mut CanvasTarget::attach("canvas")?)` 提交帧;
//! 3. `surface.request_redraw(id)` 触发下一帧(或由 rAF 直接驱动)。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use forma_engine::EngineInput;
use forma_kernel::{EventType, FormaError, Key};
use forma_layout::Size;
use forma_shell::{ShellEvent, Surface, WindowId, WindowSpec};

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{CompositionEvent, HtmlCanvasElement, KeyboardEvent, PointerEvent, WheelEvent};

/// 本平台表面固定单窗口句柄。
const WINDOW_ID: WindowId = WindowId(1);

type EventClosure = Closure<dyn FnMut(web_sys::Event)>;

/// 共享事件队列(闭包写入,宿主经 `take_*` 排空)。
#[derive(Default)]
struct Queues {
    /// 壳层事件(尺寸/焦点/重绘/关闭)。
    events: Vec<ShellEvent>,
    /// 引擎输入(指针/键/滚轮;宿主每帧投递给 `tick_with_inputs`)。
    inputs: Vec<EngineInput>,
}

/// Web 表面状态。
pub struct WebSurface {
    /// 画布元素(尺寸来源与事件目标)。
    canvas: HtmlCanvasElement,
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
    /// 监听器保活(随表面释放)。
    _listeners: Vec<EventClosure>,
}

impl WebSurface {
    /// 附着到指定 id 的画布并注册事件监听。
    ///
    /// # Errors
    /// 画布不存在/上下文初始化失败/事件注册失败 → [`FormaError::InvalidOperation`]。
    pub fn attach(canvas_id: &str) -> Result<Self, FormaError> {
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

        let width = Rc::new(Cell::new(canvas.client_width().max(1) as u32));
        let height = Rc::new(Cell::new(canvas.client_height().max(1) as u32));
        let scale = Rc::new(Cell::new(sanitize_scale(window.device_pixel_ratio())));
        let focused = Rc::new(Cell::new(true));
        let open = Rc::new(Cell::new(true));
        let composing = Rc::new(Cell::new(false));
        let queues = Rc::new(RefCell::new(Queues::default()));

        let mut listeners: Vec<EventClosure> = Vec::new();
        let canvas_target: &web_sys::EventTarget = canvas.as_ref();
        register(&mut listeners, canvas_target, "pointerdown", {
            let queues = Rc::clone(&queues);
            move |event: web_sys::Event| {
                if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                    push_input(
                        &queues,
                        EventType::PointerDown,
                        f64::from(pointer.offset_x()),
                        f64::from(pointer.offset_y()),
                        0.0,
                    );
                }
            }
        })?;
        register(&mut listeners, canvas_target, "pointerup", {
            let queues = Rc::clone(&queues);
            move |event: web_sys::Event| {
                if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                    push_input(
                        &queues,
                        EventType::PointerUp,
                        f64::from(pointer.offset_x()),
                        f64::from(pointer.offset_y()),
                        0.0,
                    );
                }
            }
        })?;
        register(&mut listeners, canvas_target, "pointermove", {
            let queues = Rc::clone(&queues);
            move |event: web_sys::Event| {
                if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                    push_input(
                        &queues,
                        EventType::PointerMove,
                        f64::from(pointer.offset_x()),
                        f64::from(pointer.offset_y()),
                        0.0,
                    );
                }
            }
        })?;
        register(&mut listeners, canvas_target, "keydown", {
            let queues = Rc::clone(&queues);
            let composing = Rc::clone(&composing);
            move |event: web_sys::Event| {
                // 组合期间的按键属于输入法候选操作,不进入应用键位(文本 M8.4)。
                if composing.get() {
                    return;
                }
                if let Some(keyboard) = event.dyn_ref::<KeyboardEvent>() {
                    let key = keyboard.key();
                    let mapped = map_key(&key);
                    // Tab 默认会被浏览器用于移动焦点,画布内焦点遍历须阻止。
                    if matches!(mapped, Some(Key::Tab)) {
                        keyboard.prevent_default();
                    }
                    push_key(&queues, EventType::KeyDown, mapped, keyboard.shift_key());
                    // 可打印字符(文本 M8.6):单字符、无修饰键、非空格(空格走
                    // P0 Space 路径,避免输入框内重复插入)→ 作为壳事件交给编辑模型。
                    let modifiers =
                        keyboard.ctrl_key() || keyboard.alt_key() || keyboard.meta_key();
                    if key.chars().count() == 1 && key != " " && !modifiers {
                        queues.borrow_mut().events.push(ShellEvent::TextInput {
                            id: WINDOW_ID,
                            text: key,
                        });
                    }
                }
            }
        })?;
        register(&mut listeners, canvas_target, "keyup", {
            let queues = Rc::clone(&queues);
            move |event: web_sys::Event| {
                if let Some(keyboard) = event.dyn_ref::<KeyboardEvent>() {
                    push_key(
                        &queues,
                        EventType::KeyUp,
                        map_key(&keyboard.key()),
                        keyboard.shift_key(),
                    );
                }
            }
        })?;
        // 输入法组合(文本 M8.4):预编辑文本随事件携带,提交时整体入史。
        register(&mut listeners, canvas_target, "compositionstart", {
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
        register(&mut listeners, canvas_target, "compositionupdate", {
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
        register(&mut listeners, canvas_target, "compositionend", {
            let queues = Rc::clone(&queues);
            let composing = Rc::clone(&composing);
            move |event: web_sys::Event| {
                composing.set(false);
                let text = event
                    .dyn_ref::<CompositionEvent>()
                    .and_then(|composition| composition.data())
                    .unwrap_or_default();
                queues
                    .borrow_mut()
                    .events
                    .push(ShellEvent::CompositionEnded {
                        id: WINDOW_ID,
                        text,
                    });
            }
        })?;
        register(&mut listeners, canvas_target, "wheel", {
            let queues = Rc::clone(&queues);
            move |event: web_sys::Event| {
                if let Some(wheel) = event.dyn_ref::<WheelEvent>() {
                    push_input(
                        &queues,
                        EventType::Wheel,
                        f64::from(wheel.offset_x()),
                        f64::from(wheel.offset_y()),
                        wheel.delta_y() as f32,
                    );
                }
            }
        })?;

        let window_target: &web_sys::EventTarget = window.as_ref();
        register(&mut listeners, window_target, "resize", {
            let queues = Rc::clone(&queues);
            let canvas = canvas.clone();
            let width = Rc::clone(&width);
            let height = Rc::clone(&height);
            let scale = Rc::clone(&scale);
            move |_event: web_sys::Event| {
                let w = canvas.client_width().max(1) as u32;
                let h = canvas.client_height().max(1) as u32;
                let s = sanitize_scale(window_scale());
                width.set(w);
                height.set(h);
                scale.set(s);
                queues.borrow_mut().events.push(ShellEvent::Resized {
                    id: WINDOW_ID,
                    width: w,
                    height: h,
                    scale_factor: s as f32,
                });
            }
        })?;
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

        Ok(Self {
            canvas,
            width,
            height,
            scale,
            focused,
            open,
            queues,
            _listeners: listeners,
        })
    }

    /// 排空自上次调用以来的引擎输入(宿主每帧调用后交给 `tick_with_inputs`)。
    pub fn take_inputs(&mut self) -> Vec<EngineInput> {
        std::mem::take(&mut self.queues.borrow_mut().inputs)
    }

    /// 排空自上次调用以来的壳事件(组合输入/尺寸/焦点/重绘)。
    ///
    /// IME 组合与窗口级事件走的是这一条队列:宿主每帧必须逐条
    /// [`forma_shell::apply_event`](forma_shell::apply_event),只取
    /// [`Self::take_inputs`] 会丢掉组合输入。
    pub fn take_events(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.queues.borrow_mut().events)
    }

    /// 队列中尚未消费的壳事件数(E2E 探针:验证宿主确实 drain 了事件)。
    #[must_use]
    pub fn queued_event_count(&self) -> u32 {
        u32::try_from(self.queues.borrow().events.len()).unwrap_or(u32::MAX)
    }

    /// 画布元素(供宿主绑定 `CanvasTarget` 时复用)。
    #[must_use]
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// 窗口是否聚焦(焦点状态由 DOM focus/blur 事件维护)。
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.focused.get()
    }
}

impl Surface for WebSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.open.get() {
            return Err(invalid("窗口已打开"));
        }
        self.open.set(true);
        self.width.set(spec.width.max(1));
        self.height.set(spec.height.max(1));
        self.scale.set(sanitize_scale(f64::from(spec.scale_factor)));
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
        // 契约:关闭幂等(已关闭仍 Ok)。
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
}

/// 窗口设备像素比(事件回调内读取,失败退化为 1.0)。
fn window_scale() -> f64 {
    web_sys::window()
        .map(|window| window.device_pixel_ratio())
        .unwrap_or(1.0)
}

/// 设备像素比钳制到 `[1, 4]`(与 `layout::backing_size` 一致,防零/NaN)。
fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(1.0, 4.0)
    } else {
        1.0
    }
}

fn push_input(queues: &Rc<RefCell<Queues>>, event_type: EventType, x: f64, y: f64, delta: f32) {
    let input = crate::mapping::pointer(event_type, x, y);
    queues
        .borrow_mut()
        .inputs
        .push(EngineInput { delta, ..input });
}

fn push_key(queues: &Rc<RefCell<Queues>>, event_type: EventType, key: Option<Key>, shift: bool) {
    queues
        .borrow_mut()
        .inputs
        .push(crate::mapping::key(event_type, key, shift));
}

/// DOM `KeyboardEvent.key` → 内核键位(M6 焦点遍历/激活的最小集合)。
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
        _ => None,
    }
}

fn register(
    listeners: &mut Vec<EventClosure>,
    target: &web_sys::EventTarget,
    name: &str,
    mut handler: impl FnMut(web_sys::Event) + 'static,
) -> Result<(), FormaError> {
    let callback: EventClosure = Closure::wrap(Box::new(move |event: web_sys::Event| {
        handler(event);
    }));
    target
        .add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())
        .map_err(|_| invalid("事件监听注册失败"))?;
    listeners.push(callback);
    Ok(())
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}
