# Wave 51: 桌面与移动端壳集成、主题联动、活体 UIA 与跨端 `OsShell` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 清零 macOS `T3-10 L1-FakeGreen`（`FG-03`）与 5 项桌面/移动 `medium` 假绿（`FG-04`/`FG-07`/`FG-09`/`FG-13`/`FG-15`），收割高性价比空转能力（`IC-05`/`IC-06`/`IC-08`/`IC-10`），补齐 iOS XCFramework 体积门禁（`T4-06`）、Win32 活体 UIA 探测（`PG-09`）与 7 个非 Web 平台 `OsShell` 权限/深链统一契约（`PG-11`）。

**Architecture:** 按平台族垂直切分 6 个独立可测任务（macOS、iOS、Android、Linux Workbench/Portal、Win32、跨 7 端 `OsShell`），每任务自带红→绿单元测试与契约验证；对涉及架构政策二选一的 Win32 WebView2（`FG-04`）先行落盘增量 ADR（推荐真实 `ICoreWebView2Controller` 或诚实收敛为 `HWND + DirectComposition`），并在 `live_ax_attach_e2e.rs` 明确区分托管 CI 与硬件依赖边界。

**Tech Stack:** Rust 2024、`objc2`/`objc2-app-kit`（macOS）、Swift 6.0 / UIKit / UniFFI 0.33（iOS）、JNI / Java（Android API 35）、pure Rust D-Bus / XDG Portal（Linux）、`windows-sys` / COM / TSF / UIA / DWM（Windows）、Bash + JSON 门禁。

**Spec:** `docs/sdd/v6/SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md`

## Global Constraints

- 基线：`main c6825fc` / `dev dc62f18`；`forma-kernel = 11,693 < 15,000` LOC（零外依、`no_std + alloc`）；`11` 个核心 crate；`AGENTS.md = 2,841 <= 3,000` 字符。
- 零未登记新 Cargo crate；全仓 `unsafe_code = deny`（新增 `unsafe` 仅限平台 `ffi.rs` 且必带 `// SAFETY:`）；库代码零 `unwrap`/`expect`；扁平 Rust API（零 `<'a>` 借用返回）。
- 严格区分托管 CI 可验证项与需要真实硬件/OS 权限弹窗项；严禁在无权限弹窗或非宿主 OS 上伪造 `PermissionStatus::Granted` 或 `VERIFIED`。
- 追踪审计项：`P1-3`, `P1-6`, `FG-03`, `FG-04`, `FG-07`, `FG-09`, `FG-13`, `FG-15`, `IC-05`, `IC-06`, `IC-08`, `IC-10`, `PG-09`, `PG-11`, `T3-10`（macOS `L1-FakeGreen`）, `T4-06`（iOS XCFramework 体积门禁）。

## Review Focus

