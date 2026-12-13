# ADR-008：原生窗口后端接入策略与 `unsafe` 边界

- **状态**：已采纳（Accepted）
- **日期**：2026-12-10
- **关联文档**：
  - [FormaUI 架构总纲 L1 壳层（L85）与 crate 蓝图（L213-216）](../architecture/FORMAUI-ARCHITECTURE-MASTER.md)
  - [core-engine §5.2 `OsShellBridge`](../architecture/core-engine-and-ergonomic-api.md)
  - [ADR-006（forma-ax L1 MCP 工具面）](./ADR-006-forma-ax-l1-mcp-tool-surface.md)
  - [PHASE-5-SHELL-M1…M6（壳层抽象、呈现、Web 后端、事件桥）](../design/PHASE-5-SHELL-M1-WINDOW-LIFECYCLE.md)

---

## 1. 背景与决策驱动

1. 蓝图 L213-216 要求 `forma-shell` 承担 **macOS / Win / Linux / Web** 桌面桥接，移动端各平台另有 crate；当前已落地的是**平台无关抽象**（`Surface`/`PresentTarget`/`ShellRuntime`）与 **Web 后端**（`forma-shell-web`），原生窗口尚未接入。
2. 原生窗口必须触碰 OS API（AppKit/Cocoa、Win32、X11/Wayland），而 workspace 红线是 `unsafe_code = deny`、`unsafe_code` 零容忍；现状无法在不破坏红线的前提下接入任何原生后端。
3. CI 现实：podman Linux 容器与无显示环境无法创建真实窗口，"跨平台验证"只能落在**编译门禁 + 安全层行为测试**；真实窗口属于**本机人工验证**（macOS 开发机可验）。
4. 若把窗口接入散落在 `forma-shell` 内，会让 L1 抽象层同时承担平台 FFI，破坏"平台栈不进宿主构建、抽象层零 unsafe"的边界。

## 2. 架构决策

1. **新增平台无关的安全层 `crates/forma-shell-native`（L1，零 unsafe、零外部依赖）**：
   - `NativeEventLoop` trait：`run(&mut self, runtime: &mut ShellRuntime<S>, scheduler: &mut FrameScheduler)`；
   - `FrameScheduler`：vsync/固定 60/120Hz 节拍抽象（确定性 tick、`VirtualClock` 可测）；
   - `NativeTranslator`：OS 事件（键码/指针/尺寸/焦点/IME 组合）→ `ShellEvent` + `EngineInput` 的**纯函数映射**，全部可单测；
   - `FakeEventLoop`：无窗口环境按脚本灌事件，驱动 `ShellRuntime` 完成 P0→P7，作为 CI 门禁载体。
2. **平台后端按 `crates/forma-shell-<platform>` 拆分**（蓝图既有命名）：
   - `forma-shell-cocoa`（macOS，优先）、`forma-shell-win32`、`forma-shell-linux`（X11 先行，Wayland 后补）；
   - 仅在这些 crate 的 `ffi.rs` 模块内允许 `unsafe`：**红线修订**为"全 workspace `unsafe_code = deny`，唯一例外是平台壳层 crate 的 FFI 边界模块；该模块必须集中封装（每个 `unsafe` 附 OS 契约注释），且 kernel/layout/text/render/design/engine/ax 永不允许 unsafe"；
   - 平台 crate 的公开 API 是安全函数，`unsafe` 不泄漏到类型签名。
3. **平台后端仅提供"事件泵 + 呈现"两件事**，其余复用 L1 抽象：
   - 呈现：CPU 帧（`PixelBuffer`）→ 平台原生位图/图层（Cocoa `CGImage`+`CALayer.contents`，Win32 `StretchDIBits`，X11 `XPutImage`）；
   - 事件：`NSEvent`/`WM_*`/`XI2` → `NativeTranslator` → `ShellRuntime::pump` → `engine.tick`；
   - 窗口生命周期：`Open/Close/Resized/ScaleChanged/FocusChanged` 直接映射既有 `ShellEvent`。
4. **目标编译门禁**：平台 crate 用 `#[cfg(target_os = "...")]` 隔离实现，非目标平台编译为空 crate；macOS 侧门禁为 `cargo build -p forma-shell-cocoa`，CI 容器不构建平台 crate。Windows/Linux 后端在各自目标机或用交叉 `cargo check` 验证（里程碑后移）。
5. **首批范围（M7.1–M7.2）**：Cocoa 后端 —— 一个可交互窗口：标题、尺寸、DPI 缩放、指针/滚轮/键盘事件、CPU 帧呈现；不做 Metal、不做 IME 组合输入、不做原生菜单（M7.3+）。

## 3. 后果

- AGENTS.md 红线 3 增加唯一例外条款并指向本 ADR；新增外部依赖（`objc2`/`objc2-app-kit` 等）在实现 `forma-shell-cocoa` 时登记。
- `forma-shell` 保持零 unsafe、零平台依赖；平台 crate 依赖 `forma-shell` + `forma-shell-native` + `forma-engine`，禁止被 L2/L6 反向依赖（仅组合根/示例使用）。
- CI 新增：`cargo test -p forma-shell-native`（翻译器/调度器全绿）+ `cargo build -p forma-shell-cocoa`（macOS 本机）。
- 未做真实窗口前，Web 后端仍是端到端主验证路径；原生窗口接入不阻塞 Web 路径的回归。

---

## 修订留痕(2026-12-13,评审 B-4 追认与纪律收紧)

实际落地与 §2.2 原规划存在两处偏移,本节追认并立纪律:

1. **平台 crate 命名**:`forma-shell-cocoa/win32/linux` 未启用,实际平台后端为 `forma-shell-native-macos` / `forma-shell-native-win32` / `forma-shell-native-android`(见 crates/ 目录)。
2. **unsafe 破例粒度**:§2.2 原文为「仅在这些 crate 的 `ffi.rs` 模块内允许 unsafe」;实际实现为**平台后端 crate 整体破例**(`Cargo.toml [lints.rust] unsafe_code = "allow"`,android 侧 `lib.rs:15` crate 属性同款并已注 ADR-008)。本修订**追认 crate 级破例**:平台后端 crate 本身即 FFI 边界,等价于原规划的「整个 crate 是一个 ffi.rs」;红线不变量保留——公开 API 仍是安全函数、unsafe 不泄漏到类型签名、kernel/layout/text/design/render/engine/ax 永不允许 unsafe。
3. **落点纪律(新增)**:每个 `unsafe` 块必须附 OS 契约注释;unsafe 只允许出现在平台绑定模块(`ffi` / `surface` / `event` / `window`),平台 crate 内的业务逻辑模块仍禁止。
4. **已知执行缺口(如实登记)**:crate 级 allow 无法机械拦截「新增 unsafe 落点漂移」(评审 B-4 指出)。收口方案为 forma-harness 静态检查「unsafe 落点白名单」(per-crate per-module 清单),登记批次6(M-4/M-5 依赖面同批),批次0 不改代码。

