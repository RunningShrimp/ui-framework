# FormaUI 跨平台统一 UI 框架全仓深度架构验收报告

> **审计基准**：4 阶段双轨背靠背独立取证 + 交叉红队反假绿终审  
> **审计范围**：25 个 Rust crate（19 workspace + 6 独立 manifest，约 `211,547` LOC 含测试），以及 TypeScript/QuickJS、Swift 6、ArkTS/C++ NAPI、Android Java/JNI、WASM 与嵌入式目标；覆盖全部 **8 个目标端**：`Windows`、`Linux`、`macOS`、`HarmonyOS-PC`、`HarmonyOS-Mobile`、`Web`、`Android`、`iOS`。  
> **黑板证据链**：[repo_map.json](file:///Users/rs/Desktop/project/ui-framework/.audit/repo_map.json)、[func_F1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F1.json)–[func_F5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F5.json)、[tech_T1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T1.json)–[tech_T5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T5.json)、[cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)（仓库业务源码零改动）。  
> **终审核心统计**：核对跨轨锚点 **208** 对；核验 **15** 条 `L3` 宣称（`0` 条 `L4`）→ **`3 UPHELD` / `12 DOWNGRADED_TO_L2` / `0 DOWNGRADED_TO_L1_FAKEGREEN`**；抓出 **`28`** 条虚假的绿（`1` 条严格 `Func≥L2 & Tech≤L1` + `27` 条局部错位/抽检实锤）、**`54`** 条空转能力、**`11`** 条平台断层。

---

## 一、功能域 5×8 真实成熟度矩阵（终审裁决后）

> 裁决铁律：凡被 `Cross-RedTeam-Verifier` 抓出【虚假的绿】（含严格跨轨失配与抽检/子项证伪）或存在有效反例 `file:line` 的 `L2+` 单元格，强制降级并标记为 **`L1-FakeGreen`**（括号内保留单轨原宣称等级以供溯源）。

| 功能域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **F1 组件与布局** (`widgets_layout`) | `L1-FakeGreen` (原 `L2`) | `L1` | `L1-FakeGreen` (原 `L2`) | `L1` | `L1` | `L1` | `L1` | `L1` |
| **F2 文本、IME 与国际化** (`text_ime_i18n`) | `L2` | `L2` *(Wayland 实/X11 `L0`)* | `L2` | `L1` | `L1` | `L1-FakeGreen` (原 `L2`) | `L1` | `L1` |
| **F3 交互、焦点与路由** (`interaction_nav`) | `L1-FakeGreen` (原 `L2`) | `L2` *(Wayland 实/X11 `L0`)* | `L1-FakeGreen` (原 `L2`) | `L1` | `L1` | `L1-FakeGreen` (原 `L2`) | `L1` | `L1` |
| **F4 窗口与系统 UX** (`window_os_ux`) | `L1-FakeGreen` (原 `L2`) | `L1` *(Wayland 局部 `L2`/X11 `L0`)* | `L2` | `L1` | `L1` | `L1` | `L1` | `L1` |
| **F5 混合嵌入、无障碍与系统集成** (`hybrid_a11y_sys`) | `L1-FakeGreen` (原 `L2`) | `L1` | `L1-FakeGreen` (原 `L2`) | `L1` | `L1` | `L1` | `L1` | `L1` |

### 核心结论：对标 Qt / Flutter / Tauri 缺哪些能力？8 端齐不齐？

**结论：8 端极度不齐，且无任何一端达到生产级 `L3`。** 裁决后全矩阵 `40` 格中：`0` 格 `L3/L4`、`5` 格 `L2`（`F2` 的桌面三端、`F4` 的 `macOS`，以及仅覆盖 Wayland 不含 X11 的 `F3` `Linux`）、**`9` 格 `L1-FakeGreen`**、`26` 格 `L1`。非桌面端（`HarmonyOS-PC`、`HarmonyOS-Mobile`、`Android`、`iOS`）在全部 5 个功能域**无一超过 `L1`**，`Web` 仅靠定时 cron E2E 与 demo 局部逻辑，裁决后同样全域落回 `L1` / `L1-FakeGreen`。

按功能域归纳与主流框架的关键差距：
- **F1（组件/布局/虚拟滚动/主题）**：已有约 15 个 Rust 组件模块（~61 个控件结构）、13 变体 AutoForm、11 套 DLP 主题包及 `NodeStateStore` 虚拟窗口，但**缺视频/音频/WebView/富文本编辑器/真实二维 Grid/原生滚动条**；`Forma-TS` 组件目录落后于 Rust；变高虚拟列表退化为 `O(n)` 扫描且 `sticky_header` 仅装饰性实现；`Linux` 缺深色模式监听、`HarmonyOS-PC` 硬编码移动端主题。
- **F2（文本/IME/i18n）**：底层 Parley 0.14.0 整形与 UAX #29 字素编辑是真实能力，但**编辑交互断裂**（未接入复制/剪切/粘贴、`Ctrl/Cmd+Z/Y/A`、按词/垂直/鼠标拖选、`RichEditor` 漏设 `multiline: true`）；`TextBridgeAdapter` 丢弃对齐/省略/斜体/字体族/DPR；省略号截断丢弃富文本 span（`crates/forma-text/src/engine.rs:639`）；内置 Noto 字体**缺阿拉伯/希伯来/印地/泰语/日韩/彩色 Emoji**；渲染器忽略 `GlyphRunData::is_color`，零亚像素 AA/hinting；**全 8 端系统 Locale 探测、消息目录、复数格式化与 Taffy RTL 镜像均为 `L0`**。
- **F3（多模态输入/拖拽/剪贴板/路由/动画）**：`NativeEvent` 丢弃鼠标按键身份、Ctrl/Alt/Meta 修饰键、横向滚轮、多点触控 ID 与手写笔压感倾角；`FrameEngine::set_cursor` 未同步至任何 OS 光标；`pointer_id=0` 硬编码且 `ExtendedEngineInput::Touch` 未注入 `GestureArena`；**全 8 端零跨应用拖拽/文件拖放、零 HTML/图片剪贴板**；无框架级 `Router`/`Navigator` 与深链分发；无桌面 `DwmFlush`/`CVDisplayLink` 与鸿蒙 `OH_NativeVSync` 锁相。
- **F4（多窗口/无边框/DPI/托盘/移动安全区）**：**OS 级弹窗/模态/Tooltip/瞬态子窗口、无边框自定义标题栏与拖拽区、系统托盘/上下文菜单/全局热键/Dock 角标、折叠屏铰链 API 在全仓缺失**；`WindowChromeSpec` 仅含 `title: String`；移动端安全区链路断裂（Android 硬编码常量、OHOS 存储后从未被布局读取、iOS `FormaSceneRegistry` 未桥接至 Rust `IosSurface`）；Android（`TARGET_RENDER_WIDTH=540`）与 OHOS（`kHalfScaleThreshold=1024`）非原生 DPR 缩放。
- **F5（混合嵌入/系统能力/无障碍/AI 语义树）**：**原生视图/WebView/Video 混合嵌入、OS 系统通知、运行时权限请求在全 8 端均为 `L0`**。文件对话框仅 Win32/macOS 阻塞式打开（无保存对话框，Wayland 返回 `CapabilityDenied`）；`LiveRegion` 在 AccessKit v3 编码层被丢弃且在所有 OS 桥死掉；唯一领先于 Qt/Flutter/Tauri 的差异化亮点是无头 `forma-ax` MCP 语义工具与审计链，但 OS 读屏器桥严重残缺（Linux 零 AT-SPI2 DBus、Windows 无 UIA Pattern、macOS 测试静默跳过、OHOS 仅在单测调用、iOS 未接 Rust 内核）。

---

## 二、技术域 5×8 引擎健康度矩阵（终审裁决后）

| 技术域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **T1 渲染与图形管线** (`render_graphics`) | `L2` | `L2` *(Wayland `wl_shm`/X11 `L0`)* | `L2` | `L1` | `L1` | `L2` *(Canvas2D)* | `L2` | `L2` |
| **T2 核心引擎与调度** (`core_engine_sched`) | `L2` *(T2-03 `L3` UPHELD)* | `L2` *(T2-03 `L3` UPHELD)* | `L2` *(T2-03 `L3` UPHELD)* | `L2` | `L2` | `L2` | `L2` | `L2` |
| **T3 平台 HAL 与 FFI** (`platform_hal_ffi`) | `L2` | `L2` *(Wayland 实/X11 `L0`)* | `L2` | `L1` | `L2` | `L2` | `L2` | `L2` |
| **T4 性能、内存与体积** (`perf_mem_binary`) | `L2` | `L1` | `L2` | `L1` | `L1` | `L1` | `L2` | `L2` |
| **T5 研发工具、测试与 CI** (`devex_test_ci`) | `L2` | `L2` | `L2` | `L1` | `L1` | `L1` | `L1` | `L1` |

> **子项级抽检说明**：域级评级反映核心子系统真实存在度（桌面端 `T1`/`T3`/`T5` 整体保留 `L2`），但 Stage 3 红队抽检已在 `T1`/`T3`/`T5` 内部定位多项子项级缺陷（子项层按 `L1-FakeGreen` 处置）：`FG-03`（Win32 UIA 忽略 `_pattern_id`）、`FG-04`（macOS `MainThreadMarker` 单测静默返回）、`FG-08`/`FG-11`（`supports_scene_direct()` 硬编码 `gpu_available: true`）、`FG-09`（14 处 `SKIPPED (no GPU adapter)`）、`FG-23`/`FG-24`（Win32/macOS `test_clipboard` 内存 mock）、`FG-28`（Win32 `GetOpenFileNameW` 吞错），详见 3.1 节。

### 核心结论：底层实现真不真？有没有架构级暗伤？底座稳不稳？

**结论：纯 Rust 微内核底座（`forma-kernel` 零外依 `no_std`、`forma-layout` Taffy 0.9 零拷贝适配）扎实且唯一拿到 `L3 UPHELD`（3/3）；但渲染 GPU 管线、跨端 HAL 真实性、零拷贝链路与 CI 门禁存在多项架构级暗伤，远未达到可稳定超越 Qt/Flutter/Tauri 的“底座完备度”。**

关键技术域实证与架构级暗伤：
1. **T1（图形/GPU/毛玻璃/HDR）**：
   - 存在真实 `vello_cpu 0.5.0` / `glifo 0.6.0` 与可选 `wgpu 29.0.4` / `vello 0.9.0` / Dual-Kawase WGSL 模糊双栈，但 **`wgpu::Backends::PRIMARY` 忽略 `gles` feature，WebGL2 与 GLES 不可达**；`pick_surface_format` 拒绝 `*Srgb`/`Rgba16Float`/`Rgb10a2Unorm`，**全仓零 HDR/EDR/Display P3 交换链**（`forma-design` 将 P3 token 截断为 8-bit sRGB）。
   - **零 GPU 设备丢失恢复**：全仓无 `device.on_uncaptured_error`、`device.set_device_lost_callback` 与 `webglcontextlost`；`Outdated`/`Lost` 仅重试一次 `surface.configure` 而不重建 `Device`/`Queue`/`Renderer`。
   - `GpuBackend::submit_frame_damaged` 忽略 `_damage`；场景只要存在任意 `BackdropBlur`，`present_frame_damaged` 退化为整帧重绘；Dual-Kawase 每个模糊提交独立 `CommandEncoder`/`queue.submit` 且 uniform `Vec<wgpu::Buffer>` 单调增长无回收。
   - **Wayland 拒绝 `SceneDirect`**（`crates/forma-platform/src/linux/wayland/mod.rs:821-829`）；**`HarmonyOS` Vulkan 探测恒返回 `Err`**（`crates/forma-platform/src/harmonyos/ffi.rs:272-283`）；`glifo 0.6.0` 存在历史依赖的 ±1-LSB 图集打包漂移；`CpuBackend` 的 `parallel` feature 为死代码（`num_threads = 0` 硬编码）；三端 `fonts` HashMap 与各端 `registered_fonts` BTreeMap 无淘汰上限。
2. **T2（响应式/布局/VSync/并发）**：
   - **唯一 `L3 UPHELD` 亮点**：`T2-03`（`forma-layout` 零拷贝 `no_std` Taffy 0.9 适配，23 个单测 + 一致性测在 Win/Linux/macOS PR 阻塞 CI 真实执行）。
   - **响应式与调度暗伤**：`Owner` 缺 `Drop` 实现（漏调 `.dispose()` 会永久泄漏槽位与 `OwnerCell`）；`mark_check_downstream`（`crates/forma-kernel/src/reactive.rs:431`）无深度上限递归并逐节点克隆 `subs`（深链 >10k 有栈溢出风险，而 `MAX_REACTIVE_DEPTH=64` 仅保护 `pull()`）；`flush_undo`（`O(U²)`）、`detach_deps`（`O(degree²)`）及 `forma.js` `flushRx`（`O(N·R)`）存在二次方扫描；`ComputePool::new` 在 `wasm32` 上静默吞掉线程创建失败导致队列永不执行（`crates/forma-runtime/src/compute.rs:193-208`）；`UnifiedHostLoop::step_once` 与 `CondvarWaiter` 在生产宿主中零调用且硬编码 `elapsed_in_frame_ns=0`（`crates/forma-runtime/src/host.rs:212`）。
3. **T3（8 端 HAL 与 FFI）**：
   - 桌面 Windows/macOS/Linux-Wayland 为真实原生绑定，但 **`supports_scene_direct()` 在 Win32/macOS/Android 硬编码 `gpu_available: true`**（iOS 仅查窗口打开态），导致 `ladder::decide` 探测失效。
   - **ABI 与异常安全缺口**：`bindings/forma-ohos-napi/Cargo.toml:31` 声明空 feature `ohos-napi = []`；`capi.rs` 未导出 ABI 版本握手符号；OHOS `FlushBuffer` 失败分支漏调 `AbortBuffer`；Win32 COM UIA 回调缺 `catch_unwind`（`wnd_proc` 有）；`examples/forma-ios-host/Package.swift` 完全未依赖 Rust `IosSurface`/`FormaUniffi`。
4. **T4（内存/零拷贝/体积/WASM）**：
   - **全仓零 CI 性能/泄漏/sanitizer/体积门禁**（无 ASan/LSan/Miri/Valgrind，无 `forma bench` 回归门，`check-web-e2e.sh` 1.5 MiB 预算与 `check-release.sh` 均未接 CI）。
   - **实测产物逼近/超出预算**：磁盘现有 `target/wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm` 为 **`4,693,750 B` raw / `1,536,068 B` gzip-9**（距 `1.5 MiB` 上限仅余 `36,796 B` / 2.3%，尚未计入 `wasm-bindgen` glue），且默认拉入未使用的 `png` crate；默认含 workbench 字体/特性的文档体积达 ~5.59 MiB gzip；`libforma_ohos_napi.so` 达 **`6.1 MiB`**（release profile 缺 `opt-level`/`lto`/`strip`）；`Cargo.lock` 达 368 个包。
   - **多端全帧 CPU 拷贝**：Wayland 每帧 3 次整帧操作（swizzle + tempfile `seek`/`write_all` + 仅单测读取的死备份 `pixels`）；OHOS 每帧 `mmap` + 全帧拷贝 + `munmap` + C++ 最近邻缩放 `memcpy`；Web 主线程同步执行排版/软光栅/整帧 `putImageData` + 2x `drawImage`；默认 CPU 路径下 macOS 每帧新建 `NSBitmapImageRep`+`NSImage`、Win32 全帧 BGRA 转换 + `StretchDIBits`、iOS 全帧 `CVPixelBuffer` 锁拷贝。
5. **T5（热重载/Inspector/像素回归/CI 真伪）**：
   - **PR 阻塞门禁扎实部分**：`arch-lint`、`codegen-ir --check`、40 个双前端 QuickJS-vs-Rust 一致性测试、`reproducible-build.sh` 与 `e2e-governance-smoke.sh`（无 `continue-on-error`）。
   - **关键失真**：`forma dev`（`crates/forma-cli/src/dev.rs:5,375`）仅为 mtime 轮询 + 整进程重启，与文档/脚手架宣称的“热重载”不符（`TsRuntime::reload_script` 未接入）；`forma-inspect` 的 `frame_ms = 2.1`（`ui/mod.rs:194`）与 `memory.gpu_bytes = null`（`query.rs:432`）为硬编码，覆盖层渲染未接线、`since_gen` 为死参数；`forma capture --check` 仅比对 `vello_cpu` SHA-256（无 GPU/浏览器/模拟器基线）；`--matrix-dlp` 未接 `.github/workflows/`。

### 15 条 `L3` 宣称独立证伪结果（`0` 条 `L4`）

| 域 / 条目 | 平台 | 原宣称 | 终审裁决 | 核心核验依据（`file:line`） |
| :--- | :--- | :--- | :--- | :--- |
| `T2_core_engine_sched / T2-03` | Windows, Linux, macOS | `L3` | **`UPHELD` (3/3)** | 真实零拷贝 `no_std` Taffy 0.9 适配 + 脏子树 `CacheTree` + DPR 取整与迟滞熔断；23 单测与一致性测试均在 PR 阻塞 CI 执行。 |
| `F3_interaction_nav / F3-10` | Windows, Linux, macOS | `L3` | `DOWNGRADED_TO_L2` | `UnifiedHostLoop::step_once` 硬编码 `elapsed_in_frame_ns=0`（`crates/forma-runtime/src/host.rs:212`）且在 `examples/`、`apps/` 零调用；单线程 `Rc<GraphCore>`、缺 `batch()` 与真机窗口压测。 |
| `T2_core_engine_sched / T2-04` | Windows, Linux, macOS | `L3` | `DOWNGRADED_TO_L2` | `UnifiedHostLoop` 与 `CondvarWaiter` 生产宿主零调用（未接 `NSRunLoop`/Win32/Wayland）；`host.rs:212` 传 `0` 帧耗时；取消定时器为均摊 `O(log N)`。 |
| `F5_hybrid_a11y_sys / F5-08` | Windows, Linux, macOS | `L3` | `DOWNGRADED_TO_L2` | `scripts/e2e-governance-smoke.sh:13-17` 仅测只读 `inspect_tree`；Windows 拒绝 `unix://` 且 `uia_get_pattern_provider` 恒返回 null（`win32/ffi.rs:440-455`）；Linux 零 AT-SPI2 DBus；macOS 读屏单测非主线程静默返回（`macos/surface.rs:1558,1604`）。 |
| `T5_devex_test_ci / T5-03` | Windows, Linux, macOS | `L3` | `DOWNGRADED_TO_L2` | `gpu.rs` 12 处 + `gpu_window.rs` 2 处测试无适配器静默打印 `SKIPPED` 通过；Windows 跳过 GPU job（`ci.yml:133-140`）；7 个 macOS 单测非主线程静默跳过；`test_clipboard` 用内存 mock；`--matrix-dlp` 未接 CI；`gtk-ffi` 未建未测。 |

---

## 三、双轨对账冲突总表

### 3.1 Top 致命【虚假的绿（Fake Green）】与全量 28 条汇总

> 全仓共检出 **`28`** 条虚假的绿（均带精确 `file:line` 与源码片段证据；完整列表见 [cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)）。下表优先列出 **Critical / High** 致命项（共 **13** 条：`3` 条 Critical + `10` 条 High，其中 `FG-17`/`FG-18` 同源合并占 1 行），随后压缩归纳其余 **15 条 Medium** 项（合计 28 条，零遗漏）。

| ID | 严重度 | 跨轨锚点 / 平台 | 双轨对比 / 裁决 | 缺陷类型 | 精确位置（`file:line`） | 源码实证摘要 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **FG-01** | **critical** *(严格失配)* | `system_dialogs_notif_perm_deeplink` / `Web` | `F5=L2` vs `T3=L0` → `L1-FakeGreen` | `func_tech_mismatch` | `examples/forma-shell-web-demo/src/web.rs:99-114` | `forma-platform/src/web` 零 `Notification`/`showOpenFilePicker`/`History` API，仅在单一 demo 中硬编码解析 `location.hash`。 |
| **FG-02** | **critical** | `a11y_semantic_tree_ai` / `Linux` | `F5=L3` vs `T3=L1` → `L1-FakeGreen` | `missing_native_api` | `crates/forma-platform/src/linux/wayland/mod.rs:607-624` | 仅有纯 Rust AT-SPI2 动作过滤队列，零 DBus/AT-SPI2 协议栈，Orca 读屏器不可见；X11 缺失。 |
| **FG-07** | **critical** | `gpu_backend_fallback_rendergraph` / `Linux` | `F1=L2` vs `T1=L1` → `L1-FakeGreen` | `missing_native_api` | `crates/forma-platform/src/linux/wayland/mod.rs:821-829` | `PresentFrame::SceneDirect` 因零 `unsafe` 限制恒返回 `CapabilityDenied`，GPU 渲染在 Wayland 不可达。 |
| **FG-03** | **high** | `a11y_semantic_tree_ai` / `Windows` | `F5=L3` vs `T3=L2` → `L1-FakeGreen` | `dead_param` | `crates/forma-platform/src/win32/ffi.rs:440-455` | `uia_get_pattern_provider` 忽略 `_pattern_id` 恒返回 `null_mut() + S_OK`（缺 Invoke/Value/Toggle 等模式），`attach.rs:811-816` 拒绝 `unix://`。 |
| **FG-04** | **high** | `a11y_semantic_tree_ai` / `macOS` | `F5=L3` vs `T3=L2` → `L1-FakeGreen` | `mock_test` | `crates/forma-platform/src/macos/surface.rs:1599-1607` | VoiceOver 核心单测在非主线程遇 `MainThreadMarker::new()==None` 静默 `return` 假通过。 |
| **FG-05** | **high** | `a11y_semantic_tree_ai` / `Android` | `F5=L2` vs `T5=L1` → `L1-FakeGreen` | `build_only_disguise` | `scripts/check-android.sh:15-24` | CI 仅跑 `cargo check -q`，且缺 NDK 时静默 `exit 0` 跳过；未测真机/模拟器 `AccessibilityNodeProvider`。 |
| **FG-08** | **high** | `gpu_backend_fallback_rendergraph` / `Windows` | `F1=L2` vs `T5=L0` → `L1-FakeGreen` | `mock_test` | `crates/forma-platform/src/win32/surface.rs:652-662` | `supports_scene_direct()` 硬编码 `gpu_available: true, compositor_materials: true`，且 `ci.yml:133-140` 跳过 Windows GPU job。 |
| **FG-09** | **high** | `gpu_backend_fallback_rendergraph` / `macOS` | `F1=L2` vs `T1=L0` → `L1-FakeGreen` | `mock_test` | `crates/forma-render/src/gpu.rs:1062-1065` | `gpu.rs` 12 处 + `gpu_window.rs` 2 处测试无 GPU 适配器时打印 `SKIPPED` 并静默 PASS；`macos/surface.rs:1344` 非主线程静默返回。 |
| **FG-10** | **high** | `surface_loss_hal_ffi` / `HarmonyOS-Mobile` | `F4=L2` vs `T3=L1` → `L1-FakeGreen` | `silent_fallback` | `crates/forma-platform/src/harmonyos/ffi.rs:272-283` | `probe_vulkan_ohos_surface` 恒返回 `Err` 强制退回 CPU 路径，`surface.rs:528-534` 拒绝 `SceneDirect`，无真机 CI。 |
| **FG-11** | **high** | `surface_loss_hal_ffi` / `Android` | `F4=L2` vs `T3=L1` → `L1-FakeGreen` | `mock_test` | `crates/forma-platform/src/android/surface.rs:368-378` | `AndroidSurface::supports_scene_direct` 硬编码 `gpu_available: true`，无真实适配器探测与设备测试。 |
| **FG-17 / FG-18** | **high** | `animation_vsync_interrupt` / `HarmonyOS-PC` & `HarmonyOS-Mobile` | `F3=L2` vs `T2=L0` → `L1-FakeGreen` | `missing_native_api` | `crates/forma-platform/src/harmonyos/surface.rs:520-535` | 零 `OH_NativeVSync_RequestFrame` 接线，无 120Hz VSync 锁相能力。 |
| **FG-20** | **high** | `perf_memory_zerocopy_footprint` / `Linux` | `F1=L2` vs `T4=L1` → `L1-FakeGreen` | `missing_native_api` | `crates/forma-platform/src/linux/wayland/mod.rs:821-829` | 无法走 GPU 零拷贝 `SceneDirect`，被迫走 CPU `wl_shm` 拷贝，且无独立渲染基准。 |

**其余 15 条 Medium 假绿汇总**（`FG-06`, `FG-12`, `FG-13`, `FG-14`, `FG-15`, `FG-16`, `FG-19`, `FG-21`, `FG-22`, `FG-23`, `FG-24`, `FG-25`, `FG-26`, `FG-27`, `FG-28`；完整证据见 [cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)）：
- **CI 假门禁 / 跳过类**：`FG-06`（Web ARIA 仅 cron E2E，`e2e-cron.yml:10-15`）、`FG-12`（Linux CI 未测 `gtk-ffi`，`ci.yml:91-95`）、`FG-13`（Windows 跳过 GPU 失面测试，`ci.yml:133-140`）、`FG-14`（iOS 仅 macOS 宿主 `swift test`，`ci.yml:142-144`）、`FG-25`–`FG-27`（Win/Linux/macOS DevEx CI 缺失 `--matrix-dlp`/GPU/主线程测试/unix:// 支持）。
- **缺原生 VSync / 线程 / GPU 管线类**：`FG-15`（Windows 无 `DwmFlush`/`WaitableObject`，`win32/surface.rs:590-615`）、`FG-16`（macOS 无 `CVDisplayLink`/`CADisplayLink`，`macos/surface.rs:750-765`）、`FG-19`（Web 无 Worker `ComputePool` 且 `elapsed_in_frame_ns=0`，`host.rs:208-216`）、`FG-21`（Web `WebGpuCanvasTarget` 探测后仍硬编码 `Canvas2d`，`web/canvas.rs:235-254`）、`FG-22`（Web 无 GPU 字形图集，纯 CPU `ImageData`）。
- **Mock / 吞错抽检实锤**：`FG-23`（macOS `test_clipboard` 内存 mock，`macos/bridge.rs:344-366`）、`FG-24`（Win32 `test_clipboard` 内存 mock，`win32/bridge.rs:452-474`）、`FG-28`（Win32 `GetOpenFileNameW` 返回 0 时未查 `CommDlgExtendedError()`，把错误吞成用户取消 `Ok(Vec::new())`，`win32/ffi.rs:1562-1567`）。

### 3.2 高性价比【空转能力（Idle Capability）】——低成本补齐清单（共 54 对）

> 以下底座能力已被技术轨证实为 `L2`（含 `T2-03` 为 `L3 UPHELD`），仅因上层 DSL/组件/宿主未绑定或缺少跨端测试导致功能轨停留在 `L1`：**按改造成本从低到高排序**。

| 优先级 | 跨轨锚点 | 涉及端（数） | 技术端实证（`file:line`） | 缺失的上层 API / 绑定 | 预估成本 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| 1 | `layout_solver_flex_grid` | Android, OHOS-PC, OHOS-Mobile, iOS (`4`) | `T2=L2` / `crates/forma-layout/src/world.rs:209-390` | 移动端/鸿蒙宿主示例暴露 Taffy 0.9 Flex/Grid 容器 DSL 并补真机回归。 | **低** |
| 2 | `widget_catalog_state` | Android, OHOS-PC, OHOS-Mobile, iOS (`4`) | `T2=L2` / `crates/forma-rust-dsl/src/widgets/mod.rs:1-40` | 将 `forma-rust-dsl` 已有 ~61 控件目录与受控状态绑定暴露至移动/鸿蒙宿主契约包。 | **低** |
| 3 | `virtual_scroll_large_list` | Android, OHOS-PC, OHOS-Mobile, Web, iOS (`5`) | `T4=L2` / `crates/forma-rust-dsl/src/primitives.rs:194-315` | 暴露统一 `LazyList`/虚拟滚动包装器并补大列表回收行为测试（后续再修 `O(N)` 扫描）。 | **低** |
| 4 | `rich_text_editing_selection` | Android, OHOS-PC, OHOS-Mobile, iOS (`4`) | `T2=L2` / `crates/forma-runtime/src/text_edit.rs:314-380` | 上层输入框组件暴露已有的选区、光标、撤消/重做与富文本 span 绑定。 | **低** |
| 5 | `focus_navigation_routing` | OHOS-Mobile, iOS (`2`) | `T2=L2` / `crates/forma-kernel/src/events.rs:412-490` | 暴露 `FocusScope`/`FocusTrap`/方向键与 Tab 序列路由至移动/触屏宿主外接键盘。 | **低** |
| 6 | `perf_memory_zerocopy_footprint` | Android, OHOS-PC, OHOS-Mobile, Web, iOS (`5`) | `T4=L2` / `crates/forma-kernel/src/id.rs:8-14` | 在非桌面端（Web/Android/iOS/HarmonyOS）暴露帧耗/内存水位/零拷贝路径诊断仪表盘与 CI 体积/性能门禁。 | **低** |
| 7 | `a11y_semantic_tree_ai` | OHOS-PC, OHOS-Mobile, iOS (`3`) | `T2=L2` / `crates/forma-kernel/src/accesskit.rs:332-415` | 导出 `AccessibilityTree` / `forma-ax` `@eN` 快照至上层 SDK 并接入真机读屏桥验收。 | **低–中** *(桥另补)* |
| 8 | `theme_dark_mode_tokens` | Android, OHOS-PC, OHOS-Mobile, Linux, iOS (`5`) | `T2=L2` / `crates/forma-design` 11 套 DLP token | 补齐各端深色/高对比监听回调写入 `Theme`，去除鸿蒙硬编码 `Standard`。 | **低** |
| 9 | `glyph_atlas_subpixel_render` | Android, OHOS-PC, OHOS-Mobile, iOS (`4`) | `T4=L2` / `crates/forma-text/src/spec.rs:7` | 上层 DSL 开放抗锯齿/图集预热配置并接入端到端字形渲染验收。 | **低** |
| 10 | `text_shaping_complex_scripts` | Android, OHOS-PC, OHOS-Mobile, iOS (`4`) | `T1=L2` / `crates/forma-text/Cargo.toml:14-27` | `Text` 组件暴露 BiDi/整形/fallback 属性（补齐非拉丁/Emoji 字体资产另列 P1）。 | **中** |
| 11 | `ime_composition_preedit` | Android, iOS (`2`) | `T3=L2` / `examples/android-e2e/java/.../FormaSurfaceView.java:138-163` | 将示例/Swift 端 IME 回调收归 `forma-platform` 统一暴露 preedit 与光标锚定矩形。 | **中** |
| 12 | `input_multimodal_pointer_key` | OHOS-Mobile, iOS (`2`) | `T3=L2` / `examples/forma-ohos-host/.../forma_xcomponent_napi.cpp:662-738` | 上层手势 DSL 接入宿主已有的 touch/axis/pointer/key 事件映射（补全 `NativeEvent` 字段）。 | **中** |
| 13 | `multi_window_lifecycle` | Android, iOS (`2`) | `T1=L2` / `crates/forma-platform/src/android/surface.rs:270-285` | 暴露多 Scene/多窗口创建、焦点切换与销毁生命周期回调。 | **中** |
| 14 | `frameless_titlebar_backdrop` | Linux (`1`) | `T3=L2` / `crates/forma-platform/src/linux/wayland/wire.rs:31` | 在 Wayland 暴露 `zxdg_toplevel_decoration_v1` 无边框切换、拖拽区与 CSD 按钮 API。 | **中** |
| 15 | `heterogeneous_dpi_scaling` | Android (`1`) | `T1=L2` / `crates/forma-platform/src/android/surface.rs:270-285` | 取消 `TARGET_RENDER_WIDTH=540` 硬编码，接线实时 density/`scale_factor` 回调。 | **中** |
| 16 | `devex_hotreload_inspector_ci` | Web (`1`) | `T5=L2` / `.github/workflows/ci.yml:56-59` | 补齐 Web 热重载客户端、Inspector 连接器并将 Chrome CDP 冒烟从 cron 升格为 PR 门禁。 | **中** |
| 17 | `gpu_backend_fallback_rendergraph` | Android, OHOS-Mobile, Web, iOS (`4`) | `T1=L2` / `crates/forma-render/src/gpu_window.rs:509-525` | 暴露真实适配器探测与降级诊断至宿主（需先去除 `supports_scene_direct` 硬编码）。 | **中** |
| 18 | `surface_loss_hal_ffi` | Web (`1`) | `T3=L2` / `crates/forma-platform/Cargo.toml:78-105` | *(终审校正注)* 仓库目前**零 `webglcontextlost` 监听器**，实际需在 `WebSurface`/`Canvas2D` 宿主补齐上下文丢失重建回调与用户可见降级提示，不可误认底层已实现。 | **中** |

*(上表合计 `4+4+5+4+2+5+3+5+4+4+2+2+2+1+1+1+4+1 = 54` 对，覆盖全部 18 个跨轨锚点，零遗漏。)*

### 3.3 【平台断层（Platform Cliff）】总览（11 条）

- **PC-01～PC-08**：主要集中在渲染管线（Wayland/OHOS 拒 `SceneDirect`，X11 全缺）、CI 真实度（Win/Linux/macOS PR 测 vs 4 端 `build-only`）、屏幕阅读器桥（macOS/Win32/Web/Android 局部 `L2` vs Linux 零 DBus、OHOS/iOS 断链）、IME（`zwp_text_input_v3` vs X11 零 XIM、鸿蒙 PC `L0`）。
- **PC-09（多模态输入）**：Linux `Wayland` 有真实 `wl_seat`/`wl_pointer`/`wl_keyboard` 而 `X11` 为 `L0`；鸿蒙 `Mobile` 有触控 NAPI 而 `PC` 缺鼠标/滚轮/键盘回调（`T3-07=L0`）。
- **PC-10（无边框与毛玻璃）**：仅 `macOS`/`Windows` 达 `L2`；其余 6 端及 `X11` 全部 `L0/L1`（`desktop_2in1.rs` 仅纯内存状态机）。
- **PC-11（反直觉 VSync 断层）**：移动端/Web/Wayland（`iOS`、`Android`、`Web`、`Linux-Wayland`）宿主反而接有 display link / frame callback，而**桌面主阵地 `macOS`（无 `CVDisplayLink`/`CADisplayLink`）、`Windows`（无 `DwmFlush`）与鸿蒙 PC/手机（无 `OH_NativeVSync`）均未接入原生 VSync**。

---

## 四、8 端短板诊断书

| 目标端 | 适配目录与宏 | 已真实接入的原生能力（摘要） | 核心缺失能力 | CI 真实状态 |
| :--- | :--- | :--- | :--- | :--- |
| **Windows** | `crates/forma-platform/src/win32` (`cfg(windows)`, `windows-sys 0.59`) | `CreateWindowExW`、`WndProc`、`DwmSetWindowAttribute`、`GetDpiForWindow`/`WM_DPICHANGED`、`ImmGetContext`/`WM_IME_COMPOSITION`、基础菜单/剪贴板/阻塞式 `GetOpenFileNameW`、单焦点 UIA。 | 无 DirectWrite/D3D12/DXGI/IDComposition、`DwmExtendFrameIntoClientArea`、`DwmFlush`、`RegisterDragDrop`、UIA Pattern、托盘/热键/`IFileOpenDialog`/WebView2；`attach.rs` 拒 `unix://`；GPU CI 跳过。 | `real-test` *(无 GPU job)* |
| **Linux** | `crates/forma-platform/src/linux` (`linux-wayland`, `gtk`/`gtk-ffi`, `fbdev`) | 纯 Rust `Wayland`（5,783 LOC，`wl_compositor`/`xdg_toplevel`/`zxdg_toplevel_decoration_v1`/`wl_seat`/`wl_data_device`/`zwp_text_input_v3`）；嵌入式 `fbdev`/DRM+`evdev`；可选 `GTK4` FFI。 | **X11/Xlib/XCB 100% 缺失**；Wayland 缺 `SceneDirect`、`wp_fractional_scale_v1`、`xdg_popup`、CSD 拖拽、`wl_touch`/手写笔、DnD、`wl_subcompositor`、XDG Portal、AT-SPI2 DBus、深色模式/Locale。 | `real-test` *(纯内存单测，无合成器/无 GTK4 CI)* |
| **macOS** | `crates/forma-platform/src/macos` | `NSApplication`/`NSWindow`/`NSView`/`NSVisualEffectView`/`CAMetalLayer`/`backingScaleFactor`/`NSTextInputClient`/`NSPasteboard`/`NSOpenPanel`/平铺 `NSAccessibilityElement`。 | 缺 `CVDisplayLink`/`CADisplayLink`、`FullSizeContentView`/`titlebarAppearsTransparent`、HDR/EDR、`NSDraggingDestination`、`NSStatusBar`/`RegisterEventHotKey`/`WKWebView`、`NSSavePanel`；7 个单测非主线程静默返回；`apply_backdrop` 跨窗口泄漏。 | `real-test` *(含 `forma-render --features gpu`)* |
| **HarmonyOS-PC** | 共用 `harmonyos/` + `bindings/forma-ohos-napi` + `examples/forma-ohos-host` (`target_env = "ohos"`) | 与手机端完全相同；仅含纯 Rust `desktop_2in1.rs` DTO 校验。 | **零 PC 专属代码/原生调用**：缺 `deviceType` 分流、`OH_WindowManager`/`setWindowDecorVisible`/`setWindowTitleButtonVisible`、键鼠/滚轮 XComponent 回调、`OH_UdmfData`、桌面托盘/菜单/快捷键、Vulkan 表面、VSync、IMEKit、ArkUI 读屏桥。 | **`build-only`** *(`cargo check`)* |
| **HarmonyOS-Mobile** | 同上（单 `EntryAbility`，`deviceTypes: ["phone","tablet","2in1"]`） | `UIAbility`/`WindowStage`/`getWindowAvoidArea`（4 类区域）、`onContinue`、`OH_NativeXComponent` 触控、`OH_NativeWindow` CPU 刷帧。 | Vulkan 探测恒 `Err`（无零拷贝）；`avoidArea` 未入布局；无 `isFoldable`/`foldStatusChange`、`OH_NativeVSync`、`@kit.IMEKit`、真实 ArkUI 读屏接线、`onNewWant`/`abilityAccessCtrl`/`PhotoViewPicker`；失面销毁应用状态。 | **`build-only`** *(`cargo check`)* |
| **Web** | `crates/forma-platform/src/web` + `examples/forma-shell-web-demo` + `packages/forma-ts` (`wasm32`) | `wasm-bindgen`/`web_sys`、`Canvas2D` 局域 `putImageData`、隐藏 `<input>` `CompositionEvent`、平面 ARIA DOM 镜像、demo 级 `location.hash`、`rAF`。 | `WebGpuCanvasTarget` 探针后硬编码 `Canvas2d`、零 WebGL2、零 `webglcontextlost`；主线程同步排版+软光栅+2x 拉伸；候选窗死锁 `-9999px`；无通用 `Notification`/`showOpenFilePicker`/`History` API；`ComputePool` 静默失效；WASM 距 1.5 MiB 预算仅余 36 KiB。 | PR: `build-only`；E2E 仅 **`e2e-cron.yml` 每日定时** |
| **Android** | `crates/forma-platform/src/android` + `examples/android-e2e` | `ANativeWindow`、Java `SurfaceView`/`Choreographer`、`BaseInputConnection`、`AccessibilityNodeProvider`（均在 `examples/android-e2e`）。 | `TARGET_RENDER_WIDTH=540` 非原生 DPR；硬编码 `SafeAreaInsets` 与 `gpu_available: true`、`highContrast=false`；无多点触控/手写笔/剪贴板/DnD/权限/深链/折叠屏 `FoldingFeature`/`AChoreographer`；`OnBackInvokedCallback` 不弹栈；失面销毁内存状态。 | **`build-only`** *(缺 NDK 时 `exit 0`)* |
| **iOS** | `crates/forma-platform/src/ios` + `examples/forma-ios-host` (Swift 6) | Rust 侧有 `CAMetalLayer`/`CVPixelBuffer` RAII；Swift 宿主有 `UIWindow`/`CADisplayLink`/`UITextInput`/`FormaAccessibilityElement`。 | **严重断链**：`examples/forma-ios-host/Package.swift` 零依赖 Rust `IosSurface`/`FormaUniffi`；`CADisplayLink` 未设 ProMotion 120Hz；`UITextInput` 光标/选区矩形返回 `.zero`/`[]`；无键盘/剪贴板/DnD/路由/通知/权限/深链/WKWebView。 | **`build-only`** *(`swift test` 仅跑 macOS 宿主)* |

### 专题对比 1：`HarmonyOS-PC` vs `HarmonyOS-Mobile`
- **核查结论：`code_split_detected = false`（零真实代码分流）。**
- 两者共享完全相同的 `cfg(all(target_os = "linux", target_env = "ohos"))` 编译目标、同一个 `EntryAbility`（`examples/forma-ohos-host/entry/src/main/module.json5:7-11` 将 `phone`/`tablet`/`2in1` 合入单一入口）与同一个触控版 `OH_NativeXComponent` C++ 宿主（`forma_xcomponent_napi.cpp:662,737,1199` 仅注册 `DispatchTouchEvent`，无键盘/鼠标/滚轮回调）。
- `HarmonyFormFactor::{Mobile, Pc2In1}` 返回完全相同的 `PlatformCapabilities::PRESENT_PIXELS`（`crates/forma-platform/src/harmonyos/framebuffer.rs:8-23`）；所谓的 PC 适配模块 `desktop_2in1.rs:38-318` 仅包含纯 Rust `ImmersiveTitlebarChain` 校验状态机和 `UdmfDropPayload` DTO，**零原生 `OH_WindowManager` / `setWindowDecorVisible` / `OH_UdmfData` FFI 调用**；CI 与本地脚本（`scripts/test-ohos-hap.sh:21`）全部默认单台手机模拟器 `Mate 90 Pro`。

### 专题对比 2：`Linux X11` vs `Wayland`
- **核查结论：`wayland_present = true`、`x11_present = false`。**
- **Wayland**：存在真实纯 Rust 实现（5,783 LOC，`wayland-client 0.31` + `wayland-protocols 0.32`），支持多窗口、`wl_shm` 呈现、整数 DPI、`wl_pointer`/`wl_keyboard`/`wl_data_device` 及 `zwp_text_input_v3`；但受零 `unsafe` 约束无法向 `wgpu` 暴露 raw handle 导致 `SceneDirect` 恒拒，缺 `wp_fractional_scale_v1`、`xdg_popup`、CSD 拖拽、AT-SPI2 DBus、XDG Portal 与 120Hz VSync（硬编码 60Hz），且 CI 从未在真实合成器下运行。
- **X11**：**完全空白**（零 Xlib/XCB 依赖、零模块、零 XIM/Xdnd/XReparentWindow/GLX 调用），`crates/forma-render/src/gpu_window.rs:47-51,526-532` 中的 `GpuSurfaceSource::X11Window` 是未处理的枚举变体，恒返回 `CapabilityDenied`。GTK4 FFI 后端亦从未在 CI 中编译或测试。

### 专题对比 3：`Web` 与原生端落差
- **渲染与性能断层**：原生 macOS/Windows/Android/iOS 的 Rust 渲染层已具 `wgpu` `SceneDirect` 管线（尽管能力探测存在硬编码），而 Web 的 `WebGpuCanvasTarget` 探测完 `navigator.gpu` 后仍硬编码退回 `Canvas2d`，每帧在**主线程同步**完成排版、Vello CPU 软光栅、整帧 `1120x700` `putImageData` 与 2x 最近邻放大 blit，无 WebGL2/WebGPU 与 `webglcontextlost` 恢复，也无 Web Worker 并发（`ComputePool` 在 `wasm32` 静默失活）。
- **交互与系统能力断层**：IME 候选框锚点固定死锁在 `left:-9999px;top:0`；无跨端 `Notification`、`showOpenFilePicker`、`History::push_state` 抽象封装；`forma-shell-web-demo.wasm` 压缩后 `1,536,068 B`（距 1.5 MiB 预算红线仅剩 2.3% 且未计 JS 胶水）；PR 阻塞 CI 仅执行 `cargo build`，真正运行的 Chrome CDP E2E 只在每日 03:00 UTC 的 `e2e-cron.yml` 触发。

---

## 五、超越 Qt / Flutter / Tauri 的代差差距评估

| 差异化评估维度 | 现状评级 | 对标 Qt / Flutter / Tauri 核心差距与实证依据 |
| :--- | :--- | :--- |
| **微内核与源码可审计性** | **领先（局域）** | `forma-kernel`（8,457 LOC 零依赖 `no_std`）+ `forma-layout`（1,972 LOC `no_std` 零拷贝 Taffy 0.9，`T2-03` **L3 UPHELD**）+ 双前端 40 项一致性契约测试与可复现双构建，优于 Qt/Flutter 庞大运行时。 |
| **AI 语义树与治理审计** | **领先（无头）/ 落后（OS 桥）** | 无头 `forma-ax` MCP、`@eN` 紧凑投影、HITL 门禁与 SHA-256 `audit-*.jsonl` 链领先三者；但 OS 级读屏桥残缺（Linux 零 AT-SPI2、Win 无 UIA Pattern、OHOS/iOS 未接通），`LiveRegion` 被丢弃。 |
| **小体积与冷启动** | **持平偏落后** | 对标 Tauri 系统 WebView 或 Flutter AOT 仍无绝对优势：Web Demo 裸 WASM 达 `4.69 MiB` / `1.54 MiB gzip`（不含 glue），`libforma_ohos_napi.so` 达 `6.1 MiB`，全仓零 CI 体积/冷启动门禁。 |
| **跨端像素一致性** | **落后** | `forma capture --check` 仅比对 `vello_cpu` SHA-256；`glifo 0.6.0` 有 ±1-LSB 历史打包漂移；缺 GPU/Web/模拟器金图；Android（540px）、OHOS（1024px 半缩放）、Web（1x→2x）均非原生像素对齐。 |
| **多窗口与桌面 Shell UX** | **落后** | 仅 Win32/macOS 具备基础多窗口与菜单栏；全仓缺瞬态子窗口/Popup、自定义无边框标题栏融合、系统托盘/全局热键、X11 与鸿蒙 PC 桌面窗口 API，远落后于 Qt 与 Tauri/Flutter 桌面生态。 |
| **原生混合嵌入（WebView/Video/Map）** | **空白** | **8 端全部 `L0`**，零 `WKWebView`/`ICoreWebView2`/`wl_subcompositor`/`XReparentWindow`/`OH_ArkUI_NodeContent`/`SurfaceView` 合成与事件穿透能力，无法承载现代混合应用。 |
| **响应式与 120Hz 调度** | **落后** | 虽有 `FrameScheduler` 与菱形求值内核，但 `Owner` 缺 `Drop`、`mark_check_downstream` 有栈溢出风险；**桌面 macOS/Windows 与鸿蒙两端均无原生 VSync 锁相**，`UnifiedHostLoop` 未接入任何真实宿主。 |
| **开发体验（热重载/Inspector/CI）** | **落后** | `forma dev` 仅重启进程无热重载 RPC；`forma-inspect` 存在硬编码帧耗时与 `gpu_bytes=null`；4 个目标端在 PR CI 中仅 `cargo check`，GPU 与 macOS 平台测试存在静默跳过。 |

---

## 六、分阶段改造路线图（P0 止血 / P1 补齐 / P2 超越）

> 排序铁律：严格按 **“架构返工成本最高 → 最低”** 排序（先底层 ABI/门禁/HAL/渲染管线与协议，后叶子组件）；每一项**强制绑定可机检的验收标准（CLI/CI 命令、零桩规则、阈值，严禁人工目测）**。

### P0 止血期（消除假绿门禁、阻断架构级返工）

| 序号 | 改造项与目标 | 返工成本 | 涉及模块 | 机检验收标准（严禁人工目测） |
| :--- | :--- | :--- | :--- | :--- |
| **P0-1** | **CI 门禁反假绿与真机/适配器断言止血**：彻底消灭 `SKIPPED (no GPU adapter)`、`MainThreadMarker` 静默 return、`test_clipboard` 假测试、`check-android.sh` 无 NDK `exit 0`；将 Windows GPU job、`gtk-ffi` 编译测试、Web Chrome CDP E2E 与 `forma test --matrix-dlp` 升格为 PR 阻塞。 | **极高** | `.github/workflows/ci.yml`、`e2e-cron.yml`、`scripts/check-android.sh`、`crates/forma-render/src/gpu.rs`、`crates/forma-platform/src/macos/` | 1) 全仓 grep `SKIPPED \(no GPU adapter\)` 与测试内 `let Some(_mtm) = MainThreadMarker::new() else { return; }` 命中数 = `0`；<br>2) `ci.yml` 零 `continue-on-error` 且 PR 必跑 Win/Linux/macOS GPU + `gtk-ffi` + Web CDP 冒烟；<br>3) `scripts/check-android.sh` 在无 NDK 环境下返回非 0 退出码。 |
| **P0-2** | **GPU 设备丢失恢复与能力探测去硬编码**：去除 Win32/macOS/Android/iOS `supports_scene_direct()` 硬编码，统一接入真实适配器探测；实现 `set_device_lost_callback` / `on_uncaptured_error` / `webglcontextlost` 与完整 `Device`/`Queue`/`Renderer` 重建状态机；修复 OHOS `AbortBuffer` 泄漏与 `forma-ohos-napi` 空 feature / ABI 版本导出。 | **极高** | `crates/forma-render/src/gpu_window.rs`、`crates/forma-platform/src/{win32,macos,android,ios,harmonyos,web}`、`bindings/forma-ohos-napi/` | 1) 全仓 grep `gpu_available: true` 硬编码命中 = `0`；<br>2) 单测注入模拟 `DeviceLost`/`Outdated`/`webglcontextlost` 断言自动重建成功且零 panic；<br>3) `dlsym` 导出 `forma_ohos_abi_version` 测试通过，且 `cargo check --features ohos-napi` 编译真实 NAPI 绑定非空。 |
| **P0-3** | **内核生命周期、复杂度与调度基座止血**：为 `Owner` 补 `Drop` 防泄漏；将 `mark_check_downstream` 改为迭代式栈 + 深度熔断；消除 `flush_undo`/`detach_deps`/`forma.js` 二次方扫描；修复 `ComputePool` 在 `wasm32` 静默吞错；将 `UnifiedHostLoop` 接通真实帧耗时并接入 macOS/Win32/OHOS 原生 VSync（`CVDisplayLink`/`DwmFlush`/`OH_NativeVSync`）。 | **极高** | `crates/forma-kernel/src/reactive.rs`、`crates/forma-runtime/src/{host.rs,compute.rs}`、`packages/forma-ts/`、`crates/forma-platform/` | 1) 100k 链式 `Memo` 变更零栈溢出；drop 未显式 dispose 的 `Owner` 后槽位计数器回落至 `0`；<br>2) `wasm32` 提交 `ComputePool` 任务不得静默挂起，必返回显式错误或执行 Worker；<br>3) `host.rs` `elapsed_in_frame_ns` 实测值 > `0` 且 120Hz 节拍误差基准纳入 CI 断言。 |
| **P0-4** | **打通 Android / iOS / HarmonyOS-PC 宿主断链与状态保全**：`examples/forma-ios-host/Package.swift` 接入真实 `FormaUniffi`/`IosSurface`；`harmonyos/` 拆出真实 `deviceType` 分流、键鼠/滚轮 XComponent 回调与 `OH_WindowManager` 接口；修复 Android/OHOS 失面销毁应用内存状态；取消 Android `540px` 与 OHOS `1024px` 半缩放硬编码。 | **高** | `examples/forma-ios-host/`、`examples/android-e2e/`、`examples/forma-ohos-host/`、`crates/forma-platform/src/harmonyos/` | 1) `harmonyos` 代码中 `HarmonyFormFactor::Pc2In1` 与 `Mobile` 返回不同 `PlatformCapabilities` 且 `RegisterKeyEventCallback`/`RegisterMouseEventCallback` 符号命中 ≥ `1`；<br>2) 模拟器自动化验证失面重建前后状态 ID 与计数一致、渲染 buffer 尺寸 == `viewport * dpr`。 |
| **P0-5** | **修复关键假绿与吞错漏洞**：Win32 `GetOpenFileNameW` 检查 `CommDlgExtendedError()`；Win32 UIA 实现核心 Pattern（`Invoke`/`Value`/`Toggle`/`SelectionItem`）并补 `catch_unwind`；Linux 补 `AT-SPI2` DBus 最小可用服务线；Web 移除 demo 级假深链，收敛为 `forma-platform` 规范 API。 | **高** | `crates/forma-platform/src/{win32/ffi.rs,linux/,web/}`、`crates/forma-ax/` | 1) `win32/ffi.rs` 不再忽略 `_pattern_id` 与 `CommDlgExtendedError()`（静态检查 + 单测断言错误码透传）；<br>2) Linux 自动化脚本通过 `dbus-send` / `pyatspi` 读取至少 1 个按钮 Role+Name 并触发 Invoke；<br>3) `examples/forma-shell-web-demo` 零独立 `location.hash` 状态机。 |