1. **macOS `NSStatusItem` 解码损坏图标 bytes 或窗口缩小时毛玻璃悬空**：无效图标字节不得 panic（安全回退标题/空图标）；窗口缩放至新尺寸后 `NSVisualEffectView` frame 必须严格等于新内容区（绑定在 Task 1）。
2. **iOS `Dark + HighContrast + reduced_motion` 组合态在 UniFFI 边界丢失**：`FfiThemeMode` 旧枚举仅有 3 值，必须验证 4 组合 + `reduced_motion` 全量穿透且旧 `set_theme` 调用不破坏兼容（绑定在 Task 2）。
3. **Android 零长度/非预期 `MotionEvent` 或 `DynamicAccentChanged` 重复到达**：必须验证多点数组边界安全、动态强调色确实改写 `Theme` 而非仅更新 `last_dynamic_accent` 字段（绑定在 Task 3）。
4. **Win32 `hwnd == 0` 注册热键或 `set_backdrop` 失败被静默吞掉**：无合法消息窗口时不得假成功；DWM 失败必须向调用方传播 `Err`；无 `WebView2Loader.dll` 时必须诚实回退而不崩溃（绑定在 Task 5）。
5. **权限查询/请求在未支持平台假返 `Granted`**：除真实 OS API 返回授权外，其余 7 端未知/未实现权限必须诚实返回 `Denied` / `NotDetermined` / `CapabilityDenied`（绑定在 Task 6）。

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/macos/{ffi,surface,hybrid}.rs` | `NSStatusItem` 图标/菜单/点击、`NSVisualEffectView` 缩放、交通灯显隐、`NSTextInputClient`、`NSAccessibility` 关系 |
| Modify | `bindings/forma-uniffi/src/{types,session,ios_bridge}.rs`, `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift`, `examples/forma-ios-host/Tests/FormaIosHostTests/FormaIosHostTests.swift`, `scripts/build-ios-xcframework.sh` | `FfiThemeMode`/`set_appearance`、UIKit `setTheme`、`UIAccessibilityCustomAction`、`UITextInput`、XCFramework 体积 JSON 门禁 |
| Modify | `examples/android-e2e/src/host.rs`, `crates/forma-platform/src/android/surface.rs`, `examples/android-e2e/java/com/formaui/e2e/{FormaSurfaceView,FormaInputConnection,FormaFoldTracker}.java` | 动态强调色/`reduced_motion`、能力位对齐、多点压感倾角滚轮悬停 JNI、`updateCursorAnchorInfo`/`showSoftInput`、动态密度 |
| Modify | `examples/forma-workbench/src/main.rs`, `crates/forma-platform/src/linux/portal.rs` | `explicit_theme` 消费、Wayland `SceneDirect` 默认回退、Portal `reduced-motion`、桌面 `OsShell` 接线 |
| Modify | `crates/forma-platform/src/win32/{ffi,surface,decode}.rs`, `crates/forma-cli/tests/live_ax_attach_e2e.rs` | WebView2 决议、`IFileOpenDialog`、`DwmExtendFrameIntoClientArea`、托盘图标/加速键/`hwnd==0` 守护、TSF 几何、Win32 活体 UIA 探测 |
| Modify | `crates/forma-platform/src/shell.rs` 及 7 端 `surface.rs` / 宿主桥 | 跨 7 端 `query_permission`/`request_permission`/深链统一契约 |
| Create | `docs/adr/ADR-030-WIN32-WEBVIEW2-SCOPE.md` | `FG-04` Win32 WebView2 嵌入 vs 诚实收敛 ADR |
| Create | `docs/acceptance/wave-51-shell-themes-a11y-log.md` | Wave 51 验收日志与非桌面活体附着路线图摘要 |

---

### Task 1: macOS `NSStatusItem` 全量实现、毛玻璃缩放、无边框交通灯、IME 与 A11y（`SPEC-V6-04-R1`, `P1-3`, `FG-03`, `FG-07`, `T3-10`）

**Files:**
- Modify: `crates/forma-platform/src/macos/ffi.rs:1865-1960`（及 `NSTextInputClient`/`NSAccessibility` 实现段）
- Modify: `crates/forma-platform/src/macos/surface.rs:535-560`（及 resize/event 处理）

**Interfaces:**
- Consumes: `crate::shell::{TraySpec, ShellEvent}`, `forma_kernel::WindowChromeSpec`
- Produces: 带 `NSImage` + `NSMenu` + target/action 回调的 `create_status_item`、窗口缩放同步 `NSVisualEffectView`、`set_traffic_lights_visible(window, visible)`、`NSTextInputClient` 子串/属性/替换范围与 `NSAccessibility` 语义关系投射。

**Deliverables (产物):**
- 清零 `T3-10 macOS L1-FakeGreen`（`FG-03`）与 `FG-07`
- 补齐 macOS `NSTextInputClient` 与 `NSAccessibility` 缺口

**Acceptance Criteria (`SPEC-V6-04-AC1`):**
- `cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights macos_ime_substring_and_replacement macos_ax_relations` 退出 `0`

- [ ] **Step 1: Write failing tests**
  - 新增 5 个测试函数：`macos_status_item_icon_menu_click`（断言 `NSImage` 非空/损坏字节不 panic、`NSMenu` 项数等于 `spec.menu.len()`、模拟 action 产出 `ShellEvent::TrayActivated` 与 `MenuItemTriggered`）、`macos_backdrop_resize`（断言窗口 resize 后 `effect.frame()` 随新尺寸更新）、`macos_frameless_hides_traffic_lights`（断言 `!spec.decorations` 时三个 `standardWindowButtons` 全 `isHidden() == true` 且恢复边框后全 `false`）、`macos_ime_substring_and_replacement`、`macos_ax_relations`。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights`
  - Expected: FAIL（仅 title/tooltip、无 resize 更新、红黄绿按钮可见）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `macos/ffi.rs` 解码 `spec.icon` 构建 `NSImage`（无图标/失败安全回退）、构建 `NSMenu` 与 `define_class!` target/action 派发器向事件队列发射 `TrayActivated`/`MenuItemTriggered`；在 `apply_window_chrome_flags` 中显式设置 `CloseButton`/`MiniaturizeButton`/`ZoomButton` 的 `setHidden(!spec.decorations)`。
  - 在 `macos/surface.rs` 为 `NSVisualEffectView` 设置 autoresizingMask 并在 resize 回调同步 `setFrame`。
  - 完善 `NSTextInputClient`（`attributedSubstringForProposedRange`、`validAttributesForMarkedText`、`replacement_range`）与 `NSAccessibility` 语义关系。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights macos_ime_substring_and_replacement macos_ax_relations`
  - Expected: PASS（macOS 宿主实跑）。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/macos/ffi.rs crates/forma-platform/src/macos/surface.rs`
  - `git commit -m "fix(macos): complete NSStatusItem, backdrop resize, frameless buttons, IME, and AX relations"`

