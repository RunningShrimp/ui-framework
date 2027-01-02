# SPEC-V6-04: 桌面与移动端壳集成、主题联动、活体 UIA 与跨端 `OsShell`

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 51（`P1-3` / `P1-6`）  
> **代码基线**：`main` `c6825fc` / `dev` `dc62f18`  
> **所属 Crate / 宿主**：`crates/forma-platform`（`macos`/`ios`/`android`/`linux`/`win32`/`shell`）· `bindings/forma-uniffi` · `examples/forma-ios-host` · `examples/android-e2e` · `examples/forma-workbench` · `crates/forma-cli` · `scripts/build-ios-xcframework.sh`  
> **追踪审计项**：`P1-3`, `P1-6`, `FG-03`, `FG-04`, `FG-07`, `FG-09`, `FG-13`, `FG-15`, `IC-05`, `IC-06`, `IC-08`, `IC-10`, `PG-09`, `PG-11`, `T3-10`（macOS `L1-FakeGreen`）, `T4-06`（iOS XCFramework 体积门禁）  
> **关联文档**：[ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md) · [SPEC-V5-05](../v5/SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md)

---

## 1. 上下文与基线证据（Grounded at `main c6825fc` / `dev dc62f18`）

第三轮终审中，除鸿蒙外的 6 端虽已全部达成 `L2`，但仍遗留 `T3-10` macOS `L1-FakeGreen`（`FG-03`）、4 项 `medium` 级假绿（`FG-04`/`FG-07`/`FG-09`/`FG-13`/`FG-15` 共 5 项）、4 项高性价比空转能力（`IC-05`/`IC-06`/`IC-08`/`IC-10`）、以及跨端 `OsShell`（`PG-11`）、活体 UIA（`PG-09`）与 iOS 包体门禁（`T4-06`）断层。基线约束：`forma-kernel = 11,693 < 15,000` LOC，`11` 个核心 crate，`AGENTS.md = 2,841 <= 3,000` 字符，零未登记新 crate。

关键源码锚点：

- **macOS（`FG-03` / `T3-10` `L1-FakeGreen`, `FG-07`）**：
  - `crates/forma-platform/src/macos/ffi.rs:1940-1956`：`create_status_item` 仅调用 `setTitle` 与 `setToolTip`，零 `NSImage` 图标、零 `NSMenu`、零 target/action 点击回调或事件发射。
  - `crates/forma-platform/src/macos/surface.rs:547-553`：`effect.setFrame(appkit_rect(region, w.height))` 仅在 `apply_backdrop_to_window` 调一次，窗口缩放不更新。
  - `crates/forma-platform/src/macos/ffi.rs:1866-1872`：`!spec.decorations` 仅设 `FullSizeContentView` 并隐藏标题，未隐藏红黄绿 `standardWindowButtons`。
  - `NSTextInputClient` 的 `attributedSubstringForProposedRange` 恒 `null`、`validAttributesForMarkedText` 为空数组、忽略 `replacement_range`；`NSAccessibility` 缺语义关系投射；`macos/surface.rs:1734` 仅实现 `Notifications` 权限请求且无 `query_permission`。
- **iOS（`FG-09`, `IC-05`, `T4-06`）**：
  - `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift:406-412`：已监听 `UITraitUserInterfaceStyle`、`UITraitAccessibilityContrast` 与 `isReduceMotionEnabled`，但整个 `Sources/` 目录零处调用 `setTheme`。
  - `bindings/forma-uniffi/src/types.rs:490` 与 `session.rs:295-297,986`：`FfiThemeMode` 仅含 `Light`/`Dark`/`HighContrast`，丢失 `Dark+HighContrast` 组合与 `reduced_motion`。
  - `UIAccessibilityCustomAction` 回调恒返 `false`；`UITextInput` `baseWritingDirection` 硬编码 `.natural`、`characterRange(at:)` 活体快照恒 `nil`。
  - `scripts/build-ios-xcframework.sh:1-253`：完全缺少 XCFramework / slice 体积 JSON 报告与上限失败门禁（`T4-06 L0`）。
