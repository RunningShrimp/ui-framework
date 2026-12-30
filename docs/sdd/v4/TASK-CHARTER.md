# FormaUI SDD v4 总任务书（Task Charter：审计整改与超越）

> **日期**：2026-12-30 · **状态**：Approved for Execution Planning  
> **代码基线**：`HEAD` `44aef71`  
> **上游依据**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 1. 审计基线摘要（`HEAD 44aef71`）

2026-12-30 四阶段双轨背靠背独立审计 + 交叉红队终审结果如下：

- **仓库规模**：25 个 Rust crate（19 workspace + 6 独立 manifest，约 `211,547` Rust LOC 含测试），覆盖 `Windows`、`Linux`、`macOS`、`HarmonyOS-PC`、`HarmonyOS-Mobile`、`Web`、`Android`、`iOS` 8 端。
- **功能域 5×8 裁决矩阵**：40 格中 **`0` 格 `L3/L4`**、`5` 格 `L2`（`F2` 桌面三端、`F4` `macOS`、`F3` `Linux` Wayland）、**`9` 格 `L1-FakeGreen`**、`26` 格 `L1`。非桌面端全线 `<= L1`。
- **技术域 5×8 裁决矩阵**：微内核与零拷贝 Taffy 0.9 适配（`T2-03`）是唯一 **`L3 UPHELD`**（3/3，Win/Linux/macOS）；其余 `12` 条 `L3` 宣称全部 **`DOWNGRADED_TO_L2`**。
- **红队量化清单**：
  - **虚假的绿**：`28` 条（`FG-01..FG-28`，`3` Critical + `10` High + `15` Medium）。
  - **空转能力**：`54` 对（覆盖 `18` 个标准 `cross_ref_tags`）。
  - **平台断层**：`11` 条（`PC-01..PC-11`）。
  - **专项发现**：`HarmonyOS-PC` vs `HarmonyOS-Mobile` **`code_split_detected = false`**；`Linux` **`wayland_present = true` / `x11_present = false`**；CI 仅 Win/Linux/macOS 有 PR 阻塞测试，`Web` E2E 仅 cron，`Android`/`iOS`/`HarmonyOS-PC`/`HarmonyOS-Mobile` 均 `build-only`。

---

## 2. 100% 审计问题追踪矩阵（Zero-Drop Traceability）

### 2.1 路线图阶段映射（`P0-1..P2-3`）

| 路线图编号 | 阶段 | 标题 | 归属波次 | 归属 Spec | 返工成本 |
| :---: | :---: | --- | :---: | --- | :---: |
| `P0-1` | P0 止血 | CI 门禁反假绿与真机/适配器断言止血 | Wave 36 | [SPEC-V4-01](./SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md) | 极高 |
| `P0-2` | P0 止血 | GPU 设备丢失恢复、能力探测去硬编码、OHOS ABI 修复 | Wave 36 | [SPEC-V4-01](./SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md) | 极高 |
| `P0-3` | P0 止血 | 内核 `Owner::drop`、迭代脏传播、Worker 止血与原生 VSync | Wave 36 | [SPEC-V4-01](./SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md) | 极高 |
| `P0-4` | P0 止血 | Android/iOS/HarmonyOS-PC 宿主断链、分流与失面状态保全 | Wave 37 | [SPEC-V4-02](./SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md) | 高 |
| `P0-5` | P0 止血 | Win32 UIA/文件错码、Linux AT-SPI2 DBus、Web 导航 API 收敛 | Wave 37 | [SPEC-V4-02](./SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md) | 高 |
| `P1-1` | P1 补齐 | Linux `Wayland` `SceneDirect` + `X11` 双协议与零拷贝化 | Wave 38 | [SPEC-V4-03](./SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md) | 极高 |
| `P1-2` | P1 补齐 | 体积/WASM 预算、字节 LRU 淘汰、Miri/ASan/Bench CI 闭环 | Wave 38 | [SPEC-V4-03](./SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md) | 高 |
| `P1-3` | P1 补齐 | 全端输入、剪贴板/DnD、IME、富文本编辑与 i18n/RTL/字体 | Wave 39 | [SPEC-V4-04](./SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md) | 高 |
| `P1-4` | P1 补齐 | 桌面 Shell/无边框/托盘/热键/Portal、移动安全区与折叠屏 | Wave 39 | [SPEC-V4-04](./SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md) | 中–高 |
| `P1-5` | P1 补齐 | 收割 54 项空转能力、Fenwick 虚拟列表、`forma dev` RPC、`forma-inspect` 真实化 | Wave 40 | [SPEC-V4-05](./SPEC-V4-05-IDLE-CAPABILITY-HARVEST-AND-DEVEX-REALITY.md) | 中 |
| `P2-1` | P2 超越 | 8 端原生混合视图合成（NativeView/WebView/Video） | Wave 41 | [SPEC-V4-06](./SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md) | 极高 |
| `P2-2` | P2 超越 | 广色域 Display P3/HDR、单 Encoder 模糊与跨端金图矩阵 | Wave 41 | [SPEC-V4-06](./SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md) | 高 |
| `P2-3` | P2 超越 | AI 语义树 `LiveRegion` 全链路贯通与 8 端真机/模拟器矩阵 | Wave 41 | [SPEC-V4-06](./SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md) | 中–高 |