### P1 补齐期（拉齐 8 端基础体验、零拷贝与体积预算）

| 序号 | 改造项与目标 | 返工成本 | 涉及模块 | 机检验收标准（严禁人工目测） |
| :--- | :--- | :--- | :--- | :--- |
| **P1-1** | **Linux `Wayland` `SceneDirect` + `X11` 双协议补齐 & 零拷贝化**：解决 Wayland raw handle 安全封装接入 `wgpu` 与 `wp_fractional_scale_v1`、`xdg_popup`、CSD 拖拽；立项独立 `linux/x11`（`xcb`/`VkXcbSurfaceCreateInfoKHR`/`XIM`/`Xdnd`）或显式收窄支持矩阵；移除 Wayland 死备份 `pixels` 拷贝与 OHOS/Web 全帧多余拷贝。 | **极高** | `crates/forma-platform/src/linux/`、`crates/forma-platform/src/harmonyos/`、`crates/forma-platform/src/web/` | 1) Linux CI 在 headless `weston`/`cage` + `Xvfb` 中跑通首帧呈现与尺寸调整，零 `CapabilityDenied`；<br>2) 帧拷贝计数探针：Wayland `SceneDirect` 路径 `wl_shm` 写入字节数 = `0`；<br>3) Web 启用 WebGPU/WebGL2 后端并移除无条件 `Canvas2d` 硬编码。 |
| **P1-2** | **体积、内存与 CI 基准门禁闭环**：`bindings/forma-ohos-napi` 与 `forma-uniffi` 补 `opt-level = "z"`/`lto`/`strip`；剥离 Web Demo 中未使用的 `png` 依赖并强制 `wasm-opt -Oz`；所有 `fonts`/`registered_fonts`/`ImageBlobCache`/`DualKawasePipelines` 改为按字节预算 LRU 淘汰；接入 ASan/LSan/Miri 与 `forma bench`。 | **高** | `Cargo.toml`、`bindings/*/Cargo.toml`、`crates/forma-render/`、`crates/forma-text/`、`.github/workflows/ci.yml` | 1) `wasm-opt -Oz` 后 `forma_shell_web_demo.wasm` + glue `gzip-9 <= 1,258,291 B`（1.2 MiB）；<br>2) `libforma_ohos_napi.so` stripped `<= 2,500,000 B`（2.4 MiB）；<br>3) CI 强制跑 `cargo miri test -p forma-kernel` 与 1000 帧稳态模糊/字体压力测试，显存/堆增速 `<= 1%`。 |
| **P1-3** | **全端输入、剪贴板、拖拽、IME 与 i18n/RTL 补齐**：扩展 `NativeEvent` 保留按键身份/修饰键/横滚轮/多点 ID/手写笔字段并接通 OS 光标；打通文本编辑复制粘贴撤销选区与 `RichEditor` 多行；Web 候选窗按光标动态定位；接入 OS Locale 查询、ICU/Fluent 复数目录、Taffy RTL 镜像与非拉丁/Emoji 字体资产。 | **高** | `crates/forma-kernel/src/events.rs`、`crates/forma-runtime/src/text_edit.rs`、`crates/forma-text/`、`crates/forma-layout/`、`crates/forma-platform/` | 1) `NativeEvent` 单测验证多点 ID、Ctrl/Alt/Meta、笔压透传零丢失；<br>2) 文本整形黄金集覆盖 CJK、阿拉伯 RTL BiDi、Emoji ZWJ（缺字 tofu 数 = `0`）；<br>3) 模拟 `ar-SA` locale 断言容器主轴坐标发生镜像翻转。 |
| **P1-4** | **统一桌面 Shell / 移动安全区 / 折叠屏与系统集成 HAL**：补齐 `WindowChromeSpec` 拖拽区/无边框/圆角/resize、OS Popup/Tooltip 子窗口、系统托盘/全局热键、`NSSavePanel`/Portal 文件对话框、系统通知、运行时权限与统一 `Router`/深链；将 `on_avoid_area` 与 `FoldingFeature` 注入布局树。 | **中–高** | `crates/forma-platform/`、`crates/forma-runtime/`、`crates/forma-rust-dsl/` | 1) 8 端接口契约表扫描：每个宣称支持的端在 `platform_capabilities_never_fake_ok` 中均匹配真实调用而非固定 `Err`；<br>2) 安全区/键盘弹出单元测试断言根节点内容区 `inset` 与输入值误差 `<= 1 px`。 |
| **P1-5** | **批量收割 54 项空转能力（低成本补齐）**：基于 3.2 清单，将 `T2`/`T4` 已具 `L2/L3` 的 Flex/Grid、~61 控件、虚拟滚动（先将变高索引升为 Fenwick 树 `O(log N)`）、富文本选区、焦点路由、DLP 主题监听与 `Forma-TS` 目录一次性拉齐，并把 `TsRuntime::reload_script` 接通 `forma dev` RPC。 | **中** | `crates/forma-rust-dsl/`、`packages/forma-ts/`、`crates/forma-cli/src/dev.rs`、`apps/forma-inspect/` | 1) `forma-ts` 控件导出清单与 `forma-rust-dsl` 契约差集 = `0`；<br>2) 10 万条变高虚拟列表单帧滚动耗时基准 `<= 1.0 ms`；<br>3) `forma dev` 热重载测试验证状态信号在脚本重载后保持不变（非进程 PID 变更）。 |