- **Android（`FG-15`, `IC-06`）**：
  - `examples/android-e2e/src/host.rs:737-746`：`DynamicAccentChanged(rgba)` 仅写入 `last_dynamic_accent` 从未重着色 `Theme`，`app.set_theme(...)` 遗漏 `reduced_motion`。
  - `crates/forma-platform/src/android/surface.rs:436-439`：`capabilities()` 仅报 `PRESENT_PIXELS`（和条件 `GPU_SURFACE`），漏报已实现的 `SAFE_AREA`/`IME`/`CLIPBOARD`（单测第 `650/654/659` 行甚至断言其缺失/状态不一致）。
  - Java `FormaSurfaceView.onTouchEvent` 仅传单点 `(x,y)`，丢弃 NDK 层已实现的多点/压感/倾角/滚轮/悬停；`FormaInputConnection` 缺 `updateCursorAnchorInfo`/`showSoftInput`；`FormaFoldTracker` 启动后缓存固定密度未动态更新。
- **Linux（`FG-13`, `IC-08`）**：
  - `examples/forma-workbench/src/main.rs:714,786,853`：Wayland/GTK/fallback 3 处 `run_native` 签名丢弃 `_explicit_theme: bool`（对照 macOS/Windows `535/622` 行已消费），且 Wayland 分支可默认尝试 `SceneDirect`；`crates/forma-platform/src/linux/portal.rs:47-50` 仅解码 `color-scheme` 与 `contrast`，无 `reduced-motion`。
  - `forma-workbench` 未端到端接线桌面 `OsShell` 托盘/热键/深链生命周期（`IC-08`）。
- **Win32（`FG-04`, `PG-09`, `PG-11`）**：
  - `crates/forma-platform/src/win32/ffi.rs:5788-5806`：`ensure_win32_hybrid_libs` 仅 `LoadLibraryW("WebView2Loader.dll")` → `GetProcAddress` 探测后立即 `FreeLibrary`，零 `ICoreWebView2` 嵌入。
  - `crates/forma-platform/src/win32/ffi.rs:7703,7741`：使用旧版 `GetOpenFileNameW` 而非 `IFileOpenDialog`；缺 `DwmExtendFrameIntoClientArea` 且吞掉 `set_backdrop` 错误；托盘硬编码 `IDI_APPLICATION`、`HMENU` 无加速键表、`hwnd==0` 收不到 `WM_HOTKEY`。
  - `crates/forma-platform/src/win32/ffi.rs:3917,3934`：`ts_get_acp_from_point` 恒返 `0`、`ts_get_text_ext` 仅返 1px 矩形。
  - `crates/forma-cli/tests/live_ax_attach_e2e.rs:83,404`：Windows 仅测 `NamedPipeStream` 附着，零活体 UIA `IRawElementProviderSimple` 探测。
- **跨端 `OsShell` 与权限/深链（`IC-10`, `PG-11`, `PG-09`）**：
  - `crates/forma-platform/src/shell.rs:478-489`：全仓 **0 个平台**实现 `query_permission`，仅 macOS 覆盖 `Notifications` 的 `request_permission`；深链（`F5-05`）除 Web 外其余 7 端全 `L0`；Android/iOS/OHOS 缺 `OsShell` 文件对话框/通知实现。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-04-R1（macOS 托盘/无边框毛玻璃/IME/A11y 全量补齐，`P1-3`, `FG-03`, `FG-07`, `T3-10`）**：
  - MUST 重构 `crates/forma-platform/src/macos/ffi.rs:1940-1956` 的 `create_status_item`：解码 `spec.icon` 为 `NSImage`（无图标时允许纯标题并保持安全回退）、基于 `spec.menu` 构建 `NSMenu` 并绑定 target/action 回调，单击图标/菜单项分别发射 `ShellEvent::TrayActivated` / `MenuItemTriggered`（清零 `T3-10 L1-FakeGreen`）。
  - MUST 在窗口尺寸/DPI 变更时更新 `NSVisualEffectView` frame（或绑定 `NSViewWidthSizable | NSViewHeightSizable` autoresizingMask）；在 `!spec.decorations` 分支隐藏 `NSWindowCloseButton` / `MiniaturizeButton` / `ZoomButton` 三个 `standardWindowButtons`（并在恢复边框时重新显示）。
  - MUST 完善 `NSTextInputClient` 的 `attributedSubstringForProposedRange`、`validAttributesForMarkedText`（含下划线/前景/背景属性）与 `replacement_range` 应用；MUST 在 `NSAccessibility` 投射语义关系（`labeled_by`、`controls`、`described_by` 等）与可执行 custom actions。

