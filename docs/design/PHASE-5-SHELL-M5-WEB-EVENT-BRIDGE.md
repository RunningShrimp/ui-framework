# PHASE-5-SHELL-M5 · Web 事件桥(浏览器输入 → 引擎)

> 规范锚点:core-engine §4.1(P0 输入 → P6 提交,宿主驱动)、§5.2(平台边界
> `Surface`/`PresentTarget`)、EI-07(输入来源 HITL 分流)、总纲 L213-216(平台栈)。
> 前置:M1 窗口生命周期、M2 事件泵运行时、M3 呈现管线、M4 CanvasTarget。

## 1. 目标与边界

M4 交付了「帧 → 画布」;M5 交付「DOM 事件 → 壳层事件/引擎输入」,让浏览器里的
真实点击、滚轮、键盘、缩放与窗口尺寸变化进入同一条 P0→P7 流水线。

- **在范围**:`WebSurface` 实现 `Surface`(单画布单窗口);指针/键/滚轮 → `EngineInput`;
  窗口 resize/focus/blur/beforeunload → `ShellEvent`;宿主可用的输入排空接口;
  `ShellRuntime::tick_with_inputs`(带输入的帧驱动)。
- **不在范围**:多窗口、IME 组合文本、wasm-bindgen 打包产物(trunk/wasm-pack)、
  macOS Cocoa 后端。引擎与内核零改动。

## 2. 事件映射

| DOM 事件(目标) | 产出 | 说明 |
| --- | --- | --- |
| `pointerdown` / `pointerup` / `pointermove`(canvas) | `EngineInput{P0 指针类, source=Human, at=offset}` | 坐标取 `offsetX/offsetY`(CSS px,与布局单位一致) |
| `wheel`(canvas) | `EngineInput{Wheel, at, delta=deltaY}` | 符号沿用 DOM:正=向下;P0 内 `scroll_wheel` 消费(ADR-007) |
| `keydown` / `keyup`(canvas) | `EngineInput{KeyDown/KeyUp, at=(0,0)}` | 焦点路由在 P0,键盘类事件落焦点或根 |
| `resize`(window) | `ShellEvent::Resized{width,height,scale}` | 尺寸取 `canvas.clientWidth/Height`;scale 取 `devicePixelRatio`(钳制 [1,4]) |
| `focus` / `blur`(window) | `ShellEvent::FocusChanged` | 维护 `is_focused()` |
| `beforeunload`(window) | `ShellEvent::CloseRequested` | 宿主在下一帧末退出事件泵(M2 语义) |
| —(`request_redraw`) | `ShellEvent::RedrawRequested` | 由宿主 rAF 循环或 M2 `pump` 消费 |

指针/键/滚轮进**输入队列**(`take_inputs()`),壳层事件进**事件队列**(`poll()`),
两队列互不混用:前者服务 `tick_with_inputs`,后者服务窗口生命周期。

## 3. 平台无关映射层

`mapping.rs` 把「事件字段 → `EngineInput`」抽成宿主可编译的纯函数:

```rust
pointer(EventType::PointerDown, x, y) -> EngineInput   // source=Human, delta=0
wheel(x, y, delta_y)                 -> EngineInput   // EventType::Wheel
key(EventType::KeyDown)              -> EngineInput   // at=(0,0)
```

why:平台后端只做字段解包,映射规则可单测、可跨平台复用(后续 Cocoa/Win32 后端)。

## 4. WebSurface 结构

```rust
pub struct WebSurface {
    canvas: HtmlCanvasElement,
    width/height: Rc<Cell<u32>>,   // 逻辑 px(clientWidth/Height)
    scale:  Rc<Cell<f64>>,         // devicePixelRatio,钳制 [1,4]
    focused: Rc<Cell<bool>>,
    open:   Rc<Cell<bool>>,
    queues: Rc<RefCell<Queues>>,   // events + inputs,闭包写入宿主排空
    _listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>, // 保活至表面释放
}
```

- `attach(canvas_id)`:取 `window`/`document`/`canvas`,注册 11 个监听器;失败统一
  `FormaError::InvalidOperation`。监听器闭包捕获 `Rc` 副本,事件发生时**立即入队**
  (不回调宿主管线,避免借用冲突)。
- `open(spec)`:置 open、取 spec 尺寸/缩放、推 `Opened`(与 `HeadlessShell` 语义一致)。
- `poll()/take_inputs()`:`mem::take` 排空;`close` 幂等;`request_redraw` 关闭态报错;
  `size/scale_factor/is_open` 关闭态返回 `None/false`。
- 监听器类型统一为 `Closure<dyn FnMut(web_sys::Event)>`,回调内 `dyn_ref` 到具体事件类型;
  监听器存于 `_listeners`,随表面 Drop 释放(不 `forget`,避免泄漏)。

## 5. 宿主接线(rAF 循环)

```rust
let mut surface = WebSurface::attach("canvas")?;
let id = surface.open(&WindowSpec::new("demo", 480, 320))?;
runtime.attach(id, engine, root)?;
let graph = ReactiveGraph::new();

// requestAnimationFrame 回调内:
let inputs = surface.take_inputs();
let _report = runtime.tick_with_inputs(id, &graph, &inputs)?;
runtime.present(id, &mut CanvasTarget::attach("canvas")?)?;
surface.request_redraw(id)?;
```

`pump` 与 `tick_with_inputs` 的分工:`pump` 只处理窗口生命周期事件(尺寸/关闭)并按
`RedrawRequested` 驱动无输入帧;`tick_with_inputs` 处理真实输入帧。两者可并存——
M2 的编排逻辑不变,输入能力是新增旁路。

## 6. 测试与门禁

- 宿主可编译:`mapping` 3 测试(坐标/来源/delta)+ `runtime.tick_with_inputs` 2 测试
  (目标派发恰一次、未知窗口报错)。
- 平台代码:wasm32 编译门禁(`cargo build -p forma-shell-web --target wasm32-unknown-unknown`);
  浏览器集成测试留 to-do(M5 不做 wasm-bindgen-test 运行器)。
- 四门禁 + podman Linux 不接受回退;workspace 测试数 288(283+5)。

## 7. 后续

- M6 候选:多窗口/多画布、IME 组合事件(`compositionstart/update/end`)、
  `OffscreenCanvas`/Worker 渲染、wasm-bindgen 打包与静态资源。
- macOS Cocoa 后端复用 `mapping`(NSView 坐标翻转注意:AppKit 原点在左下)。