### 2.2 虚假的绿闭环映射（`FG-01..FG-28`，28/28）

| Fake Green ID | 严重度 | 平台 / 缺陷 | 归属 Spec / Req | 对应计划任务 |
| :---: | :---: | --- | :---: | --- |
| `FG-01` | critical | Web / demo `location.hash` 冒充深链 | `SPEC-V4-02-R5` | W37 Task 6 |
| `FG-02` | critical | Linux / 无 AT-SPI2 DBus 协议栈 | `SPEC-V4-02-R4` | W37 Task 5 |
| `FG-03` | high | Windows / UIA 忽略 `_pattern_id`, 拒 `unix://` | `SPEC-V4-02-R3` | W37 Task 4 |
| `FG-04` | high | macOS / VoiceOver 单测非主线程静默返回 | `SPEC-V4-01-R1` | W36 Task 1 |
| `FG-05` | high | Android / `check-android.sh` 无 NDK 静默 `exit 0` | `SPEC-V4-01-R1` | W36 Task 2 |
| `FG-06` | medium | Web / ARIA E2E 仅 `e2e-cron.yml` 定时跑 | `SPEC-V4-01-R1` | W36 Task 2 |
| `FG-07` | critical | Linux / Wayland 拒 `SceneDirect` | `SPEC-V4-03-R1` | W38 Task 1 |
| `FG-08` | high | Windows / `supports_scene_direct` 硬编码 + CI 跳 GPU | `SPEC-V4-01-R1`, `R2` | W36 Task 2, 3 |
| `FG-09` | high | macOS / 14 处 `SKIPPED (no GPU adapter)` | `SPEC-V4-01-R1` | W36 Task 1 |
| `FG-10` | high | HarmonyOS-Mobile / `probe_vulkan_ohos_surface` 恒 `Err` | `SPEC-V4-01-R2`, `SPEC-V4-03-R3` | W36 Task 4, W38 Task 4 |
| `FG-11` | high | Android / `supports_scene_direct` 硬编码 `gpu_available: true` | `SPEC-V4-01-R2` | W36 Task 3 |
| `FG-12` | medium | Linux / CI 未编译测试 `gtk-ffi` | `SPEC-V4-01-R1` | W36 Task 2 |
| `FG-13` | medium | Windows / CI 跳过 GPU 失面恢复测试 | `SPEC-V4-01-R1`, `R2` | W36 Task 2, 3 |
| `FG-14` | medium | iOS / CI 仅 macOS 宿主 `swift test` 无模拟器 | `SPEC-V4-02-R1`, `SPEC-V4-06-R5` | W37 Task 1, W41 Task 6 |
| `FG-15` | medium | Windows / 无 `DwmFlush` / DXGI VSync | `SPEC-V4-01-R4` | W36 Task 7 |
| `FG-16` | medium | macOS / 无 `CVDisplayLink` / `CADisplayLink` | `SPEC-V4-01-R4` | W36 Task 7 |
| `FG-17` | high | HarmonyOS-PC / 无 `OH_NativeVSync` | `SPEC-V4-01-R4` | W36 Task 7 |
| `FG-18` | high | HarmonyOS-Mobile / 无 `OH_NativeVSync` | `SPEC-V4-01-R4` | W36 Task 7 |
| `FG-19` | medium | Web / `ComputePool` `wasm32` 静默失活, `elapsed=0` | `SPEC-V4-01-R3`, `R4` | W36 Task 6 |
| `FG-20` | high | Linux / Wayland 无 GPU 零拷贝路径 | `SPEC-V4-03-R1` | W38 Task 1 |
| `FG-21` | medium | Web / `WebGpuCanvasTarget` 恒退回 `Canvas2d` | `SPEC-V4-03-R3` | W38 Task 3 |
| `FG-22` | medium | Web / 无 GPU 字形图集仅 CPU `ImageData` | `SPEC-V4-03-R3` | W38 Task 3 |
| `FG-23` | medium | macOS / `test_clipboard` 内存 mock 绕过 `NSPasteboard` | `SPEC-V4-01-R1` | W36 Task 1 |
| `FG-24` | medium | Windows / `test_clipboard` 内存 mock 绕过 `OpenClipboard` | `SPEC-V4-01-R1` | W36 Task 1 |
| `FG-25` | medium | Windows / 缺 `--matrix-dlp` / 拒 `unix://` / 跳 GPU | `SPEC-V4-01-R1`, `SPEC-V4-02-R3` | W36 Task 2, W37 Task 4 |
| `FG-26` | medium | Linux / 缺 `gtk-ffi` / GPU 静默跳 / cron E2E | `SPEC-V4-01-R1` | W36 Task 1, 2 |
| `FG-27` | medium | macOS / 7 单测静默跳 / 只读冒烟 / 缺 `--matrix-dlp` | `SPEC-V4-01-R1`, `SPEC-V4-06-R4` | W36 Task 1, 2, W41 Task 5 |
| `FG-28` | medium | Windows / `GetOpenFileNameW` 未查 `CommDlgExtendedError()` | `SPEC-V4-02-R3` | W37 Task 4 |