- **SPEC-V6-04-R2（iOS 主题透传、A11y/IME 与 XCFramework 体积门禁，`P1-3`, `P1-6`, `FG-09`, `IC-05`, `T4-06`）**：
  - MUST 扩展 `bindings/forma-uniffi`（`types.rs:490`, `session.rs:295-297,986`）支持完整 `(color_scheme, contrast_mode, reduced_motion)`（保留旧 `set_theme(FfiThemeMode)` 兼容或新增 `set_appearance` 并在 `FfiThemeMode` 补齐 `DarkHighContrast` + 单独 `set_reduced_motion`），并在 `FormaUIKitHost.swift` 的 `syncEnvironment()` 中真实调用，确保 `Dark + HighContrast + reduced_motion` 穿透到 Rust `FrameEngine`。
  - MUST 将 `UIAccessibilityCustomAction` 回调接通至 Rust 节点语义动作分发（返回真实执行布尔值而非恒 `false`）；修复 `UITextInput` 的 `baseWritingDirection`（读取真实段落方向）与 `characterRange(at:)` 活体快照查询。
  - MUST 在 `scripts/build-ios-xcframework.sh` 中增加 `--budget-bytes` / `--size-json <path>` 体积门禁：按 slice 统计字节数并写出 JSON 报告，任意 slice 超预算 MUST 以非零退出码失败（填平 `T4-06`）。

- **SPEC-V6-04-R3（Android 动态取色/减弱动效/能力位/多点与输入法，`P1-3`, `P1-6`, `FG-15`, `IC-06`）**：
  - MUST 在 `examples/android-e2e/src/host.rs:737-746` 将 `DynamicAccentChanged(rgba)` 真实重着色到活跃 `Theme` 的 primary/accent 令牌并触发重绘，且将 `reduced_motion` 透传进 `app` 外观/动效状态。
  - MUST 对齐 `AndroidSurface::capabilities()`（`crates/forma-platform/src/android/surface.rs:436`）与 `FormaActivity` JNI 实际能力（真实上报 `SAFE_AREA`/`IME`/`CLIPBOARD` 并同步更新契约测试）。
  - MUST 升级 Java `FormaSurfaceView.onTouchEvent` 将多点 `MotionEvent` 数组（`pointer_id`、`pressure`、`tilt`、`axis/scroll`、`hover`）经 JNI 完整送入 Rust；在 `FormaInputConnection` 补齐 `updateCursorAnchorInfo` 与 `showSoftInput`；在 `FormaFoldTracker` 动态读取最新 `density`（禁止启动后永久冻结）。

- **SPEC-V6-04-R4（Linux Workbench 主题仲裁、Portal `reduced-motion` 与桌面 `OsShell` 接线，`P1-3`, `FG-13`, `IC-08`）**：
  - MUST 在 `examples/forma-workbench/src/main.rs:714,786` 消费 `explicit_theme: bool`（与 macOS/Windows `535/622` 行为一致：显式主题禁止被 OS 事件覆盖），并在 Wayland 路径可用时默认尝试 `SceneDirect`（失败回退 `CpuPixels` 并记录）。
  - MUST 在 `crates/forma-platform/src/linux/portal.rs:47` 支持 `reduced-motion` key 解码（兼容 schema 不存在时返回 `None` 而不报错，不伪造默认值），并在 Workbench 中处理 `ReducedMotionChanged` / `GlassOpacityChanged`。
  - MUST 完成 Windows/Linux/macOS `forma-workbench` 对 `OsShell` 托盘、全局热键与深链生命周期的端到端接线（`IC-08`，启动注册、事件路由、退出清理无泄漏）。