---

### Task 2: iOS `setTheme`/`set_appearance` 透传、A11y/IME 与 XCFramework 体积门禁（`SPEC-V6-04-R2`, `P1-3`, `P1-6`, `FG-09`, `IC-05`, `T4-06`）

**Files:**
- Modify: `bindings/forma-uniffi/src/types.rs:488-505`
- Modify: `bindings/forma-uniffi/src/session.rs:290-315,980-995`
- Modify: `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift:400-440`（及 `syncEnvironment` / A11y / `UITextInput` 段）
- Modify: `examples/forma-ios-host/Tests/FormaIosHostTests/FormaIosHostTests.swift`
- Modify: `scripts/build-ios-xcframework.sh:1-253`

**Interfaces:**
- Consumes: `AdaptiveEnvironment`, `ColorScheme`, `ContrastMode`
- Produces: 扩展 `FfiThemeMode`（增 `DarkHighContrast`）及 `set_appearance(color_scheme: FfiColorScheme, contrast_mode: FfiContrastMode, reduced_motion: bool)`（兼容原 `set_theme`）、UIKit 真实调用点、`scripts/build-ios-xcframework.sh --size-json <path> --budget-bytes <n>`。

**Deliverables (产物):**
- 清零 `FG-09` / `IC-05`
- 接通 `UIAccessibilityCustomAction` 真实分发与 `UITextInput` `baseWritingDirection`/`characterRange(at:)`
- 落地 `T4-06` XCFramework 体积 JSON 报告与超限失败门禁

**Acceptance Criteria (`SPEC-V6-04-AC2`):**
- `grep -rn "setTheme\|setAppearance" examples/forma-ios-host/Sources/` 命中 `>= 1`
- `swift test --package-path examples/forma-ios-host` 与 `cargo test --manifest-path bindings/forma-uniffi/Cargo.toml` 退出 `0`
- `bash scripts/build-ios-xcframework.sh --macos-only --debug --size-json /tmp/ios-size.json --budget-bytes 1` 非零退出