### 2.3 平台断层闭环映射（`PC-01..PC-11`，11/11）

| Cliff ID | 跨轨锚点 | 归属 Spec | 说明 |
| :---: | --- | :---: | --- |
| `PC-01` | `gpu_backend_fallback_rendergraph` | `SPEC-V4-01`, `SPEC-V4-03` | Wayland/X11/OHOS/Web `SceneDirect` 断层补齐 |
| `PC-02` | `a11y_semantic_tree_ai` | `SPEC-V4-02`, `SPEC-V4-06` | Linux AT-SPI2 / Win UIA Pattern / OHOS / iOS 读屏桥贯通 |
| `PC-03` | `os_shell_tray_menu_hotkey` | `SPEC-V4-04` | 托盘、原生菜单与全局热键跨端补齐 |
| `PC-04` | `clipboard_drag_drop` | `SPEC-V4-04` | 跨应用拖拽、文件拖放与富文本/图片剪贴板 |
| `PC-05` | `system_dialogs_notif_perm_deeplink` | `SPEC-V4-02`, `SPEC-V4-04` | 保存对话框、Portal、通知、权限与统一 `Router`/深链 |
| `PC-06` | `mobile_safe_area_foldable` | `SPEC-V4-02`, `SPEC-V4-04` | Android/OHOS/iOS 真实安全区与折叠屏姿态注入根布局 |
| `PC-07` | `theme_dark_mode_tokens` | `SPEC-V4-05` | Linux Portal、OHOS PC `deviceType`、Android 高对比监听 |
| `PC-08` | `ime_composition_preedit` | `SPEC-V4-02`, `SPEC-V4-04` | XIM、OHOS IMEKit、Web 光标锚定、macOS/iOS 选择器与矩形 |
| `PC-09` | `input_multimodal_pointer_key` | `SPEC-V4-02`, `SPEC-V4-04` | OHOS-PC 键鼠滚轮、Linux X11 输入、`NativeEvent` 完整字段 |
| `PC-10` | `frameless_titlebar_backdrop` | `SPEC-V4-02`, `SPEC-V4-04` | OHOS-PC 真实窗饰 FFI、`WindowChromeSpec` 拖拽区/CSD/DWM |
| `PC-11` | `animation_vsync_interrupt` | `SPEC-V4-01`, `SPEC-V4-02` | macOS/Windows/OHOS 补齐原生 VSync；iOS ProMotion 120Hz |