- **SPEC-V6-04-R5（Win32 WebView2 决议、`IFileOpenDialog`/DWM/托盘/TSF 与活体 UIA 探测，`P1-3`, `FG-04`, `PG-09`）**：
  - **决策点与 ADR（`FG-04`）**：Win32 WebView2 须二选一并落盘 ADR 注记（推荐默认 A：若引入 `ICoreWebView2Controller` 生命周期封装须绑定子 `HWND` 并确保无运行时 DLL 时诚实回退；**或者** B：移除 `ensure_win32_hybrid_libs` 中误导性的 `WebView2Loader.dll` 探测声明，将 Win32 混合宿主范围诚实收敛为 `HWND + DirectComposition`）。严禁继续保留“探测后立即 `FreeLibrary` 却宣称支持 WebView2”的状态。
  - MUST 以 COM `IFileOpenDialog`（含文件筛选与多选，兼容 `Vista+`）替代旧版 `GetOpenFileNameW`（`win32/ffi.rs:7703`）；接通 `DwmExtendFrameIntoClientArea` 并向调用方传播 `set_backdrop` 错误（禁止静默吞错）；托盘支持自定义 `HICON` 解码（无图标时回退）、`HMENU` 加速键表与 `hwnd==0` 全局热键守护（失败返回明确错误或创建消息窗口）。
  - MUST 在 `win32/ffi.rs:3917,3934` 实现基于真实排版几何的 `ts_get_text_ext` 与 `ts_get_acp_from_point`（禁止恒返回 1px 矩形与 `0`）。
  - MUST 在 `crates/forma-cli/tests/live_ax_attach_e2e.rs` 的 `#[cfg(windows)]` 分支新增真实 UIA `IRawElementProviderSimple` 节点探测与 `Invoke` 验证（`PG-09`），同时在规格附录固化非桌面端（OHOS/Web/Android/iOS）活体附着演进路线图。

- **SPEC-V6-04-R6（跨 7 个非 Web 平台 `OsShell::query_permission` / `request_permission` 与深链契约，`P1-6`, `IC-10`, `PG-11`）**：
  - MUST 在 `crates/forma-platform/src/shell.rs:478-489` 与各平台适配器中建立统一的权限查询/请求与深链 URI 路由契约，明确区分“**托管 CI 可验证**”与“**真机/系统权限弹窗依赖**”：
    - macOS：`query_permission`（通知/相机/麦克风/定位按 OS API 诚实返回或明确 `Denied`）+ `request_permission` + `application:openURLs:` 深链转发。
    - Windows：`query_permission` / `request_permission`（WinRT `ToastNotificationManager`/`DeviceAccessInformation` 或诚实 `Unsupported`/`CapabilityDenied` 分类，禁止静默假 `Granted`）+ 自定义协议激活深链解析。
    - Linux：经 `linux-portal` D-Bus 查询/请求（无 portal/session bus 时诚实回退）+ desktop URI / argv 深链解析。
    - Android / iOS / HarmonyOS-PC / HarmonyOS-Mobile：统一通过宿主回调桥接 `query_permission` / `request_permission` / 文件对话框 / 通知 / `onNewIntent`·`scene(_:openURLContexts:)`·`onNewWant` 深链分发（托管 CI 验证 Rust 分发契约与拒权错误路径；真机弹窗交互标注诚实硬件门）。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-04-AC1**：`cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights macos_ime_substring_and_replacement macos_ax_relations` 退出 `0`（含 `ShellEvent::TrayActivated` / `MenuItemTriggered` 与红黄绿按钮显隐断言）。