- [ ] **Step 1: Write failing tests**
  - 在 `bindings/forma-uniffi/src/session.rs` 新增 `set_appearance_preserves_dark_high_contrast_and_reduced_motion`：断言 4 组合 + `reduced_motion = true` 完整穿透 `AdaptiveEnvironment`。
  - 在 `FormaIosHostTests.swift` 新增 `testSyncEnvironmentCallsSetAppearance` 与 `testAccessibilityCustomActionDispatches`（断言返回真实执行布尔值而非恒 `false`）。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test --manifest-path bindings/forma-uniffi/Cargo.toml -- set_appearance_preserves`
  - Expected: FAIL（`set_appearance` / `DarkHighContrast` 未定义）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `bindings/forma-uniffi` 扩展 `FfiThemeMode` 并新增 `set_appearance`（保留 `set_theme` 兼容入口）。
  - 在 `FormaUIKitHost.swift` 的 `syncEnvironment()` 调用 `session.setAppearance(...)`（或 `setTheme`），接线 `UIAccessibilityCustomAction` 回调至 Rust 语义动作，修复 `baseWritingDirection` 与 `characterRange(at:)` 活体查询。
  - 在 `scripts/build-ios-xcframework.sh` 新增 `--size-json` 与 `--budget-bytes` 参数，按每个 slice 统计 `.a`/framework 字节数并输出 JSON，任意 slice `> budget` 时打印超限详情并 `exit 1`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test --manifest-path bindings/forma-uniffi/Cargo.toml && bash scripts/build-ios-xcframework.sh --macos-only --debug --stage-ios-host --size-json /tmp/ios-size.json --budget-bytes 200000000 && swift test --package-path examples/forma-ios-host`
  - 并验证 `! bash scripts/build-ios-xcframework.sh --macos-only --debug --size-json /tmp/ios-size-fail.json --budget-bytes 1`。
- [ ] **Step 5: Commit**
  - `git add bindings/forma-uniffi/src/types.rs bindings/forma-uniffi/src/session.rs examples/forma-ios-host/ scripts/build-ios-xcframework.sh`
  - `git commit -m "feat(ios): forward full appearance via UniFFI, wire AX/IME, and add XCFramework size gate"`

---

### Task 3: Android 动态强调色/`reduced_motion`/能力位/多点压感/IME/动态密度（`SPEC-V6-04-R3`, `P1-3`, `P1-6`, `FG-15`, `IC-06`）

**Files:**
- Modify: `examples/android-e2e/src/host.rs:730-765`（及事件循环应用点）
- Modify: `crates/forma-platform/src/android/surface.rs:435-445,645-665`
- Modify: `examples/android-e2e/java/com/formaui/e2e/{FormaSurfaceView,FormaInputConnection,FormaFoldTracker}.java`

**Interfaces:**
- Consumes: `AndroidEnvironmentEvent::{DynamicAccentChanged, ReducedMotionChanged}`、`Theme`
- Produces: 真实重着色 `Theme` 的 accent 令牌应用函数、`AndroidSurface::capabilities()` 对齐 `SAFE_AREA`/`IME`/`CLIPBOARD`、Java 多点/压感/倾角/scroll/hover JNI 桥、动态 `density` 更新。

**Deliverables (产物):**
- 清零 `FG-15` / `IC-06`
- 对齐 `AndroidSurface::capabilities()` 与 `FormaActivity` 实际能力
- 升级 `FormaSurfaceView` / `FormaInputConnection` / `FormaFoldTracker`

**Acceptance Criteria (`SPEC-V6-04-AC3`):**
- `cargo test -p forma-android-e2e -- dynamic_accent reduced_motion` 与 `cargo test -p forma-platform -- android::surface::tests` 退出 `0`

- [ ] **Step 1: Write failing tests**
  - 在 `examples/android-e2e/src/host.rs` 新增 `dynamic_accent_recolors_theme_and_forwards_reduced_motion`：断言收到 `DynamicAccentChanged(rgba)` 后活跃 `Theme` primary/accent 色值变更为对应 RGBA 且 `reduced_motion == true` 透传到 `app`。
  - 在 `crates/forma-platform/src/android/surface.rs` 更新/新增 `android_capabilities_advertise_safe_area_ime_clipboard`：断言 `SAFE_AREA`、`IME`、`CLIPBOARD` 全为 `true`。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-android-e2e -- dynamic_accent reduced_motion && cargo test -p forma-platform -- android_capabilities_advertise_safe_area_ime_clipboard`
  - Expected: FAIL（`Theme` 未重着色 / `reduced_motion` 丢弃 / 能力位缺失）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `examples/android-e2e/src/host.rs` 应用 `DynamicAccentChanged(rgba)` 重着色 `Theme` 并下发 `reduced_motion`（注意保持每处新增 `unsafe` 均有 4 行内 `// SAFETY:` 注释）。
  - 在 `android/surface.rs:436` 上报已接线的 `SAFE_AREA | IME | CLIPBOARD`。
  - 在 `FormaSurfaceView.java` 遍历 `MotionEvent` 多点（`getPointerId`、`getPressure`、`AXIS_TILT`、`AXIS_VSCROLL`/`AXIS_HSCROLL`、hover action）经 JNI 送入 Rust；在 `FormaInputConnection.java` 补 `updateCursorAnchorInfo` 与 `showSoftInput`；在 `FormaFoldTracker.java` 每次回调刷新当前 `DisplayMetrics.density`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-android-e2e -- dynamic_accent reduced_motion && cargo test -p forma-platform -- android::surface::tests`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add examples/android-e2e/ crates/forma-platform/src/android/surface.rs`
  - `git commit -m "feat(android): apply dynamic accent and reduced motion, align caps, and upgrade JNI input/IME"`