### 2.4 全部 54 对空转能力映射（18 个标准 `cross_ref_tags`，18/18）

| 空转锚点（`cross_ref_tag`） | 涉及端数 | 前置底座波次 | 收割波次 / Spec |
| --- | :---: | :---: | :---: |
| `layout_solver_flex_grid` | 4 | — (`T2-03` 已 `UPHELD`) | W40 / `SPEC-V4-05-R1` |
| `widget_catalog_state` | 4 | — | W40 / `SPEC-V4-05-R1`, `R2` |
| `virtual_scroll_large_list` | 5 | — | W40 / `SPEC-V4-05-R1`, `R3` |
| `rich_text_editing_selection` | 4 | W39 | W40 / `SPEC-V4-05-R1` |
| `focus_navigation_routing` | 2 | W39 | W40 / `SPEC-V4-05-R1` |
| `perf_memory_zerocopy_footprint` | 5 | W38 | W40 / `SPEC-V4-05-R1`, `R5` |
| `a11y_semantic_tree_ai` | 3 | W37 | W40 / `SPEC-V4-05-R1` |
| `theme_dark_mode_tokens` | 5 | W37 | W40 / `SPEC-V4-05-R1` |
| `glyph_atlas_subpixel_render` | 4 | W38 | W40 / `SPEC-V4-05-R1` |
| `text_shaping_complex_scripts` | 4 | W39 | W40 / `SPEC-V4-05-R1` |
| `ime_composition_preedit` | 2 | W37, W39 | W40 / `SPEC-V4-05-R1` |
| `input_multimodal_pointer_key` | 2 | W37, W39 | W40 / `SPEC-V4-05-R1` |
| `multi_window_lifecycle` | 2 | W37 | W40 / `SPEC-V4-05-R1` |
| `frameless_titlebar_backdrop` | 1 | W38 | W40 / `SPEC-V4-05-R1` |
| `heterogeneous_dpi_scaling` | 1 | W37 | W40 / `SPEC-V4-05-R1` |
| `devex_hotreload_inspector_ci` | 1 | W36 | W40 / `SPEC-V4-05-R1`, `R4`, `R5` |
| `gpu_backend_fallback_rendergraph` | 4 | W36, W38 | W40 / `SPEC-V4-05-R1` |
| `surface_loss_hal_ffi` | 1 | W36 *(终审注：Web 零 `webglcontextlost`，需 W36 先补真实 listener)* | W40 / `SPEC-V4-05-R1` |

*(合计：`4+4+5+4+2+5+3+5+4+4+2+2+2+1+1+1+4+1 = 54` 对，零遗漏。)*

---

## 3. 30 工作包 WBS 总表（Waves 36–41）

