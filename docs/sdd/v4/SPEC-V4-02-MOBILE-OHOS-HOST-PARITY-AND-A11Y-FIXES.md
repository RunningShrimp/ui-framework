# SPEC-V4-02: 移动端/鸿蒙 PC 宿主真分流、失面状态保全与核心假绿清零

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 37（`P0-4`, `P0-5`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate / 目录**：`examples/forma-ios-host/` · `examples/android-e2e/` · `examples/forma-ohos-host/` · `crates/forma-platform/src/{harmonyos,android,ios,win32,linux,web}/` · `crates/forma-ax/src/attach.rs`  
> **追踪审计项**：`FG-01`, `FG-02`, `FG-03`, `FG-14`, `FG-25`, `FG-28`, `PC-02`, `PC-05`, `PC-06`, `PC-08`, `PC-09`, `PC-10`, `PC-11`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题 |
| --- | --- | --- |
| iOS 宿主完全断链 | `examples/forma-ios-host/Package.swift`, `Sources/FormaIosHost/FormaUIKitHost.swift:71-89,220-230` | 零依赖 `FormaUniffi`/`IosSurface`；`UITextInput` 光标/选区矩形返回 `.zero`/`[]`；`CADisplayLink` 未设 ProMotion 120Hz `CAFrameRateRange`；`FormaAccessibilityElement` 与 Rust 内核脱节 |
| 鸿蒙 PC 与手机零分流 | `crates/forma-platform/src/harmonyos/{mod.rs:24-27,framebuffer.rs:8-23,desktop_2in1.rs:38-318,surface.rs:53-99}`, `examples/forma-ohos-host/entry/src/main/{module.json5:7-11,ets/entryability/EntryAbility.ets:1-114,cpp/forma_xcomponent_napi.cpp:662,737,1199}` | 共用同一 target、`EntryAbility` 和触控版 `XComponent`；`Mobile`/`Pc2In1` 返回完全相同 `PRESENT_PIXELS`；`desktop_2in1.rs` 仅为纯 Rust DTO/状态机，零 `OH_WindowManager`/`setWindowDecorVisible`/`OH_UdmfData`；无键鼠/滚轮回调 |
| Android/OHOS 失面丢状态与半缩放 | `examples/android-e2e/src/host.rs:536,774-785`, `forma_xcomponent_napi.cpp:638-659`, `crates/forma-platform/src/android/surface.rs` | `TARGET_RENDER_WIDTH=540` 与 `kHalfScaleThreshold=1024` 非原生 DPR 渲染；失面销毁内存应用状态；`OnBackInvokedCallback` 仅清零计数不弹栈 |
| Win32 文件吞错与 UIA 死参数 | `crates/forma-platform/src/win32/ffi.rs:440-455,1562-1567`, `crates/forma-ax/src/attach.rs:811-816` | `uia_get_pattern_provider` 忽略 `_pattern_id` 恒返 `null_mut()+S_OK` 且缺 `catch_unwind`；`GetOpenFileNameW` 失败未查 `CommDlgExtendedError()`；Windows 拒 `unix://` 无 named-pipe 实时附加 |
| Linux 读屏器零 DBus | `crates/forma-platform/src/linux/wayland/mod.rs:607-624`, `linux/surface.rs:90-108` | 仅为纯内存动作过滤队列，零 `AT-SPI2` DBus 协议栈，Orca 等读屏器不可读 |
| Web 假深链 | `examples/forma-shell-web-demo/src/web.rs:99-114` | `forma-platform/src/web` 无通用导航/历史 API，仅在 demo 内硬编码解析 `location.hash` |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `HarmonyFormFactor::{Mobile, Pc2In1}` 相同返回值 | `crates/forma-platform/src/harmonyos/framebuffer.rs:8-23` | 分离 `capabilities_for_form_factor()` 返回桌面/移动差异化能力位 |
| `desktop_2in1.rs` 无原生绑定假实现 | `crates/forma-platform/src/harmonyos/desktop_2in1.rs` | 收敛为薄原生 FFI 适配器调用 `OH_WindowManager` / `setWindowDecorVisible` / `OH_UdmfData`（非 OHOS 显式返回 `CapabilityDenied`） |
| Android `TARGET_RENDER_WIDTH=540` 与 OHOS `kHalfScaleThreshold=1024` | `examples/android-e2e/`, `forma_xcomponent_napi.cpp` | 严格按 `viewport_logical * scale_factor` 分配原生 DPR 缓冲 |
| `examples/android-e2e/src/host.rs:536` 硬编码 `SafeAreaInsets::for_platform` | `examples/android-e2e/src/host.rs:536` | 消费 Java `WindowInsetsCompat` 实时下发的 `insets` |
| `uia_get_pattern_provider` 丢弃 `_pattern_id` | `crates/forma-platform/src/win32/ffi.rs:440-455` | 实现 `IInvokeProvider`/`IValueProvider`/`IToggleProvider`/`ISelectionItemProvider` + `catch_unwind` |
| `examples/forma-shell-web-demo/src/web.rs:99-114` 独立 `location.hash` 解析 | `examples/forma-shell-web-demo/src/web.rs` | 统一迁移至 `crates/forma-platform/src/web/navigation.rs` (`WebNavigationHost`) |

