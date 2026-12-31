# SPEC-V5-05: 真机/模拟器 CI 矩阵闭环、OS 原生壳补齐与跨端 Live AX 附着

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 46（`P1-5`）  
> **代码基线**：`main` `91798d6` / 依赖 Wave 43–45  
> **所属 Crate**：`.github/workflows/platform-matrix.yml` · `scripts/check-ios-sim.sh` · `crates/forma-platform/src/{linux,macos,win32,harmonyos,android,ios}/` · `crates/forma-cli/tests/live_ax_attach_e2e.rs`  
> **追踪审计项**：`FG-19`, `IC-12` (iOS/Web/OHOS E2E), `PC-03/04/05/06/07/10`, 基线 `FG-05`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md)

---

## 1. 现状审计（Grounded at `91798d6`）

- `platform-matrix.yml` 仍有 **3 个 `exit 2 runner-pending` 任务**：`android-emulator`（行 566）、`harmonyos-mobile`（行 709）、`harmonyos-pc`（行 806）；`ios-simulator` 运行 `--skip-rquickjs` 且零 golden（行 583）。
- **OS 壳断层（`PC-03`, `PC-05`, `PC-06`）**：Linux 零 `StatusNotifierItem`/`dbusmenu`/全局热键；macOS 缺全局热键与通知；Win32 缺 Toast/托盘图标菜单/`IFileSaveDialog`/TSF IME 与 UIA relation 属性（`VT_EMPTY`）；HarmonyOS 与 Android 剪贴板/DnD 仍 `CapabilityDenied`（`ffi.rs:1782`, `android/mod.rs:106`）；Android 缺生产 `InputConnection` 与内置 `FoldingFeature` 监听；iOS 缺键盘 inset 转发、完整 `UITextInput` 深度、`UITouchTypePencil` 与剪贴板。
- **读屏附着断层（`PC-10`）**：`live_ax_attach_e2e` 仅在 Windows job（`platform-matrix.yml:75`）执行；Linux `atspi_dbus.rs` 无活体 `at-spi2-bus`/Orca E2E；macOS/iOS/Web/OHOS 缺真实无障碍附着校验。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V5-05-R1（CI 矩阵零 `runner-pending`）**：点亮 `android-emulator`、`harmonyos-mobile` 与 `harmonyos-pc` 真实运行 runner（或托管模拟器），删除 3 处 `exit 2 runner-pending`；`ios-simulator` 移除 `--skip-rquickjs` 并启用运行时校验（若上游宿主暂缺硬件设备，须以显式真实模拟器验证替代 `build-only`）。
- **SPEC-V5-05-R2（桌面三端 OS 壳与 UIA/TSF 补齐）**：
  - Linux：实现 `StatusNotifierItem`/`dbusmenu` 系统托盘与全局热键 D-Bus/portal 绑定；
  - macOS：实现全局热键（`RegisterEventHotKey` 或 CGEvent）与 `UNUserNotificationCenter` 通知桥；
  - Windows：实现 `IFileSaveDialog`、托盘图标+上下文菜单、Toast 通知、TSF IME 预编辑与 UIA relation 属性（非 `VT_EMPTY`）。
- **SPEC-V5-05-R3（移动与鸿蒙输入/剪贴板/折叠屏）**：HarmonyOS 接通 `OH_Pasteboard` 读写（消除 `CapabilityDenied`）；Android 接通 `ClipboardManager`/DnD、生产 `InputConnection` 与内置 `WindowInfoTracker`/`FoldingFeature` 监听；iOS 接通键盘 inset 转发、`UITextInput` 选区/回改、`UITouchTypePencil` 与 `UIPasteboard`。
- **SPEC-V5-05-R4（跨端 Live AX 附着 E2E）**：将 `live_ax_attach_e2e` 扩展至 **Linux**（`dbus-run-session` + `at-spi2-bus` 真实读写 Role/Name 并触发 Invoke）与 **macOS**（`NSAccessibility` 树与动作查询），并在 iOS/OHOS/Web 补齐无障碍树快照断言 E2E。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-05-AC1**：`! rg -n 'runner-pending' .github/workflows/platform-matrix.yml` 退出 `0`（零 `exit 2` 占位）；`platform-matrix.yml` 全 9 平台 job 为 `real-test` 且 `ios-simulator` 不含 `--skip-rquickjs`。
- **SPEC-V5-05-AC2**：Linux `StatusNotifierItem`/热键、macOS 热键/通知、Win32 `IFileSaveDialog`/托盘菜单/Toast/UIA relation 单测与 CI 集成测试全部通过。
- **SPEC-V5-05-AC3**：`cargo test -p forma-platform` 中 HarmonyOS `OH_Pasteboard` 与 Android `ClipboardManager` 契约不再无条件返回 `CapabilityDenied`；iOS `swift test` 断言键盘 inset、`UITextInput` 与 `UITouchTypePencil` 转发。
- **SPEC-V5-05-AC4**：`platform-matrix.yml` 的 `windows`、`linux-wayland`（及/或 `linux-x11`）与 `macos` 三个 job 均实际运行 `live_ax_attach_e2e` 并通过；OHOS v3 `forma_ohos_session_get_ax_snapshot_v3` 与 Web ARIA 树断言绿灯。
- **SPEC-V5-05-AC5**：`FG-19`（Android 跨轨失配）闭合。
- **SPEC-V5-05-AC6**：`capability_denied` 扫描计数显著低于 `91798d6` 的 `336` 处（验收日志记录前后差值）。
- **SPEC-V5-05-AC7**：统一双端退出门禁全绿。