| 工作包 | 波次 | 规格 / 需求 | 目标路径 | 依赖 | 交付产物 | 机检退出证据 |
| --- | :---: | --- | --- | :---: | --- | --- |
| `W36-WP1` | W36 | `V4-01-R1` | `forma-render/src/gpu*.rs`, `forma-platform/src/{macos,win32}/` | `44aef71` | 清除静默 skip/mock | grep `SKIPPED`/`MainThreadMarker`/`test_clipboard` == `0` |
| `W36-WP2` | W36 | `V4-01-R1` | `.github/workflows/{ci,e2e-cron}.yml`, `scripts/check-android.sh` | `W36-WP1` | PR 阻塞 CI 门禁 | 零 `continue-on-error`；无 NDK `exit != 0` |
| `W36-WP3` | W36 | `V4-01-R2` | `forma-render/src/gpu_window.rs`, `forma-platform/src/{win32,macos,android,ios,web}/` | `W36-WP1` | 真探测 + 设备丢失重建 | grep `gpu_available: true` == `0`；失面单测通过 |
| `W36-WP4` | W36 | `V4-01-R2` | `bindings/forma-ohos-napi/`, `forma-platform/src/harmonyos/` | `W36-WP3` | ABI 符号 + `AbortBuffer` + 真 NAPI feature | `dlsym forma_ohos_abi_version` 绿 |
| `W36-WP5` | W36 | `V4-01-R3` | `forma-kernel/src/reactive.rs` | `44aef71` | `Owner::drop` + 迭代传播 + O(1)/O(N) undo | 100k Memo 链零溢出；drop 后槽位 == `0` |
| `W36-WP6` | W36 | `V4-01-R3`, `R4` | `forma-runtime/src/{host,compute}.rs`, `packages/forma-ts/` | `W36-WP5` | `ComputePool` `wasm32` 错误/Worker；真帧耗时；去 `flushRx` O(N·R) | `elapsed_in_frame_ns > 0`；wasm 提交返回显式结果 |
| `W36-WP7` | W36 | `V4-01-R4` | `forma-platform/src/{win32,macos,harmonyos}/surface.rs` | `W36-WP6` | 原生 VSync 驱动接线 | 120Hz 节拍测试误差断言通过 |
| `W37-WP1` | W37 | `V4-02-R1` | `examples/forma-ios-host/` | `W36-WP7` | SwiftPM 依赖 `FormaUniffi`/`IosSurface` + 几何/ProMotion | `swift test` + Simulator CI 脚本绿 |
| `W37-WP2` | W37 | `V4-02-R2` | `forma-platform/src/harmonyos/`, `examples/forma-ohos-host/` | `W36-WP4` | PC/Mobile 分流 + 键鼠滚轮 + `OH_WindowManager`/`UDMF` | `Pc2In1 != Mobile` 能力断言 + 原生符号命中 |
| `W37-WP3` | W37 | `V4-02-R2` | `examples/android-e2e/`, `forma-platform/src/{android,harmonyos}/` | `W37-WP2` | `SessionStateSnapshot` + 去半缩放 + Back 弹栈 | 失面重建状态一致；buffer == `viewport * dpr` |
| `W37-WP4` | W37 | `V4-02-R3` | `forma-platform/src/win32/ffi.rs`, `forma-ax/src/attach.rs` | `W36-WP1` | `CommDlgExtendedError` + UIA Pattern + `catch_unwind` + named-pipe | 静态检查与 Win32 单测错误码/Pattern 绿 |
| `W37-WP5` | W37 | `V4-02-R4` | `forma-platform/src/linux/atspi_dbus.rs` | `W36-WP2` | 最小可用 AT-SPI2 DBus 服务 | `dbus-send`/协议测试读出 Role+Name 并 Invoke |
| `W37-WP6` | W37 | `V4-02-R5` | `forma-platform/src/web/navigation.rs`, `examples/forma-shell-web-demo/` | `W36-WP2` | 统一 Web `NavigationHost`（移除 demo hash 硬编码） | demo 零独立 `location.hash` 状态机 |
| `W38-WP1` | W38 | `V4-03-R1` | `forma-platform/src/linux/wayland/`, `forma-render/src/gpu_window.rs` | `W37-WP5` | Wayland `SceneDirect` + 分数缩放 + 去死备份 `pixels` | `weston`/`cage` 冒烟 `wl_shm` 写入 == `0` |
| `W38-WP2` | W38 | `V4-03-R2` | `forma-platform/src/linux/x11/` | `W38-WP1` | 独立 X11/XCB + Vulkan + XIM + Xdnd 后端 | `Xvfb` 首帧与 resize 测试通过 |
| `W38-WP3` | W38 | `V4-03-R3` | `forma-platform/src/web/canvas.rs`, `forma-render/Cargo.toml` | `W37-WP6` | 真 WebGPU/WebGL2 路径与去 2x 拉伸 | CDP E2E 断言非硬编码 `Canvas2d` |
| `W38-WP4` | W38 | `V4-03-R3` | `forma-platform/src/harmonyos/ffi.rs` | `W37-WP2` | 真 `VK_OHOS_SURFACE` 动态探测 + damage Region | 无硬编码恒 `Err`；damage 测试绿 |
| `W38-WP5` | W38 | `V4-03-R4` | `bindings/*/Cargo.toml`, `examples/forma-shell-web-demo/`, `.github/workflows/ci.yml` | `W38-WP3` | release profile + 剥离 `png` + `wasm-opt -Oz` 门禁 | WASM+glue `gz9 <= 1,258,291 B`；`.so <= 2,500,000 B` |
| `W38-WP6` | W38 | `V4-03-R5` | `forma-render/`, `forma-text/`, `.github/workflows/ci.yml` | `W38-WP5` | 字节 LRU 缓存 + Miri/ASan/Bench CI | `cargo miri test -p forma-kernel`；1000 帧增速 `<= 1%` |
| `W39-WP1` | W39 | `V4-04-R1` | `forma-kernel/src/events.rs`, `forma-runtime/src/input.rs` | `W37-WP3` | 完整 `NativeEvent` + `GestureArena::set_viewport` + OS 光标 | 多点/修饰键/笔压/边缘手势单测绿 |
| `W39-WP2` | W39 | `V4-04-R2` | `forma-platform/src/{win32,macos,linux,web,android,ios,harmonyos}/` | `W39-WP1` | 跨应用 DnD/文件拖放与 HTML/图片剪贴板 | 契约往返测试全绿 |
| `W39-WP3` | W39 | `V4-04-R3` | `forma-runtime/src/text_edit.rs`, `forma-text/`, `forma-platform/src/{web,macos}/` | `W39-WP1` | 复制粘贴/撤销/选区/`RichEditor` 多行/富省略/Web 锚定/macOS IME 选择器 | 编辑与 IME 坐标测试绿 |
| `W39-WP4` | W39 | `V4-04-R4` | `forma-text/`, `forma-layout/`, `forma-design/`, `forma-platform/` | `W39-WP3` | OS Locale + Fluent 复数 + Taffy RTL 镜像 + CJK/Arabic/Emoji 字体 | 黄金集 tofu == `0`；`ar-SA` 主轴坐标翻转 |
| `W39-WP5` | W39 | `V4-04-R5` | `forma-platform/`, `forma-runtime/`, `forma-rust-dsl/` | `W37-WP3` | `WindowChromeSpec`/Popup/托盘/热键/Portal/通知/权限/`Router`/安全区折叠屏 | `inset` 误差 `<= 1 px`；`platform_capabilities_never_fake_ok` |
| `W40-WP1` | W40 | `V4-05-R1` | `forma-rust-dsl/`, `examples/{android-e2e,forma-ios-host,forma-ohos-host,forma-shell-web-demo}/` | `W38`, `W39` | 收割 18 锚点 54 对空转能力到宿主契约包 | 54/54 追踪检查单通过 |
| `W40-WP2` | W40 | `V4-05-R2` | `packages/forma-ts/`, `tests/parity/` | `W40-WP1` | `Forma-TS` 目录对齐 `forma-rust-dsl` | 导出清单差集 == `0` |
| `W40-WP3` | W40 | `V4-05-R3` | `forma-runtime/src/collections.rs` | `W40-WP1` | Fenwick 树 `O(log N)` 变高索引 + 节点复用 + `sticky_header` | 100k 变高单帧滚动 `<= 1.0 ms` |
| `W40-WP4` | W40 | `V4-05-R4` | `forma-cli/src/dev.rs`, `forma-runtime-ts/` | `W40-WP2` | 有状态热重载 RPC 接线 `TsRuntime::reload_script` | 重载前后 PID 不变且 Signal 值保留 |
| `W40-WP5` | W40 | `V4-05-R5` | `apps/forma-inspect/` | `W40-WP4` | 真实 `frame_ms`、`gpu_bytes`、`overlay_pane`、`since_gen`、火焰图 | 零硬编码 `2.1`/`null`；动态负载测试绿 |
| `W41-WP1` | W41 | `V4-06-R1` | `forma-kernel/src/extension.rs`, `forma-render/`, `forma-platform/` | `W40` | 统一 `NativeViewSlot` 8 端混合视图合成与事件穿透 | 遮挡/透出命中测试通过；零 CPU 回读 |
| `W41-WP2` | W41 | `V4-06-R2` | `forma-render/src/gpu.rs`, `forma-design/` | `W41-WP1` | Display P3/HDR `Rgba16Float`、单 Encoder 脏区/嵌套模糊 | 1000 帧单帧 `CommandEncoder == 1`；P3 枚举绿 |
| `W41-WP3` | W41 | `V4-06-R3` | `forma-render/`, `forma-cli/`, `tests/goldens/` | `W41-WP2` | 确定性图集 + 跨 GPU/CPU 金图矩阵 | `max_channel_diff <= 2` 且 `SSIM >= 0.995` |
| `W41-WP4` | W41 | `V4-06-R4` | `forma-kernel/src/accesskit.rs`, `forma-ax/`, `scripts/e2e-governance-smoke.sh` | `W40-WP5` | `LiveRegion`/`AxRelation`/`agent_actions` 全链路 + HITL 端到端冒烟 | 8 端 `@eN` 真实动作校验通过 |
| `W41-WP5` | W41 | `V4-06-R5` | `.github/workflows/`, `docs/acceptance/` | `W41-WP3`, `W41-WP4` | 8 端真机/模拟器矩阵与 `L3`/`L4` 复审证据归档 | 8 端非 mock 报告全绿并触发复审 |