---

## 3. 核心架构与精确 API 契约

### 3.1 iOS 宿主桥接与 ProMotion 120Hz（`examples/forma-ios-host/`）

- `Package.swift` 声明本地 binary/target 依赖 `FormaUniffi`（`bindings/forma-uniffi` 产物），构建真实 `FormaBridgeSession` 驱动 `IosSurface`。
- `FormaUIKitHost.swift` 中：
  - `CADisplayLink` 设置 `preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)`；
  - `UITextInput` 的 `caretRect(for:)`, `firstRect(for:)`, `selectionRects(for:)`, `closestPosition(to:)` 读取来自 Rust `TextEditorService` 同步的光标与选区几何矩形（非 `.zero` / `[]`）。

### 3.2 鸿蒙 PC 与手机真分流（`crates/forma-platform/src/harmonyos/` & `examples/forma-ohos-host/`）

- `EntryAbility.ets` 在 `onCreate` 读取 `deviceInfo.deviceType`（区分 `"2in1"` / `"pc"` vs `"phone"` / `"tablet"`），经 NAPI 传入 `HarmonyFormFactor::Pc2In1` 或 `Mobile`。
- `Pc2In1` 分支调用 `window.setWindowDecorVisible(false)`、`setWindowTitleButtonVisible`、`setWindowLimits`；`Mobile` 分支保持系统避让区与沉浸式状态栏。
- `forma_xcomponent_napi.cpp` 按形态/能力注册：
  - `OH_NativeXComponent_RegisterKeyEventCallback`
  - `OH_NativeXComponent_RegisterMouseEventCallback`
  - `OH_NativeXComponent_RegisterAxisEventCallback`
  - 既有 `DispatchTouchEvent` 保留并透传多点 ID。
- 新增 `crates/forma-platform/src/harmonyos/pc_ffi.rs`（`#[cfg(all(target_os = "linux", target_env = "ohos"))]`, `// SAFETY:` 注释）封装 `OH_WindowManager` 与 `OH_UdmfData` 最小接口；非 OHOS 目标编译返回 `CapabilityDenied`。

### 3.3 失面状态保全快照（`crates/forma-platform/src/lib.rs`）

```rust
/// 跨端表面销毁/重建时保留的应用会话快照（SPEC-V4-02-R2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStateSnapshot {
    pub session_id: u64,
    pub route_path: String,
    pub focus_node_raw: Option<u64>,
    pub scroll_offsets: Vec<(u64, i32)>,
    pub payload_json: String,
}
```
- Android `onSurfaceDestroyed` / `onSurfaceCreated` 与 OHOS `OnSurfaceDestroyedCB` / `OnSurfaceCreatedCB` 仅销毁 GPU/pixel 表面句柄，保存并恢复 `SessionStateSnapshot`，禁止重置应用状态与导航栈；Android `OnBackInvokedCallback` 触发 `SessionEvent::NavigateBack` 真实弹栈。

