# Phase 7 · 壳层 M7 原生窗口（详细设计）

依据：`docs/adr/ADR-008-native-window-backend-and-unsafe-boundary.md`、总纲 L85/L213-216、core-engine §5.2。
范围：M7.1 安全层（本轮交付）；M7.2 Cocoa 后端与 M7.3 真窗口验证为后续。

## 1. 分层与 unsafe 边界

| 层 | crate | 内容 | unsafe |
| --- | --- | --- | --- |
| L1 安全层 | `forma-shell-native` | 事件翻译、帧调度、脚本化事件源 | 禁 |
| L1 平台后端 | `forma-shell-native-macos` | NSApplication/CAMetalLayer、RGBA blit | 仅 `ffi` 模块 |

平台后端 crate 依赖 `forma-shell-native`，`forma-shell-native` **不**依赖任何平台 crate；workspace lints 保持 `unsafe_code = deny`，后端 crate 以 ADR-008 声明的 `#![allow(unsafe_code)]`（仅 ffi 文件级）破例。

## 2. 事件模型（`translate`）

`NativeEvent` 是平台后端的统一输出（12 变体：Open/Resize/Scale/Focus/Redraw/Close/PointerPressed/Released/Moved/Wheel/KeyPressed/Released）。翻译为两条通道：

- `shell_event()` → `ShellEvent`：Resized/ScaleChanged/FocusChanged/RedrawRequested/CloseRequested；
- `input_event()` → `EngineInput`：PointerDown/Up/Move、Wheel（delta=dy）、KeyDown/Up（`Key` 映射 Tab/Enter/Space/Escape/方向键，source=Human）。

`Open` 由 `window_spec()` 产出 `WindowSpec`，句柄由壳层分配；鼠标坐标即布局单位（§5.2 逻辑 px）。

## 3. 帧调度（`scheduler`）

`FrameScheduler::frame(runtime, graph)` = 排空壳层事件 + 由 `RedrawRequested` 驱动窗口 tick（`ShellRuntime::pump`），返回 `FrameReport{frame,events,redraws,exited}`。宿主循环形状：

```
platform event → NativeEvent → shell_event/input_event → (队列 | tick_with_inputs)
每帧: FrameScheduler::frame → 有脏的窗口 present
```

## 4. 脚本化事件源（`fake`）

`ScriptStep::{Native,Inputs,Frame}` + `FakeEventLoop::run` 在 `HeadlessShell` 上驱动与真实宿主相同的「事件 → 帧」路径，CI 可回归点击/尺寸/关闭链路；`EventInject` trait 为测试注入口（`HeadlessShell` 实现）。

## 5. 验收

- 7 个单元测试：翻译 4（Resize/指针/滚轮与 Tab/Open）、脚本 3（开帧关退出、按钮点击监听一次、Resize→引擎视口）；
- 四门禁 + podman Linux + wasm32 构建不回归；
- 真窗口验证（M7.3）记录人工步骤与结果。

## 6. 范围外（后续）

- 弹窗/输入法/菜单（core-engine §2.4 与 §5.2 其余方法）；
- Metal 绘制（M7 只做 CPU 帧 → 位图 blit）；
- 事件节拍与 vsync 策略。