---

## 4. 里程碑与退出门槛（M1–M3）

| 里程碑 | 覆盖波次 | 核心目标 | 量化退出门槛 |
| --- | :---: | --- | --- |
| **M1（止血清零）** | W36–W37 | 消灭全部 `P0` 假绿、失面暗伤、断链宿主与吞错 | `FG-01..06,08..19,23..28` 清零；零静默 GPU/macOS skip；OHOS PC/Mobile 真实分流；Win32 UIA/Linux DBus 实测通过 |
| **M2（八端齐平）** | W38–W40 | 零拷贝、双协议、体积达标、输入/i18n/Shell 与 54 空转收割 | `FG-07,20..22` 清零；Wayland `SceneDirect` + X11 可用；WASM+glue `<= 1.2 MiB`、NAPI `<= 2.4 MiB`；`Forma-TS` 差集 `0`；100k 列表 `<= 1.0 ms` |
| **M3（代差超越）** | W41 | 混合嵌入、HDR/金图、AI 语义树与 8 端真机矩阵 | 8 端 `NativeViewSlot` 零回读合成；跨后端金图 `SSIM >= 0.995`；8 端 `@eN` 真机闭环；重跑 4 阶段审计冲刺 `L3/L4` |

---

## 5. 硬性预算与红线表（Budgets & Redlines）

