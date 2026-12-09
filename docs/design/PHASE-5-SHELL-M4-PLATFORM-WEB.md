# Phase 5 · 壳层 M4 — Web 平台后端(Canvas2D)

> 前置:壳层 M1 窗口(`f300dd4`)、M2 事件泵(`3bcd73e`)、M3 呈现管线(`0633efb`)。
> 规范锚点:core-engine §4.1 P6 提交、§5.2 着色回读;总纲 L213-216(平台壳层)。
> 本里程碑把 `PresentTarget` 从「契约 + 内存实现」推进到**真实平台实现**,并保持宿主构建零平台依赖。

## 1. 范围

- 新增 `crates/forma-shell-web`(L1 平台适配):
  - `CanvasTarget`:`PresentTarget` 的 Web 实现——RGBA8 帧 → `ImageData` → `putImageData`;
  - `backing_size(logical_w, logical_h, dpr)`:纯函数,逻辑尺寸 → 设备像素后备尺寸。
- 平台栈(wasm-bindgen/web-sys/js-sys)只在 `target_arch = "wasm32"` 编译(依赖按目标声明),
  宿主 workspace 构建/测试不引入。
- 本里程碑**不含**浏览器事件监听与 wasm 产物打包(见 §5 后续)。

## 2. 契约与边界

```rust
impl PresentTarget for CanvasTarget {
    fn size(&self) -> (u16, u16);            // 画布后备尺寸(设备像素)
    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError>;
}
```

- 尺寸必须一致:不一致返回 `CapabilityDenied`(库层不缩放;缩放属自适应/DLP 层)。
- `rgba` 长度须为 `width*height*4`,否则 `InvalidOperation`(ImageData 构造失败)。
- 无 `unsafe`:所有平台调用经 wasm-bindgen/web-sys 的安全封装;crate 级 `deny(unsafe_code)`。
- 画布后备尺寸由宿主用 `backing_size` 设置,再 `tick`/`present`——避免浏览器 DPR 缩放导致的模糊。

## 3. 宿主接线(浏览器)

```html
<canvas id="view" width="960" height="640"></canvas>
```

```js
// 由 wasm-bindgen 生成的胶水加载模块后:
const target = FormaShellWeb.new_canvas_target("view");   // id 绑定
runtime.present(1, target);                                 // 提交最近一帧
requestAnimationFrame(loop);
```

> 说明:本 crate 只导出 `CanvasTarget::attach`(Rust 侧);wasm-bindgen 导出函数与
> `requestAnimationFrame` 循环属宿主胶水,放示例工程,不进库。

## 4. 测试与门禁

- 宿主可测的纯逻辑:`backing_size`
  - `backing_size(480,320,2.0) == (960,640)`
  - dpr 钳制 [1,4];零/负尺寸 → 1×1。
- 平台代码门禁:`cargo build -p forma-shell-web --target wasm32-unknown-unknown`
  (先 `rustup target add wasm32-unknown-unknown`)。
- 其余四门禁照旧。

## 5. 后续(M5 候选)

1. **浏览器事件桥**:`Surface` 的 Web 实现(pointer/key/wheel/resize → `ShellEvent`),
   JS 侧监听 → Rust 队列,配 `ShellRuntime::pump`。
2. **wasm 打包**:`wasm-bindgen-cli` 生成 `forma_shell_web.js` + `.wasm`,Vite 静态页跑真树;
   CI 只做构建产物存在性校验(无浏览器运行环境)。
3. macOS Cocoa 后端:独立 crate,AppKit 绑定走 ADR(平台 FFI 边界显式 allow),无头 CI 仅编译。

## 6. 不做

- 事件线程模型与渲染循环所有权(宿主决定)。
- WebGPU/WebGL 上屏(vello_cpu 软光栅已足够首版)。
- 平台 crate 进入 kernel/layout 依赖面(红线:仅 L1,单向依赖)。