- **SPEC-V6-04-AC2**：`grep -rn "setTheme\|setAppearance" examples/forma-ios-host/Sources/` 命中 `>= 1`；`swift test --package-path examples/forma-ios-host` 退出 `0` 且断言 `Dark+HighContrast+reducedMotion` 穿透与 `UIAccessibilityCustomAction` 返回真实执行结果；`bash scripts/build-ios-xcframework.sh --macos-only --debug --size-json /tmp/ios-size.json --budget-bytes 1` 以**非零退出码**失败，正常预算下退出 `0` 且 `/tmp/ios-size.json` 含各 slice 字节数。
- **SPEC-V6-04-AC3**：`cargo test -p forma-android-e2e -- dynamic_accent reduced_motion` 与 `cargo test -p forma-platform -- android::surface::tests` 退出 `0`，断言 `Theme` primary/accent 色值已更新、`reduced_motion` 生效、`AndroidSurface::capabilities()` 含 `SAFE_AREA`/`IME`/`CLIPBOARD`、Java 多点/压感/倾角/scroll/hover JNI 契约与 `FormaFoldTracker` 动态密度更新通过。
- **SPEC-V6-04-AC4**：`cargo test -p forma-platform --features linux-portal -- portal_reduced_motion` 与 `cargo test -p forma-workbench -- explicit_theme os_shell_lifecycle` 退出 `0`（Linux/macOS/Windows 均不丢弃 `explicit_theme`，且 `Workbench` 正常注册/清理托盘与热键）。
- **SPEC-V6-04-AC5**：`windows-latest` 上 `cargo test -p forma-platform -- win32_dialog_ifileopendialog win32_dwm_backdrop_error win32_tray_hotkey_guard win32_tsf_geometry` 与 `cargo test -p forma-cli --test live_ax_attach_e2e` 退出 `0`（断言真实 `IRawElementProviderSimple` 与 `Invoke` 成功，且 `win32/ffi.rs` 不再存在无函数指针留存的裸 `WebView2Loader.dll` 探测）。
- **SPEC-V6-04-AC6**：`cargo test -p forma-platform -- os_shell_permission_query os_shell_deeplink_dispatch` 退出 `0`，断言 Win/Linux/macOS/Android/iOS/OHOS-PC/OHOS-Mobile 共 7 个非 Web 平台具备明确权限状态与深链事件契约测试（区分托管 CI 与硬件依赖项，零假 `Granted`）。
- **SPEC-V6-04-AC7**：全仓门禁通过：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && test $(wc -m < AGENTS.md) -le 3000`。

---

## 4. 交付物（Deliverables）

1. macOS 完整 `NSStatusItem`、`NSVisualEffectView` 缩放、无边框交通灯显隐、`NSTextInputClient` 与 `NSAccessibility` 关系投射（`crates/forma-platform/src/macos/`）。
2. iOS `FfiThemeMode`/`set_appearance` 扩展、UIKit `setTheme` 接线、`UIAccessibilityCustomAction`/`UITextInput` 完善、`scripts/build-ios-xcframework.sh` 体积门禁。
3. Android 动态强调色/`reduced_motion`/能力位对齐/多点压感倾角滚轮悬停 JNI/`FormaInputConnection`/`FormaFoldTracker` 动态密度。
4. Linux Workbench `explicit_theme` 仲裁、Wayland `SceneDirect` 默认回退、`portal.rs` `reduced-motion` 及桌面 `OsShell` 生命周期接线。
5. Win32 WebView2 决议 ADR、`IFileOpenDialog`、`DwmExtendFrameIntoClientArea` 错误传播、托盘图标/加速键/`hwnd==0` 守护、TSF 真实几何及 `live_ax_attach_e2e.rs` 活体 UIA 探测。
6. 7 端 `OsShell` 权限查询/请求与深链路由契约 + Wave 51 验收日志 `docs/acceptance/wave-51-shell-themes-a11y-log.md`。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **不新增未登记 Cargo crate**，不修改 `forma-kernel` 零依赖与 `< 15,000` LOC 边界，所有 `unsafe` 严格隔离于平台 `ffi.rs` 并附 `// SAFETY:`（库代码零 `unwrap`/`expect`）。
- **不把 Web 端纳入 `PG-11` 本波重造**：Web `Notification`/`OsShell`、Worker 与 WASM 预算属单独 Web 专项，不混入本波。
- **不在 `ubuntu-latest` / `macos-latest` 托管 CI 上伪造 Win32 UIA、Android 真机权限弹窗或 OHOS 硬件深链结果**：非宿主 OS 的真机/UI 交互路径必须在 `platform-matrix.yml` 对应 Runner 或契约 mock 测试中明确分层标注。
- **不修改 `ADR-018`/`ADR-025`/`ADR-026` 既定常量**：如需为 Win32 WebView2 或跨端权限分类新增政策决定，仅通过新增增量 ADR 记录。
- **不覆盖 OHOS `OhosNativeWindow` / 多窗口 / `panic=unwind`**：归属 `SPEC-V6-03`（Wave 50）。