| 类别 | 红线 / 预算阈值 | 机检方式 |
| --- | --- | --- |
| 核心 crate 拓扑 | 严格锁定 **`11`** 个（`ADR-018`）；`forma-kernel`/`forma-design` `no_std + alloc` 零外依 | `forma-cli arch-lint` + `--no-default-features` |
| 零假绿纪律 | `SKIPPED (no GPU adapter)`、`MainThreadMarker` 静默 return、`gpu_available: true` 硬编码命中 == **`0`** | `rg` 阻塞 CI 门禁 |
| Web 包体 | `wasm-opt -Oz` 后 `forma_shell_web_demo.wasm` + glue `gzip-9 <= 1,258,291 B`（1.2 MiB） | `scripts/check-web-e2e.sh`（PR 阻塞） |
| 鸿蒙 NAPI 包体 | `libforma_ohos_napi.so` stripped `<= 2,500,000 B`（2.4 MiB） | `wc -c` CI 断言 |
| 内核复杂度与内存 | 100k 链式 `Memo` 零栈溢出；drop 未 dispose `Owner` 后槽位 == `0`；1000 帧稳态堆/显存增速 `<= 1%` | 压测单测 + Miri/ASan CI |
| 虚拟列表性能 | 100k 变高条目单帧滚动耗时 `<= 1.0 ms` | `forma bench` JSON 断言 |
| 渲染与金图一致性 | 跨后端 `max_channel_diff <= 2` 且 `SSIM >= 0.995`；模糊帧 `CommandEncoder == 1` | `forma capture --check` |
| 安全与契约 | `unsafe_code = deny`（仅单点 FFI/`gpu_window.rs`）；零库代码 `unwrap`/`expect`；`AGENTS.md <= 3000` 字符 | `clippy -D warnings` + `wc -m` |

