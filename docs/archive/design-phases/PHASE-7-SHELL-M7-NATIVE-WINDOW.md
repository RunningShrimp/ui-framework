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

## 6. M7.2 实现补充（macOS,Cocoa）

- 依赖:`objc2 0.6` + `objc2-foundation 0.3` + `objc2-app-kit 0.3`(特性:NSApplication/NSWindow/NSView/NSImageView/NSImage/NSEvent/NSResponder/NSGraphics/NSRunningApplication/NSCell/NSMenu/NSMenuItem/NSControl/objc2-core-foundation)。`unsafe` 只出现在 `ffi.rs`;其余模块安全。
- 事件泵:`NSApplication::nextEventMatchingMask_untilDate(...)`(默认 run loop 模式)→ `ffi::event_*` 取类型/坐标/滚轮增量/键位 → `NativeEvent`;`detect_window_changes` 对比上一帧窗口集合产出 Resized/CloseRequested。
- 呈现:`PresentTarget::present` 把 RGBA 帧 `encode_png` → `NSData` → `NSImage` → `NSImageView::setImage`(ScaleNone + `frame=contentRect`)→ `display`;仅主线程,无 Metal 依赖。
- 退出:窗口关闭 → `CloseRequested` → ShellRuntime 移除窗口 → `pump().exited` → 宿主循环退出;示例另有 30s 上限。
- 验证:示例 `cargo run -p forma-shell-native-macos --example window` 正常运行(30s 自动退出,或无崩溃);`FORMA_SNAPSHOT=1` 首帧落盘 `target/native-window-frame.png`(480x320,中文标题/ASCII 说明/按钮均正确)。
- 已知限制:
  - 系统 `screencapture` 需「屏幕录制」权限,CI/无头环境改用 snapshot hook 取帧;
  - ICU4X 缺 CJK 分词数据(`No segmentation model for complex script: Chinese/Japanese`),中英混排的长短句折行不稳定 → M3 适配器已对定宽测量加 0.5px 余量(`constrained_measure_pads_width_so_last_glyph_does_not_wrap`),demo 文案暂用 ASCII 规避;根治(嵌 CJK 分词模型/自定义断行)列后续文本里程碑;
  - 仅 macOS;Win32(C++/COM)/Android(JNI)/GNOME/Windows/Mobile 由 M7.3+ 按同一 `NativeEvent` 契约补齐。

## 6b. M7.2b 补充：Shift 组合与焦点可见性（2026-12-10）

- **Shift 传播**：`NativeEvent::KeyPressed/KeyReleased` 增 `shift: bool`；macOS 后端从
  `NSEvent.modifierFlags` 读 `NSEventModifierFlags::Shift`（`ffi::event_shift`），
  `input_event` 原样带入 `EngineInput.shift` → `EngineInput` 已在 M6 支持
  `Tab`/`Shift+Tab` 焦点遍历。
- **焦点可见性**：`forma-engine` 的 `collect_scene` 已为焦点节点绘制 2px 聚焦环
  （`focus_ring_color`）；原生示例在语义登记后合成一次 `Tab`，快照
  `target/native-window-frame.png` 可见按钮四周墨色聚焦环（更正留痕：墨色环是 E-M8
  之前的产物；原生示例经 DSL `mount` 挂载，自 E-M8 起挂载时注入基线令牌集，焦点环
  按 EI-04 取色，强调色按钮上为 `on_accent` 即白色，见
  `PHASE-2-ENGINE-M8-ENV-TOKEN-RESOLUTION.md` §2.3），证明
  「原生键事件 → 焦点遍历 → 聚焦环绘制」全链路成立。
- **语义登记**：`mount` 不自动登记无障碍语义；宿主（示例/演示）必须在 attach 前
  逐条 `engine.ax.register(node, role, name)`，否则 Tab 无可遍历节点。
- **验证**：macOS 316 测试 + podman Linux 316 全绿；wasm32 目标构建绿；
  已知限制不变（ICU4X 缺 CJK 分词、screencapture 无屏幕录制权限）。

## 6c. M7.2c 补充：窗口尺寸变化贯通（2026-12-10）

- **后端契约**：`RenderBackend`（kernel `extension.rs`）新增默认钩子
  `on_resize(&mut self, width: u16, height: u16)`；有状态后端（CPU 光栅画布）
  在此重建像素缓冲。`forma-render::CpuBackend` 覆写为 `self.resize(w, h)`。
- **事件编排**：`ShellRuntime` 在 `attach`（视口初始化）与 pump 收到
  `ShellEvent::Resized` 时调用 `engine.backend.on_resize(w as u16, h as u16)`，
  保证「帧尺寸 == 窗口尺寸」，否则 `present` 会按 §5.2 尺寸契约拒绝。
- **Cocoa 跟随**：`ffi::fit_view_to_content` 在每次 `show_png` 前把 NSImageView
  的 frame 设为窗口 contentView 的 bounds；窗口拖拽 resize 后 `detect_window_changes`
  推送 `Resized`，下一帧即按新尺寸重绘并铺满。
- **验证**：`forma-shell` 新增 `resize_notifies_backend_with_new_pixel_size`
  （注入尺寸事件后断言后端收到 `(640, 480)` 且视口已更新），22 测试全绿；
  Cocoa 帧跟随为编译期验证，真实拖拽需手动确认（screencapture 权限限制同前）。