---

### Task 4: Linux Workbench `explicit_theme`、Wayland `SceneDirect`、Portal `reduced-motion` 与桌面 `OsShell`（`SPEC-V6-04-R4`, `P1-3`, `FG-13`, `IC-08`）

**Files:**
- Modify: `examples/forma-workbench/src/main.rs:710-795`（及 `OsShell` 生命周期接线）
- Modify: `crates/forma-platform/src/linux/portal.rs:45-60`（及 appearance 解码函数）

**Interfaces:**
- Consumes: `PortalAppearance`、`OsShell`（托盘/热键/深链）
- Produces: `explicit_theme` 统一仲裁逻辑、Portal `reduced-motion` 可选解码（缺键返回 `None` 不伪造）、`WorkbenchApp` 桌面 `OsShell` 注册与退出清理。

**Deliverables (产物):**
- 清零 `FG-13` 与 `IC-08`
- Wayland `Workbench` 路径默认尝试 `SceneDirect`（失败回退 `CpuPixels`）

**Acceptance Criteria (`SPEC-V6-04-AC4`):**
- `cargo test -p forma-platform --features linux-portal -- portal_reduced_motion` 退出 `0`
- `cargo test -p forma-workbench -- explicit_theme os_shell_lifecycle` 退出 `0`

- [ ] **Step 1: Write failing tests**
  - 在 `linux/portal.rs` 新增 `portal_reduced_motion_decodes_known_values_and_absent_key`：断言 `"reduced-motion"` 为 `1` → `Some(true)`、`0` → `Some(false)`、缺失 → `None`。
  - 在 `examples/forma-workbench/src/main.rs` 新增 `explicit_theme_blocks_os_theme_override` 与 `os_shell_lifecycle_registers_and_cleans_up`：断言 `explicit_theme = true` 时 OS 外观事件不覆盖用户主题，`Workbench` 退出时清理托盘/热键。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform --features linux-portal -- portal_reduced_motion && cargo test -p forma-workbench -- explicit_theme os_shell_lifecycle`
  - Expected: FAIL（`KEY_REDUCED_MOTION` 不存在 / `_explicit_theme` 被忽略）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `portal.rs` 新增 `KEY_REDUCED_MOTION = "reduced-motion"` 并在 appearance 解码器中处理 `ReducedMotionChanged`（缺键返 `None`）。
  - 在 `examples/forma-workbench/src/main.rs` 的 Wayland 与 GTK `run_native` 消费 `explicit_theme`（对齐 macOS/Windows `535/622` 行为），处理 `ReducedMotionChanged`/`GlassOpacityChanged`，在 Wayland 分支默认尝试 `SceneDirect` 并于失败时显式回退 `CpuPixels`；接线 `OsShell` 托盘/热键/深链启动注册、事件路由与 Drop 清理。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform --features linux-portal -- portal_reduced_motion && cargo test -p forma-workbench -- explicit_theme os_shell_lifecycle`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/linux/portal.rs examples/forma-workbench/src/main.rs`
  - `git commit -m "fix(linux): honor Workbench explicit_theme, decode portal reduced-motion, and wire desktop OsShell"`

---

### Task 5: Win32 WebView2 决议 ADR、`IFileOpenDialog`/DWM/托盘/TSF 与活体 UIA 探测（`SPEC-V6-04-R5`, `P1-3`, `FG-04`, `PG-09`）

**Files:**
- Create: `docs/adr/ADR-030-WIN32-WEBVIEW2-SCOPE.md`
- Modify: `crates/forma-platform/src/win32/ffi.rs:3915-3955,5785-5815,7700-7760`
- Modify: `crates/forma-platform/src/win32/{surface,decode}.rs`
- Modify: `crates/forma-cli/tests/live_ax_attach_e2e.rs:400-440`

**Interfaces:**
- Consumes: `ADR-025`（混合宿主契约）、`LiveAxBridge`、`NamedPipeStream`
- Produces: Win32 WebView2 决议（方案 A 真实 `ICoreWebView2Controller` 或方案 B 收敛声明为 `HWND + DirectComposition` 并移除裸 `LoadLibraryW`+`FreeLibrary` 探测）、`IFileOpenDialog` 打开对话框、带错误传播的 `DwmExtendFrameIntoClientArea`、托盘 `HICON`+`HMENU` 加速键+`hwnd==0` 守护、真实 TSF `ts_get_text_ext`/`ts_get_acp_from_point`、Win32 活体 UIA `IRawElementProviderSimple` 探测。

**Deliverables (产物):**
- `ADR-030-WIN32-WEBVIEW2-SCOPE.md`（清零 `FG-04`）
- Win32 原生对话框/DWM/托盘/热键/TSF 升级与 `live_ax_attach_e2e.rs` 活体 UIA 探测（`PG-09`）

**Acceptance Criteria (`SPEC-V6-04-AC5`):**
- `win32/ffi.rs` 不再存在无函数指针留存的裸 `WebView2Loader.dll` 探测
- `windows-latest` 上 `cargo test -p forma-platform -- win32_dialog_ifileopendialog win32_dwm_backdrop_error win32_tray_hotkey_guard win32_tsf_geometry` 与 `cargo test -p forma-cli --test live_ax_attach_e2e` 退出 `0`

- [ ] **Step 1: Author `ADR-030-WIN32-WEBVIEW2-SCOPE.md` (decision gate before editing `win32/ffi.rs`)**
  - 记录方案 A（完整 `ICoreWebView2Controller` 封装与运行时缺失回退）vs 方案 B（诚实收敛为 `HWND + DirectComposition`，移除误导探测），锁定实施分支。
- [ ] **Step 2: Write failing tests**
  - 在 `win32/decode.rs` / `win32/surface.rs` 新增 `win32_dialog_ifileopendialog`、`win32_dwm_backdrop_error`（DWM 失败必须返 `Err` 不吞错）、`win32_tray_hotkey_guard`（`hwnd == 0` 拒绝注册返回明确错误，加速键表解析正确）、`win32_tsf_geometry`（基于非空排版矩形返回真实边界框与字符索引而非 1px / `0`）。
  - 在 `crates/forma-cli/tests/live_ax_attach_e2e.rs` `#[cfg(windows)]` 分支补充 `IRawElementProviderSimple` 查询与 `Invoke` 断言。