---

## 6. 风险登记册与回退策略（Risk Register）

| ID | 风险 | 概率 | 影响 | 缓解与回退策略 |
| --- | --- | :---: | :---: | --- |
| `RSK-V4-01` | Windows/Linux 云端 CI Runner 无硬件 GPU 导致移除 `SKIPPED` 后红灯 | 高 | 高 | 启用 WARP（Windows）/ Lavapipe（Linux）软件 Vulkan/DX12 适配器并显式记录适配器名，禁止静默返回空 `()` |
| `RSK-V4-02` | `wayland-client 0.31` 零 `unsafe` 限制无法直接提取 `wl_display`/`wl_surface` 指针 | 高 | 高 | 仅在 `crates/forma-platform/src/linux/wayland/ffi.rs`（或 `gpu_window.rs`）单点豁免 `unsafe`，附 `// SAFETY:` 并走 `ADR-018` 白名单审查 |
| `RSK-V4-03` | X11/XCB 开发库与 `Xvfb` 依赖增大 CI 镜像或拖慢构建 | 中 | 中 | `linux-x11` 置于独立 Cargo feature，CI 仅在 Linux job 中安装最小 `libxcb`/`Xvfb` |
| `RSK-V4-04` | HarmonyOS NEXT PC `2in1` 模拟器或 AGC 凭据在外部 CI 不可用 | 高 | 高 | 区分 `unit-with-capi-symbols`、`headless-emulator` 与 `physical-device` 三级门禁，缺设备端明确保持 `Preview`，严禁伪造 ✅ |
| `RSK-V4-05` | 剥离 `png` 依赖与启用 `wasm-opt -Oz` 后仍略超 `1.2 MiB` | 中 | 中 | 同步审视内嵌字体子集与 `forma-rust-dsl` feature 裁剪，将 Demo 字体改按需加载 |
| `RSK-V4-06` | `glifo 0.6.0` ±1-LSB 图集打包漂移导致跨平台金图误报 | 中 | 中 | 固定图集分配顺序/每图集冷启动或锁定确定性排序；若上游限制未解，暂时记录精确容差并在 W41 升级或替代 |
| `RSK-V4-07` | 引入 `Fluent`/非拉丁/Emoji 字体膨胀仓库或移动端包体 | 高 | 中 | 字体资产走可选 feature 与外部资源包（不默认塞进核心 wasm / NAPI `.so`） |
| `RSK-V4-08` | 8 端混合视图 `NativeViewSlot` 引发跨层生命周期/线程死锁 | 中 | 高 | 先冻结单一 `HybridSurfaceHandle` 代际句柄契约与丢帧回退，每端独立 PR 逐步接入，禁止共享可变跨线程裸指针 |

---

## 7. `ADR-017` 非目标清单（Explicit Non-Goals）

- **不做**任何压行、删真实断言、继续使用 `mock`/`SKIPPED` 制造虚假绿灯的妥协方案。
- **不做**未登记于 `docs/design/DEPENDENCY-REGISTRY.md` 的第三方新依赖合入。
- **不做**在 `crates/` 内突破 11 个核心 crate 上限的新增包（新工具/应用/绑定仍置于 `apps/`、`bindings/`、`examples/`）。
- **不做**将 `Forma-TS` 重新发展为独立响应式运行时（Rust 微内核始终是唯一真相源）。
- **不做**无设备实证的 `L3`/`L4` 宣称（每次宣称升级须通过新一轮红队交叉核验）。