### P2 超越期（构筑超越 Qt / Flutter / Tauri 的代差护城河）

| 序号 | 改造项与目标 | 返工成本 | 涉及模块 | 机检验收标准（严禁人工目测） |
| :--- | :--- | :--- | :--- | :--- |
| **P2-1** | **跨端原生混合视图合成（NativeView / WebView / Video）**：在 8 端引入统一外部纹理/子合成层协议（macOS `WKWebView`/IOSurface、Win32 `ICoreWebView2`/DComp、Wayland `wl_subcompositor`、X11 `XReparentWindow`、OHOS `OH_ArkUI_NodeContent`、Android `SurfaceTexture`/AHB、iOS `CVMetalTextureCache`、Web DOM 叠层），实现 Z-order 交错、圆角裁剪与事件穿透。 | **极高** | `crates/forma-render/`、`crates/forma-platform/`、`crates/forma-runtime/` | 1) 自动化合成测试：验证 UI 悬浮层遮挡原生视图中心点时点击命中 UI 层、透出区命中原生层；<br>2) 视频纹理路径零 CPU `readPixels`/`memcpy`（GPU 计数断言）；<br>3) 圆角/滚动裁剪区域像素对比 SSIM `>= 0.99`。 |
| **P2-2** | **广色域 HDR/EDR 与跨端 GPU 像素回归金图矩阵**：开放 `Rgba16Float`/`Display P3`/EDR 交换链与色彩管理；将 `forma capture --check` 升级为覆盖 Metal/DX12/Vulkan/WebGPU/Canvas2D/软件后端的自动化金图回归与确定性字形图集（消除 `glifo` ±1-LSB 漂移）；修复 Dual-Kawase 批量编码与嵌套模糊。 | **高** | `crates/forma-render/`、`crates/forma-design/`、`crates/forma-cli/`、`tests/` | 1) 跨 GPU/CPU 金图回归 `max_channel_diff <= 2` 且 `SSIM >= 0.995`；<br>2) 连续 1000 帧含 `BackdropBlur` 局部刷新仅重绘脏矩形，且单帧仅提交 `1` 个 `CommandEncoder`；<br>3) macOS/iOS 交换链格式枚举验证支持 P3/HDR 色彩空间。 |
| **P2-3** | **AI 语义树 + 跨端真机闭环验证矩阵**：将 `LiveRegion`、`AxRelation`、`agent_actions` 全链路贯通 AccessKit v3 与 8 端 OS 读屏桥；在 `forma-inspect` 接通真实 `frame_ms`、GPU 显存字节与响应式依赖火焰图；搭建跨端真机/云模拟器自动化矩阵（含鸿蒙 PC/手机双形态），把 “AI 原生可控可测” 打造成超越 Qt/Flutter/Tauri 的核心壁垒。 | **中–高** | `crates/forma-kernel/src/accesskit.rs`、`crates/forma-ax/`、`apps/forma-inspect/`、`.github/workflows/` | 1) `forma-ax` 端到端测试：8 端均可通过统一 `@eN` 协议读取真实 OS 树节点并执行动作（零硬编码/mock）；<br>2) `forma-inspect` 中 `frame_ms` 随负载动态变化且 `memory.gpu_bytes > 0`；<br>3) PR/Nightly 真机矩阵覆盖 `Windows`/`macOS`/`Linux(Wayland+X11)`/`Web`/`Android`/`iOS`/`HarmonyOS-Mobile`/`HarmonyOS-PC`。 |

---

*报告生成说明：本报告由总控编排与验收主代理（Chief Audit Orchestrator）基于 `.audit/` 黑板结构化产物与 Stage 3 红队交叉证伪输出汇总裁决，主代理全程未直接读取业务或引擎源码。*