### 3.4 Win32 文件错码、UIA Pattern 与 Named Pipe（`win32/ffi.rs` & `attach.rs`）

- `open_file_dialog` 在 `GetOpenFileNameW` 返回 `0` 时调用 `CommDlgExtendedError()`：`0` 映射为 `Ok(Vec::new())`（真实用户取消），非 `0` 映射为 `Err(FormaError::Platform { code, message })`。
- `uia_get_pattern_provider` 按 `UIA_InvokePatternId`、`UIA_ValuePatternId`、`UIA_TogglePatternId`、`UIA_SelectionItemPatternId` 分派真实 COM 接口对象，全部 COM 入口包裹 `std::panic::catch_unwind`。
- `crates/forma-ax/src/attach.rs` 在 Windows 上支持 `pipe://\\.\pipe\forma-ax-<id>` 命名管道传输（与 Unix `unix://` 对等），消除无条件拒绝。

### 3.5 Linux `AT-SPI2` DBus 与 Web `NavigationHost`

- 新增 `crates/forma-platform/src/linux/atspi_dbus.rs`（特征门控 `linux-atspi`，走 `zbus`/D-Bus 协议，若引入新外依须先登记 `DEPENDENCY-REGISTRY.md`），导出 `org.a11y.atspi.Accessible` / `Action` / `Component` 最小接口并映射到 `AccessKit` 节点树。
- 新增 `crates/forma-platform/src/web/navigation.rs`：`WebNavigationHost` 封装 `window.history.push_state`、`popstate`、`location.hash` 与路由回调；`examples/forma-shell-web-demo` 改用该抽象。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-02-R1（iOS 宿主联通）**：`examples/forma-ios-host/Package.swift` MUST 接入 `FormaUniffi`/`IosSurface`，`UITextInput` 几何查询 MUST 反映真实选区/光标而非 `.zero`/`[]`，`CADisplayLink` MUST 请求 `60..=120 Hz` 范围。
- **SPEC-V4-02-R2（鸿蒙双形态真分流与失面保全）**：`HarmonyFormFactor::Pc2In1` 与 `Mobile` MUST 返回不同 `PlatformCapabilities` 并根据 `deviceInfo.deviceType` 走独立分支；`forma_xcomponent_napi.cpp` MUST 注册 Key/Mouse/Axis 回调；Android 与 OHOS 失面重建 MUST 保留 `SessionStateSnapshot` 且使用原生 `viewport * dpr` 缓冲；Android 返回回调 MUST 触发真实导航弹栈。
- **SPEC-V4-02-R3（Win32 假绿与异常安全）**：`win32/ffi.rs` MUST 校验 `CommDlgExtendedError()`、实现 4 类核心 UIA Pattern 并在所有 COM 回调包裹 `catch_unwind`；`forma-ax/attach.rs` MUST 在 Windows 提供命名管道实时附加通道。
- **SPEC-V4-02-R4（Linux AT-SPI2 DBus）**：Linux `AT-SPI2` 适配器 MUST 真实挂载 D-Bus 服务并向读屏客户端暴露至少 `Accessible`（Role/Name/States）与 `Action::DoAction`，禁止纯内存队列伪装。
- **SPEC-V4-02-R5（Web 通用导航 API）**：`forma-platform/src/web` MUST 提供可复用的 `WebNavigationHost`（`History::push_state` / `popstate` / hash 兼容），demo 源码 MUST NOT 留有独立 `location.hash` 解析逻辑。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-02-AC1**：`rg -n "FormaUniffi|IosSurface" examples/forma-ios-host/Package.swift` 命中 `>= 1`；`swift test --package-path examples/forma-ios-host` 断言 `caretRect != .zero`、`firstRect != .zero` 且 `preferredFrameRateRange.maximum == 120`。
- **SPEC-V4-02-AC2**：单测断言 `HarmonyFormFactor::Pc2In1.capabilities() != HarmonyFormFactor::Mobile.capabilities()`；`rg -n "RegisterKeyEventCallback|RegisterMouseEventCallback|RegisterAxisEventCallback" examples/forma-ohos-host/` 命中 `>= 3`；`rg -n "deviceType" examples/forma-ohos-host/entry/src/main/ets/` 命中 `>= 1`。
- **SPEC-V4-02-AC3**：`! rg -n "TARGET_RENDER_WIDTH\s*=\s*540|kHalfScaleThreshold\s*=\s*1024" examples/` 退出码 `0`；失面重建单测/模拟器验证重建前后 `SessionStateSnapshot` 完全一致且 `buffer_w == (viewport_w * dpr).round()`。
- **SPEC-V4-02-AC4**：Android `OnBackInvokedCallback` 单测断言多页路由栈深度由 `2` 降至 `1`。
- **SPEC-V4-02-AC5**：`rg -n "CommDlgExtendedError" crates/forma-platform/src/win32/ffi.rs` 命中 `>= 1`；Win32 注入非 0 错误码单测返回 `Err(FormaError::Platform { .. })`；`uia_get_pattern_provider` 针对 4 种 Pattern ID 返回非空接口指针。
- **SPEC-V4-02-AC6**：`forma-ax` Windows 命名管道测试在 `windows-latest` 成功完成 `attach` 与 `inspect_tree` 往返。
- **SPEC-V4-02-AC7**：Linux CI（含 `dbus-run-session`）自动化脚本通过 `dbus-send` / `pyatspi` 读取至少 1 个按钮 `Role` + `Name` 并执行 `DoAction` 触发状态变更。
- **SPEC-V4-02-AC8**：`! rg -n "location\.hash" examples/forma-shell-web-demo/src/web.rs` 退出码 `0`；`cargo test -p forma-platform --target wasm32-unknown-unknown` 或 Web CDP 冒烟验证 `WebNavigationHost` `pushState`/`popstate` 往返。
- **SPEC-V4-02-AC9**：统一双系统退出门禁全绿（含 `arch-lint` 与 `DEPENDENCY-REGISTRY.md` 校验）。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 | 说明 |
| --- | --- | --- |
| iOS 真实宿主桥 | `examples/forma-ios-host/Package.swift`, `Sources/FormaIosHost/FormaUIKitHost.swift` | 接入 `FormaUniffi`/`IosSurface`、`UITextInput` 真实几何、120Hz ProMotion |
| 鸿蒙 PC/Mobile 分流 | `crates/forma-platform/src/harmonyos/{framebuffer.rs,pc_ffi.rs,desktop_2in1.rs}`, `examples/forma-ohos-host/.../{EntryAbility.ets,forma_xcomponent_napi.cpp}` | 形态能力分流、`deviceType` 判定、键鼠滚轮回调、窗饰/UDMF FFI |
| 失面状态快照与 DPR | `crates/forma-platform/src/lib.rs`, `examples/android-e2e/src/host.rs`, `examples/forma-ohos-host/` | `SessionStateSnapshot`、原生 DPR 缓冲、Android 返回弹栈 |
| Win32 修复与命名管道 | `crates/forma-platform/src/win32/ffi.rs`, `crates/forma-ax/src/attach.rs` | `CommDlgExtendedError`、4 类 UIA Pattern + `catch_unwind`、`pipe://` 通道 |
| Linux AT-SPI2 DBus | `crates/forma-platform/src/linux/atspi_dbus.rs` | 真实 D-Bus `Accessible`/`Action`/`Component` 服务 |
| Web 导航宿主 | `crates/forma-platform/src/web/navigation.rs`, `examples/forma-shell-web-demo/src/web.rs` | 可复用 `WebNavigationHost` |
| 验收证据产物 | `docs/acceptance/wave-37-parity-evidence.md` | iOS Sim、OHOS 双形态日志、Win32 UIA/Pipe、Linux `dbus-send` 证据 |