- [ ] **Step 3: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- win32_dwm_backdrop_error win32_tray_hotkey_guard win32_tsf_geometry`（`windows-latest`）
  - Expected: FAIL。
- [ ] **Step 4: Implement minimal changes**
  - 按 `ADR-030` 执行 WebView2 分支（去除裸探测后 `FreeLibrary` 假象）；用 COM `IFileOpenDialog` 替代 `GetOpenFileNameW`（注意 `CoInitializeEx`/RAII `Release` 与 `// SAFETY:`）；接通 `DwmExtendFrameIntoClientArea` 并传播错误；托盘解码 `HICON`、构建 `HMENU` 加速键并守护 `hwnd == 0`；将 `ts_get_text_ext` 与 `ts_get_acp_from_point` 接至真实排版快照。
  - 在 `live_ax_attach_e2e.rs` 添加 Windows UIA `IRawElementProviderSimple` 探测与 `Invoke` 断言。
- [ ] **Step 5: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform -- win32_dialog_ifileopendialog win32_dwm_backdrop_error win32_tray_hotkey_guard win32_tsf_geometry && cargo test -p forma-cli --test live_ax_attach_e2e`（`windows-latest`；非 Windows 宿主仅做 `cargo check --target x86_64-pc-windows-gnu` 并标注 `PENDING-CI-WINDOWS`）。
- [ ] **Step 6: Commit**
  - `git add docs/adr/ADR-030-WIN32-WEBVIEW2-SCOPE.md crates/forma-platform/src/win32/ crates/forma-cli/tests/live_ax_attach_e2e.rs`
  - `git commit -m "feat(win32): resolve WebView2 ADR, upgrade IFileOpenDialog/DWM/tray/TSF, and add live UIA probe"`

---

### Task 6: 跨 7 个非 Web 平台 `OsShell` 权限/深链契约与 Wave 51 验收日志（`SPEC-V6-04-R6`, `P1-6`, `IC-10`, `PG-11`, `PG-09`）

**Files:**
- Modify: `crates/forma-platform/src/shell.rs:470-505`
- Modify: `crates/forma-platform/src/{macos,win32,linux,android,ios,harmonyos}/surface.rs`（权限与深链分发实现）
- Create: `docs/acceptance/wave-51-shell-themes-a11y-log.md`

**Interfaces:**
- Consumes: `OsShell::{query_permission, request_permission}`, `PermissionKind`, `PermissionStatus`, `ShellEvent`
- Produces: 7 个非 Web 平台统一权限状态查询/请求与深链 URI 事件契约（严禁假 `Granted`）及非桌面活体附着（OHOS/Web/Android/iOS）路线图。

**Deliverables (产物):**
- 清零 `IC-10` 与 `PG-11`（7 个非 Web 平台统一接口与分层验证状态）
- Wave 51 验收日志（含托管 CI 与硬件依赖清单、非桌面活体附着路线图）

**Acceptance Criteria (`SPEC-V6-04-AC6`, `SPEC-V6-04-AC7`):**
- `cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch` 退出 `0`
- 全仓验证门禁退出 `0`

- [ ] **Step 1: Write failing tests**
  - 在 `crates/forma-platform/src/shell.rs`（或集成测试）新增 `os_shell_permission_query_honest_across_7_platforms` 与 `os_shell_deeplink_dispatch_parses_uri_scheme`：断言 7 端均显式覆盖/路由权限查询（无假 `Granted`）与合法/非法深链 URI 解析（拒空串与越界控制字符）。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch`
  - Expected: FAIL（`query_permission` 全仓 0 实现 / 深链分发未接线）。
