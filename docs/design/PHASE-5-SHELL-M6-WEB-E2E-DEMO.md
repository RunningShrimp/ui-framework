# Phase 5 · 壳层 M6:Web 端到端 demo(wasm32)

状态:已实现(2026-12-10)。提交对应 `crates/forma-shell-web-demo`。

## 1. 目标

把已实现的各层**串成一条真实浏览器里的端到端链路**并通过人工点击验证:

```
真实 pointer 事件(浏览器)
  → WebSurface(offset 归一 → EngineInput)
  → tick():P0 输入派发 → P1 反应式 flush → P3 布局 → P4/P6 CPU 光栅 → P7 语义同步
  → CanvasTarget(putImageData 呈现)
  → 视图重建(信号驱动 Forma-Rust DSL)
```

## 2. 结构

| 文件 | 职责 |
| --- | --- |
| `src/lib.rs` | 仅 wasm32 导出 `start()` / `tick()`;视口常量 |
| `src/web.rs` | 绑定画布、构建 demo 视图、输入监听、`tick()` 一帧 |
| `index.html` | 页面:画布 + rAF 驱动 + hidden 兜底 + 启动 |
| `README.md` | 构建/运行说明 |

- demo **直接持有 `FrameEngine`**(不经 `ShellRuntime`):运行时把引擎封装在私有字段,
  而本 demo 需要在信号变化后对同一引擎 `update` 重建子树;平台边界仍走
  `WebSurface` + `CanvasTarget` 两个真实后端。
- `tick()` 由宿主页面每帧调用,wasm 内部**不**自排 rAF——帧驱动权留给宿主,
  便于嵌入任意浏览器框架。

## 3. 关键发现(写入教训)

1. **`#[wasm_bindgen(start)]` 缺失**:`wasm.__wbindgen_start` 变成空桩,`init()` 正常
   resolve,页面"启动成功"却什么都不画。冒烟测试无法发现;端到端必须在真实浏览器里跑。
2. **隐藏标签页会暂停 rAF**:`document.hidden === true` 时浏览器暂停
   `requestAnimationFrame`(页面 JS 侧同样),但 `setInterval` 仍执行。
   demo 页面因此用 `document.hidden` 时 `setInterval(200ms)` 兜底。
3. **验证要看真实的 `getImageData` 采样**:整画布非零像素 12770、按钮像素
   `[59,130,246,255]` 证明渲染正确;"看起来空"是透明 padding + 白底背景的错觉。
4. **`slot.borrow_mut().take()` 陷阱**:把 `Closure` 从槽位移出交给回调再重排,
   第二次排程时槽已空 → 循环静默死亡。帧驱动交给宿主可绕开此类生命周期问题。

## 4. 端到端验收(人工)

- 页面加载:标题/说明/计数/按钮按 DSL 视图渲染;画布 `putImageData` 呈现。
- 真实鼠标点击按钮:计数 0 → 1 → …(CDP trusted pointerdown/pointerup,offset (80,140))。
- 信号自增触发 `update` 重建子树,布局/光栅/呈现逐帧闭环。

## 5. 已知限制与后续

- **CJK 字形**:内嵌 Noto Sans 子集不含 CJK,wasm 端无系统字体回退 → 演示文案用英文。
  中文支持需要字库嵌入或运行时字体加载(文本引擎 M2 方向)。
- 滚动/焦点等交互在 Web 端的完整覆盖待后续里程碑;当前 demo 只验证 pointer 点击闭环。
