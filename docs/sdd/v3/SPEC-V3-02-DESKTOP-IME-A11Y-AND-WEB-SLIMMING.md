# SPEC-V3-02: 桌面完整输入/IME/无障碍、Linux Wayland 瘦身与 Web 生产化

> **状态**：Draft · **日期**：2026-12-28  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **所属 Crate**：`forma-kernel`（L0）· `forma-runtime`（L3）· `forma-platform`（L3）· `bindings/forma-uniffi`（外围）  
> **分层检查**：保持 `ADR-018` 11 核心 crate 单向 DAG；新外依（如轻量 Wayland 绑定、Win32 UIA/AT-SPI2、`wasm-opt` 构建脚本）MUST 先登记 [DEPENDENCY-REGISTRY.md](../../design/DEPENDENCY-REGISTRY.md) 且隔离于 L3 `forma-platform`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [SPEC-V3-01](./SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) · [ADR-010](../../adr/ADR-010-ACCESSKIT-V3-GEOMETRY-PAYLOAD.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded Current-State Audit）

核对自 `HEAD 558a51a`（已排除 Waves 11A–11E 落地的 Linux GTK4 基础输入控制器与 Web `aria_mirror.rs` 增量 `diff_aria_mirror` / `sync_aria_dom`）：

| 子系统 | 精确文件与符号定位 | 当前真实缺口 |
| --- | --- | --- |
| 桌面修饰键/右键/多指不全 | `bindings/forma-uniffi/src/session.rs:886` `dispatch_key(key_name, shift: bool)`；各桌面 `keymap.rs` | 仅透传 `shift`；缺 `Ctrl`/`Meta`/`Alt`/`Shift` 完整位掩码、鼠标右键与多指触控透传 |
| 桌面 CJK IME 缺失 | `crates/forma-platform/src/macos/ffi.rs`、`win32/ffi.rs`、`linux/ffi.rs` | 三大桌面端均未绑定 `NSTextInputClient`、`WM_IME_COMPOSITION` 或 `GtkIMContext`/`zwp_text_input_v3` |
| 剪贴板与文件选择器未接通 | `crates/forma-kernel/src/extension.rs:563,589-596` `OsShellBridge` | `read_clipboard` 默认返回 `None`、`write_clipboard` 默认返回 `CapabilityDenied`；缺跨端原生文件对话框 |
| 原生无障碍桥严重不全 | `macos/ffi.rs:418`、`win32/ffi.rs`、`linux/ffi.rs` | P7 AccessKit v3 矩形未全自动同步；缺 Win32 UIA、Linux AT-SPI2、macOS VoiceOver 反向动作（`NSAccessibilityPerformPress`） |
| Linux GTK4 RSS 偏高 | `crates/forma-platform/src/linux/ffi.rs`（`848` LOC） | 依赖 GTK4 全家桶，Workbench 实时 RSS 高达 **`215.9 MB`** |
| Web 监听/包体/WebGPU/图标 | `crates/forma-platform/src/web/env_signals.rs:94` `poll`、`canvas.rs:18` `CanvasTarget` | `matchMedia` 仅轮询无 live 监听；WASM gzip 仍为 **`5.34 MB`**（超 `<1.5 MB`）；无 WebGPU 路径；图标存在 tofu |

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| `OsShellBridge` 剪贴板空桩默认忽略 | `crates/forma-platform/src/{macos,win32,linux}/` 宿主桥 | 原生 `NSPasteboard` / Win32 Clipboard / Wayland+GTK4 剪贴板实现 | 消除静默失效，保留内核级 `CapabilityDenied` 作为无头/受限沙箱默认 |
| 仅 `shift: bool` 的按键接口 | `bindings/forma-uniffi/src/session.rs:886` | 新增 `dispatch_key_modifiers(key_name, modifiers: u8)`（保留旧方法薄转发标注废弃） | 对齐桌面快捷键 `Cmd/Ctrl+K`、`Ctrl+Shift+P` 等高频场景 |
| Linux 强制绑定 GTK4 作为唯一桌面后端 | `crates/forma-platform/src/linux/` | 引入轻量 Wayland（`wl_surface` + `xdg_toplevel` + `wgpu`/SHM）后端，`gtk4` 改为可选 feature | 将实时 RSS 从 `215.9 MB` 压至 `< 40 MB` |
| Web 默认内联全量 2.33 MiB 字体到 WASM | `crates/forma-platform/src/web/` 与 `forma-text` feature | `web-slim` feature：禁用内嵌大字体，改为按需异步加载外部/子集字体 + `wasm-opt -Oz` | 将 gzip 包体从 `5.34 MB` 压至 `< 1.5 MB` |

---

## 3. 核心架构与精确 API 契约

### 3.1 统一修饰键、右键与多指输入（`forma-kernel` / `forma-runtime`）

```rust
/// 跨端键盘修饰键位掩码（零外依 `no_std`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyModifiers(pub u8);

impl KeyModifiers {
    pub const SHIFT: u8 = 1 << 0;
    pub const CTRL: u8  = 1 << 1;
    pub const ALT: u8   = 1 << 2;
    pub const META: u8  = 1 << 3;
}

/// 跨端指针按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton { Primary, Secondary, Middle, Back, Forward }

/// 多指触控单点快照（最多 10 点有界数组，无堆分配）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchPoint {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}
```

### 3.2 桌面 IME 与原生文件对话框契约（`OsShellBridge`）

在 `crates/forma-kernel/src/extension.rs` `OsShellBridge` 增加带默认安全实现的方法：
```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDialogRequest {
    pub title: alloc::string::String,
    pub allow_multiple: bool,
    pub extensions: alloc::vec::Vec<alloc::string::String>,
}

fn open_file_dialog(&mut self, _req: &FileDialogRequest) -> Result<alloc::vec::Vec<alloc::string::String>, FormaError> {
    Err(FormaError::CapabilityDenied { capability: "file_dialog".into() })
}
```
桌面 IME 统一输出 `EngineInput::ImePreedit { text: String, cursor_utf16: u32 }` 与 `EngineInput::ImeCommit { text: String }`，并在 P7 帧末接收 `ImeCursorRect { x, y, width, height }` 更新系统候选窗位置。

### 3.3 P7 AccessKit v3 自动同步与反向动作

- `FrameEngine` P7 阶段 MUST 根据 `GeometryIndex` 自动刷新所有语义节点的物理/逻辑包围盒并生成增量 `AccessKitV3Update`。
- 反向动作协议：`EngineInput::SemanticAction { node_id: NodeId, action: AxAction }`（支持 `Press`、`Focus`、`ScrollBy`、`SetValue`），供 macOS `NSAccessibilityPerformPress`、Win32 `IInvokeProvider::Invoke` 与 Linux `org.a11y.atspi.Action::DoAction` 统一注入。

### 3.4 Linux 轻量 Wayland 后端与 Web `web-slim`

- **Linux (`crates/forma-platform/src/linux/wayland.rs`)**：直连 Wayland `wl_compositor`、`xdg_wm_base`、`wl_seat`、`zwp_text_input_v3`、`wl_data_device_manager`，渲染通过 `GpuSurfaceSource::WaylandSurface`（回退 `wl_shm`）；不加载 GTK4/GLib/Pango/WebKit 动态库。
- **Web (`crates/forma-platform/src/web/`)**：
  - `env_signals.rs` 新增 `MediaQueryWatcher`：在 `wasm32` 下注册 `matchMedia(...).addEventListener("change", ...)` 实时推送 `EnvironmentSignal`（`prefers-color-scheme`、`prefers-reduced-motion`、`prefers-contrast`、`forced-colors`），无轮询空转。
  - `canvas.rs` 新增 `WebGpuCanvasTarget`（特性探测 `navigator.gpu` 存在时走 `wgpu`，否则无感退回 `CanvasTarget` 2D）。
  - 图标渲染统一走 `forma_design::icons::IconRegistry` 矢量路径，禁止依赖 OS 字体绘制 `⌘`/`⌥`/`✓` 等易产生 tofu 的符号。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V3-02-R1**：`forma-kernel`/`forma-runtime`/`forma-platform`（macOS/Win32/Linux/Web）MUST 统一透传 `KeyModifiers`（`SHIFT`/`CTRL`/`ALT`/`META`）、`PointerButton::Secondary`（右键菜单触发）与多指 `TouchPoint`（上限 10 点）；`forma-uniffi` MUST 新增 `dispatch_key_modifiers(key_name: String, modifiers: u8)`。
- **SPEC-V3-02-R2**：macOS（`NSTextInputClient`）、Win32（`WM_IME_STARTCOMPOSITION`/`WM_IME_COMPOSITION`）与 Linux（`GtkIMContext` 与 Wayland `zwp_text_input_v3`）MUST 完整支持中文/日文/韩文 IME 预编辑（preedit）、提交（commit）与基于 P7 `ImeCursorRect` 的候选窗定位。
- **SPEC-V3-02-R3**：三大桌面 `OsShellBridge` 实现 MUST 接通真实系统剪贴板（`read_clipboard`/`write_clipboard`）与原生文件对话框（`open_file_dialog`），且剪贴板文本 MUST 执行大小上限检查（默认 `<= 4 MiB`）与能力授权校验（非授信来源拒绝写入）。
- **SPEC-V3-02-R4**：`FrameEngine` P7 MUST 自动同步 AccessKit v3 节点包围盒；Win32 MUST 提供原生 UI Automation（UIA）树与 `IInvokeProvider`；Linux MUST 提供 AT-SPI2 树与 `Action::DoAction`；macOS MUST 接通 `NSAccessibilityPerformPress` 等反向动作回调并驱动 `EngineInput::SemanticAction`。
- **SPEC-V3-02-R5**：`forma-platform::linux` MUST 提供轻量 Wayland 后端（可经 feature 默认启用、GTK4 保留回退），在 Linux 容器/桌面实测 Workbench 运行时 RSS `< 40 MB`。
- **SPEC-V3-02-R6**：`forma-platform::web` MUST 实现 `window.matchMedia` 事件驱动实时监听、WebGPU 优先（Canvas2D 回退）渲染路径与 `IconRegistry` 矢量图标消除 tofu；启用 `web-slim` 构建并经 `wasm-opt -Oz` 后，`.wasm` gzip 体积 MUST `< 1.5 MB`。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

- **SPEC-V3-02-AC1**： macOS/Win32/Linux 键位映射单测覆盖 `Ctrl+K`、`Meta+Shift+P`、`Alt+ArrowLeft` 及右键 `PointerButton::Secondary` 完整往返，且 `TouchPoint` 超过 10 点时安全截断不 panic。
- **SPEC-V3-02-AC2**：`FormaSession::dispatch_key_modifiers("k", KeyModifiers::CTRL | KeyModifiers::SHIFT)` 在 UniFFI 单测中正确触发对应快捷键命令。
- **SPEC-V3-02-AC3**：三大桌面 IME 状态机测试验证中文拼音 `preedit="zhong"` → `preedit="中"` → `commit="中"` 序列不丢失字符、不破坏 Undo 历史，且 P7 `ImeCursorRect` 与光标屏幕坐标误差 `<= 1.0 px`。
- **SPEC-V3-02-AC4**：桌面剪贴板测试验证 ASCII 与 UTF-8 中文往返一致；超过 `4 MiB` 载荷返回 `FormaError` 拒写；无授权上下文调用 `open_file_dialog` 返回 `CapabilityDenied`。
- **SPEC-V3-02-AC5**：P7 自动同步测试：移动节点 `x` 坐标 `+50 px` 后无需手动调用刷新，AccessKit v3 导出的包围盒 `bounds.x` 同步增加 `50.0`（误差 `< 0.5 px`）。
- **SPEC-V3-02-AC6**：macOS VoiceOver / Win32 UIA / Linux AT-SPI2 桥接单元测试（及真机冒烟）验证外部反向 `Press` 动作精确触发目标 `NodeId` 的点击回调。
- **SPEC-V3-02-AC7**：Linux Wayland 后端下运行 `forma-workbench` 空闲及交互稳态 `VmRSS < 40 MB`（附 `/proc/<pid>/status` 输出记录）。
- **SPEC-V3-02-AC8**：Web `web-slim` 构建产物运行 `wasm-opt -Oz` 后，`gzip -c <out>.wasm | wc -c` 结果 `< 1,572,864` 字节（`1.5 MiB`），且 `cargo build -p forma-platform --target wasm32-unknown-unknown` 0 错误。
- **SPEC-V3-02-AC9**：Web 端模拟 `matchMedia("(prefers-color-scheme: dark)")` 触发 change 事件后，1 帧内产出 `EnvironmentSignal::ColorScheme(Dark)`，且图标渲染结果零 tofu 缺字方框。

---

## 6. 安全、性能与平台边界约束

- **剪贴板与文件安全**：严禁在无用户手势或 Agent 未获 HITL 授权时读取敏感剪贴板或静默遍历文件系统；路径返回统一做规范化校验。
- **`unsafe` 隔离**：`NSTextInputClient`、`WM_IME_*`、UIA COM、AT-SPI2/Wayland FFI 全部封装于各自 `ffi.rs`，保持零 `unwrap`/`expect`；纯状态转换逻辑留在可跨平台单测的安全 Rust 模块中。
- **Web 兼容**：无 `navigator.gpu`（如旧 Firefox/Safari）时 MUST 无感回退至 Canvas2D，严禁页面白屏或未捕获 JS Promise 异常。
- **依赖控制**：新增 Wayland/COM/AT-SPI2 依赖须先在 [DEPENDENCY-REGISTRY.md](../../design/DEPENDENCY-REGISTRY.md) 登记并限定在 `#[cfg(target_os = ...)]` 条件依赖下，确保 `forma-kernel`/`forma-design` 零外依。