- [ ] **Step 3: Implement minimal changes**
  - 为 macOS（`UNUserNotificationCenter` 等 + `application:openURLs:`）、Windows（WinRT 权限探测/诚实 `CapabilityDenied` + 协议激活）、Linux（`linux-portal` D-Bus 查询 + desktop URI）、Android/iOS/OHOS-PC/OHOS-Mobile（宿主回调桥 + `onNewIntent`/`openURLContexts`/`onNewWant` 深链分发）补齐 `query_permission`/`request_permission`/深链路由；明确标记真机弹窗为硬件门。
- [ ] **Step 4: Run tests + full Wave Exit Gate & write acceptance log**
  - Run: `cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch`
  - Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && test $(wc -m < AGENTS.md) -le 3000`
  - 在 `docs/acceptance/wave-51-shell-themes-a11y-log.md` 记录实跑输出、托管 CI vs 硬件依赖矩阵，以及 OHOS/Web/Android/iOS `LiveAxBridge`/`forma-inspect` 附着演进路线图。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/shell.rs crates/forma-platform/src/macos/surface.rs crates/forma-platform/src/win32/surface.rs crates/forma-platform/src/linux/surface.rs crates/forma-platform/src/android/surface.rs crates/forma-platform/src/ios/surface.rs crates/forma-platform/src/harmonyos/surface.rs docs/acceptance/wave-51-shell-themes-a11y-log.md`
  - `git commit -m "feat(shell): unify OsShell permissions and deep-link contracts across 7 non-Web platforms"`
