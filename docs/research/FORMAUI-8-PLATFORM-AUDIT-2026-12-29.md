# FormaUI 8 消费级平台 + 嵌入式 Linux 深度审计报告（2026-12-29）

> **基线提交**: `7cbc80d`（分支 `feat/wave24-8-platform-p0-and-capabilities`，承接 Wave 23 v1.0 契约锁定）
> **关联文档**: [`README.md`](../../README.md) · [`FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md`](FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md) · [`RELEASE-SIGN-OFF.md`](../acceptance/RELEASE-SIGN-OFF.md)（历史归档） · [`2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md`](../superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md)
> **审计口径**: 以当前 `HEAD 7cbc80d` 源码、`Cargo.toml`/`Cargo.lock`、SDK 头文件与实测产物为准；单元测试、模拟器与虚拟机验证**不等同于**真机/物理板/商店签名 GA。下文 §1–§5 保留 Wave 24 之前的 `7cbc80d` 基线表与根因分析，**Wave 25 增量收敛与实测见 §6，Wave 26 移动端与 HarmonyOS 原生壳层增量与实测见 §7**。

---

## 1. 总体评级结论（8 消费级平台无一达到 Beta/GA）

| 平台 | 诚实评级 | 估算完成度 | 关键证据与核心阻断 |
| --- | --- | :---: | --- |
| **嵌入式 Linux（DRM/KMS + `fbdev` + `evdev`）** | `Pre-GA`（`verified-vm-drm` / `pending-physical-board`） | **~75%** | `vkms` 60.00 FPS / `529 KiB` / `24–33 ms`；缺物理树莓派签收、`forma-embedded-rpi` 缺 `'备'` 字形、无直连条带流式与多点触控、`musl` 静态链接受阻于 `fontconfig` |
| **macOS（AppKit / CoreAnimation）** | `Preview` | **~45%** | 缺 `setReleasedWhenClosed(false)`、最小化/隐藏误杀、`FormaMenuTarget` 悬垂、`Cmd+S` 漏字符且变 `⇧⌘S`、Retina CPU 1× 模糊、Wave 21 删除 `NSTextInputClient`、GPU 窗呈现因 `Rgba8Unorm` 必败 |
| **Web（`wasm32-unknown-unknown`）** | `Preview` | **~40%** | `5.74 MB` gzip（3.65–3.83× 超 `<1.5 MB` 预算）、伪 2× 最近邻 HiDPI、`monotonic_now_ns()` 恒 `0`、4 个旁路队列零消费、`Role::Text => "text"` 非法 ARIA、`FuicWebHost` 半成品 |
| **Linux 桌面（Wayland）** | `Early Preview` | **~30%** | `wayland-client 0.31` 零 `unsafe`、`11.09 MiB` RSS、`wayland-0` `strace` 91/0；但零应用接入、无 SSD/CSD、忽略 `wl_keyboard.keymap`、无 IME/剪贴板/Portal/AT-SPI2/HiDPI/VSync/GPU、3× CPU 拷贝 |
| **HarmonyOS Mobile** | `Prototype` | **~25–30%** | 3 个真实 NDK API 26 CAPI ABI 缺陷（`OhosCursorInfo`、`element_id` 位宽、7 个 `a11y_action_code` 掩码）；`forma-ohos-napi` 空壳；仓内无 ArkTS `XComponent`/`hvigor` 工程 |
| **Windows Win32** | `Prototype` | **~25%** | `Win32Surface` 误自动实现 `Send + Sync`、`WM_CLOSE` 双重销毁、`CLASS_REGISTERED` 竞态、Per-Monitor V2 混用物理/逻辑坐标、无 UIA/深色/Mica/菜单、0 真实 Win32 OS 测试、ARM64 MSVC `rquickjs-sys` 失败 |
| **Android（`NativeActivity`）** | `Prototype` | **~25%** | `hasCode="false"` 仅处理 3/16 `APP_CMD_*`、半分辨率 `540×1200` CPU blit、`IDENT_INPUT` 与 `LOOPER_ID_MAIN` 碰撞、零 `#[cfg(target_os = "android")]` 单测、无 IME/TalkBack/`WindowInsets`/Predictive Back、APK `10.52 MB` 超 `<7 MB` |
| **Linux 桌面（GTK4，遗留）** | `Legacy Preview` | **~20%** | 活体 `215.9 MiB` RSS（8.8× 预算）、丢弃 Ctrl/Alt/Meta 与可打印字符、零 CI 覆盖；X11 后端缺失 |
| **HarmonyOS PC `2in1`** | `Pre-Alpha / Prototype` | **~15–20%** | 与 Mobile 共享 3 个 NDK ABI 缺陷；单例 `adapter` + `resize_all()` 破坏多窗；`MateBook Pro` 自 Wave 6 起未复测；缺 ArkTS 工程与桌面交互验证 |
| **iOS（UIKit / IOSurface）** | `Prototype` | **~15%** | `attach_layer` 未使用 `CALayer`、单缓冲 `CVPixelBuffer` UAF 风险、关窗重开 `WindowId(2)` 永久失败、`Platform::Ios.profile()` 误指 macOS `"dlp-apple-hig"`、零 `UITextInput`/VoiceOver/`CADisplayLink`/SafeArea、仓内无 Xcode/SwiftPM/XCFramework |

> **关键事实**：截至 `7cbc80d`，**8 个消费级 GUI 平台无一达到 Beta 或 GA**。`docs/acceptance/RELEASE-SIGN-OFF.md` 中 Wave 6（`7ce1ce9`）的 `"8/8 GA"` 表格仅作为历史归档保留，已在顶部增加取代横幅。

---

## 2. 五大系统性根因

### 根因一：GPU 窗口呈现实际 0% 可用
- `crates/forma-render/src/gpu_window.rs:230-303` 仅实现 `GpuSurfaceSource::AppleMetalLayer`，其余所有非 Apple 变体一律返回 `FormaError::CapabilityDenied`。
- Apple 路径硬性要求 `wgpu::TextureFormat::Rgba8Unorm`（`gpu_window.rs:292-302`），但 `wgpu-hal 29.0.4` 的 `CAMetalLayer` 从不枚举 `Rgba8Unorm`（仅 `Bgra8Unorm` / `Bgra8UnormSrgb` / `Rgba16Float` / `Rgb10a2Unorm`），导致即使在 macOS 上开启 `--features gpu` 也必然失败。
- `crates/forma-render/Cargo.toml:21` 仅开启 `["metal", "vulkan", "gles"]`，缺少 `dx12` / `webgpu` / `webgl`。Wave 24A 离线实测开启 `dx12` 触发 `error: no matching package named range-alloc found`（`wgpu-hal 29.0.4` 需要未入 `Cargo.lock` 的 `range-alloc`），已干净回退，须在后续依赖评审与联网锁包后引入。

### 根因二：跨平台安全、ABI 与生命周期 P0 缺陷集中
- 详情见 §3 各平台缺陷矩阵（涵盖 `NSWindow` double-free/UAF、OHOS API 26 NDK ABI 不匹配、Win32 `Send + Sync` 与 `WM_CLOSE` 双重销毁、Android `IDENT_INPUT == LOOPER_ID_MAIN` 碰撞、iOS `CVPixelBuffer` 未 retain 与 `WindowId(2)` 死锁等）。

### 根因三：桥接孤岛（实现存在但零生产调用方）
以下关键桥接模块在仓库内已编写，但在应用层或主循环中 **0 个生产调用方**：
- `MacShellBridge::drain_into`
- `WaylandWindowSurface`
- `AndroidSurface::attach_input_queue`
- `WebGpuCanvasTarget`
- `WebSurface::take_environment_events`
- 旗舰工具 `forma-inspect`（`apps/forma-inspect`）与 `forma-hmi-twin`（`apps/forma-hmi-twin`）在全部 8 个消费级平台上仍仅是 headless CLI，无 GUI 宿主接入。

### 根因四：输入法（IME）、快捷键与原生无障碍（A11Y）全线缺口
- 无任一消费级平台具备完整的「候选窗定位 + 组合态提交/取消 + 撤销重做 + 原生快捷键 + 双向语义动作」闭环。
- 多平台丢失修饰键（GTK4/Win32）、漏字符或修饰键错位（macOS `Cmd+S`）、误发取消事件（Win32 IMM32），或删除既有输入客户端（macOS Wave 21 删除 `NSTextInputClient`）。
- 原生屏幕阅读器桥接普遍缺失或仅单向/扁平导出（VoiceOver / UIA / AT-SPI2 / TalkBack / ArkUI Accessibility / WAI-ARIA）。

### 根因五：打包、体积预算、CI 盲区与文档漂移
- `Web` 与 `Android` 超体积预算；`iOS`、`HarmonyOS`、`Win32` 缺少仓内可执行工程或真实 OS 自动化测试；`GTK4` 无 CI 覆盖；`Web` 无 `npm test` 或 PR CI 浏览器 E2E。
- `docs/acceptance/RELEASE-SIGN-OFF.md` 与 `docs/acceptance/evidence/*/manifest.json` 长期停留在 Wave 6 `"8/8 GA"` 描述，与 `README.md` 诚实声明发生漂移（Wave 24A 已在 `RELEASE-SIGN-OFF.md` 顶部补充取代横幅，`evidence/*/manifest.json` 留待后续专项清理或标记归档）。

---

## 3. 12 维度逐项审计明细

| # | 审计维度 | 核心现状与量化证据（`7cbc80d`） |
| :-: | --- | --- |
| **1** | **窗口与生命周期** | macOS：`macos/ffi.rs:351-362` 缺 `setReleasedWhenClosed(false)`（关窗即触发 double-free/UAF）；`macos/surface.rs:506-520` 调用 `ffi::window_visible`（`macos/ffi.rs:666-668`），将最小化/隐藏窗口误判关闭并销毁 `gpu_backend`；`MacSurface` Drop 留下悬垂 `FormaMenuTarget`。<br>Win32：`WM_CLOSE` 立即 `DestroyWindow` 而 `open` 保持 `true`（双重销毁）；`CLASS_REGISTERED` 存在并发竞态；`file_dialog_authorized` 恒为 `false` 且无 setter。<br>Android：纯 `NativeActivity`（`hasCode="false"`），仅处理 3/16 `APP_CMD_*`（退后台直接丢失应用状态）。<br>iOS：`close()` 后重开 `WindowId(2)` 永久失败（与已关闭的 `first_id() == WindowId(1)` 冲突）。<br>HarmonyOS PC `2in1`：单例 `adapter` + `resize_all()` 破坏多窗独立尺寸。<br>Web：重复 `open()` 返回 `InvalidOperation` 而非 `CapabilityDenied`。 |
| **2** | **内存安全、FFI 与线程语义** | Win32：`crates/forma-platform/src/win32/surface.rs:24-36` 内部字段使 `Win32Surface` 错误自动实现 `Send + Sync`，而 Win32 `HWND` 托管于 `thread_local! UI`。<br>HarmonyOS（3 项 vs DevEco API 26 头文件确认的 ABI 缺陷）：① `crates/forma-platform/src/harmonyos/ffi.rs:311-320,402` 伪造栈上 `OhosCursorInfo` 传给实为不透明指针的 `InputMethod_CursorInfo*`（正确为 `OH_CursorInfo_Create`/`Destroy`）；② `ffi.rs:349-352,442` 向 `int32_t` 参数 `OH_ArkUI_AccessibilityElementInfoSetElementId` 误传 `i64`；③ `crates/forma-platform/src/harmonyos/ime_a11y.rs:206-222` 全部 7 个 `a11y_action_code` 位掩码错误（实现 `0x01..0x40`，NDK 实际为 `0x10..0x4000`）。<br>Android：`crates/forma-platform/src/android/surface.rs:30,84,99` `IDENT_INPUT = 1` 与 `crates/forma-platform/src/android/ffi.rs:363` `LOOPER_ID_MAIN = 1` 碰撞；`setBuffersGeometry` 存在未检查的 `u32 as i32` 转换。<br>iOS：`pixel_buffer()` 返回未 retain 指针存在 UAF 风险；`create_iosurface_properties()` 返回 null 时静默丢弃 `IOSurface` 后备。 |
| **3** | **渲染后端与 GPU 呈现** | 全平台实际退化为 CPU 光栅：`gpu_window.rs:230-303` 仅 Apple 分支且强求 `Rgba8Unorm` 必败；`forma-render/Cargo.toml:21` 缺 `dx12`/`webgpu`/`webgl`（`dx12` 受阻于未入锁 `range-alloc`）。<br>macOS Retina CPU 1× 模糊；Wayland 3× CPU 拷贝且无 GPU；Android 半分辨率 `540×1200` CPU blit；iOS `attach_layer` 未使用 `CALayer`、单缓冲不透明 `CVPixelBuffer`；`WebGpuCanvasTarget` 零生产调用方。 |
| **4** | **HiDPI、坐标与安全区** | Win32：Per-Monitor V2 混用物理与逻辑坐标。<br>Web：伪 2× 最近邻缩放而非原生 DPR 光栅。<br>Linux Wayland：无 HiDPI 分数缩放与 `wp_viewporter`。<br>Android：缺 `WindowInsets` 实时监听，仅硬编码半分辨率。<br>iOS：缺 `SafeArea` 动态联动与 iPad 多窗尺寸适配。<br>Embedded Linux：`vkms` 验证固定分辨率，无物理面板多 DPI/多触控标定。 |
| **5** | **帧节拍、VSync 与时钟** | 跨平台普遍依赖软件定时器 `VsyncScheduler`，缺原生 `CADisplayLink`（iOS）/ `CVDisplayLink`（macOS）/ Wayland frame callback / `Choreographer` / `requestAnimationFrame` 强绑定。<br>Web：`monotonic_now_ns()` 在 `wasm32` 恒返回 `0`（Wave 24A 已在 `forma-platform/Cargo.toml` 为 `web-sys` 开启 `Performance` 特性以供后续修复）。 |
| **6** | **输入事件、键盘映射与快捷键** | macOS：`Cmd+S` 将 `'s'` 漏入 `TextInput`，且大写 `setKeyEquivalent` 将 `Cmd+S` 变为 `⇧⌘S`。<br>Win32：仅映射 12 个 VK 且丢弃 Ctrl/Alt/Meta。<br>GTK4：丢弃 Ctrl/Alt/Meta 与可打印字符。<br>Wayland：忽略 `wl_keyboard.keymap`，无 `libxkbcommon` 与按键重复。<br>Web：`pointer_buttons`、`key_modifiers`、`touches`、`env_events` 4 个旁路队列零调用方。<br>Android：无 Predictive Back 回调；`NativeActivity` 键码与手势覆盖不全。 |
| **7** | **IME 与文本输入** | macOS：Wave 21 删除 `NSTextInputClient`，导致原生输入法完全不可用。<br>Win32：IMM32 `WM_IME_ENDCOMPOSITION` 误发 spurious `Cancel` 且存在空 preedit 缺陷。<br>HarmonyOS：`OH_InputMethodProxy_NotifyCursorUpdate` 存在 `OhosCursorInfo` ABI 错配。<br>Linux Wayland / GTK4 / Android / iOS：无完整原生 IME 桥接（无 `text-input-v3` / `InputConnection` / `UITextInput`）。 |
| **8** | **无障碍（A11Y）** | macOS：VoiceOver 缺 `accessibilityParent`、状态属性与变化通知。<br>Win32：0 UIA 实现（`WM_GETOBJECT` 透传）。<br>Linux Wayland：仅存 AT-SPI2 存根。<br>Android：0 TalkBack 语义树导出。<br>iOS：0 VoiceOver 桥接。<br>HarmonyOS：7 个 `a11y_action_code` 掩码全错且 `element_id` 位宽错误。<br>Web：`crates/forma-platform/src/web/aria_mirror.rs:41` 输出非法 WAI-ARIA `Role::Text => "text"`，且镜像仅为扁平单向。 |
| **9** | **系统壳层、主题与桌面集成** | macOS：`MacShellBridge::drain_into` 零生产调用方；无深色/强调色检测（Wave 24A 已补充 `objc2-app-kit/NSAppearance` 特性）。<br>Win32：0 `OsShellBridge`、无 Mica/Acrylic/深色标题栏/原生菜单（Wave 24A 已补充 `windows-sys/Win32_Graphics_Dwm` 特性）。<br>Linux Wayland：无 SSD/CSD、无剪贴板、无 `xdg-desktop-portal`；X11 缺失。<br>iOS：`crates/forma-design/src/platform.rs:97-101` 中 `Platform::Ios.profile()` 误指向 macOS 的 `"dlp-apple-hig"`（而非 `"apple-hig-ios"`）。<br>Android：无 Material You 动态色与系统栏样式。<br>Web：`FuicWebHost` 缺渲染/输入/`check_write_guard`，`attachWebHost` 缺 `requestApproval`。 |
| **10** | **脚本运行时（`rquickjs`）与多语言绑定** | `rquickjs-sys 0.9.0` 仅随包携带 `x86_64/aarch64` macOS/Linux、`x86_64` Windows、`i686`/`loongarch64` Linux 与 `wasm32-wasi*` 预生成绑定，**缺失** Android、iOS、OHOS 与 Windows ARM64 绑定（Wave 24A 已扩展 `crates/forma-runtime-ts/Cargo.toml` 条件启用 `features = ["bindgen"]`，但真机/交叉工具链仍需验证 `libclang`）。<br>Android：设备端未链接 `rquickjs` 与 UniFFI Kotlin（本地 `.kt` 陈旧）。<br>iOS：`rquickjs` 缺 iOS `bindgen` 构建管线。<br>HarmonyOS：`bindings/forma-ohos-napi/Cargo.toml:30` 中 `ohos-napi = []` 为空特性，且缺 `tick`/`render`/input/`set_continuity_state`。 |
| **11** | **性能、内存、包体预算与字体** | Web：`forma_shell_web_demo_bg.wasm` 实测 `5.74 MB` gzip（`5,740,645 B` / `5.59 MiB` binaryen 134，**3.65–3.83× 超 `<1.5 MB` 预算**），根因是 `examples/forma-workbench/Cargo.toml` 特性统一拉入 `NotoSansSC`（`1.47 MiB` gz）+ `NotoSans`（`0.30 MiB` gz）+ ICU4X `cjk-segmentation`（`~1.5–2 MiB` gz），且无动态 Web 字体加载器。<br>Android：APK `10.52 MB`（超 `<7 MB` 预算）；Wave 6 `7ce1ce9` AVD 冷启动 **`758 ms`**（并非早期传闻的 `1080 ms`）；`crates/forma-ax/src/use_cases/query.rs:275` 将 RSS 采样门控为 `cfg!(target_os = "linux")`，误排除 Android。<br>iOS：Wave 6 `.app` `17.76 MB`（`7ce1ce9`）。<br>Linux GTK4：活体 RSS **`215.9 MiB`**（8.8× 预算）；Wayland：`11.09 MiB` RSS。<br>Windows Win32：GUI RSS `45.2 MiB`。<br>Embedded Linux：`529 KiB`、`60.00 FPS`、`24–33 ms`；`forma-embedded-rpi` 缺 `'备'` 字形；`musl` 静态构建受阻于 `fontconfig`。 |
| **12** | **打包工程、测试覆盖与 CI 盲区** | Windows：0 真实 Win32 OS 测试（仅 5 个伪 `0x1234` 句柄单测）；无 MSI/MSIX 打包。<br>Android：0 `#[cfg(target_os = "android")]` 单测。<br>iOS：仓内无 `.app`/Xcode/SwiftPM/`XCFramework` 工程；Simulator 测试不在 CI。<br>HarmonyOS：仓内无 ArkTS `XComponent`/`hvigor` 工程；PC `MateBook Pro` 自 Wave 6 未复测。<br>Linux GTK4：0 CI 覆盖。<br>Web：无 `npm test` 与 PR CI 浏览器 E2E。<br>文档漂移：`RELEASE-SIGN-OFF.md` 与 `evidence/*/manifest.json` 仍标 `"8/8 GA"`（Wave 24A 已修复前者顶部横幅）。 |

---

## 4. 关键历史数据勘误

1. **Android AVD 冷启动**：以 `docs/acceptance/RELEASE-SIGN-OFF.md`（`7ce1ce9`）和实测证据为准，冷启动为 **`758 ms`**（非 `1080 ms`）。
2. **Web gzip 体积**：`forma_shell_web_demo_bg.wasm` 在 binaryen 134 口径下为 `5.74 MB` gzip（`5,740,645 B` / `5.59 MiB`；`web-slim` 核心运行时探针另见 `crates/forma-platform/Cargo.toml` 注释 `824,262 B`）。
3. **macOS `window_visible` 位置**：实际位于 `crates/forma-platform/src/macos/surface.rs:506-520`（调用 `crates/forma-platform/src/macos/ffi.rs:666-668`）。
4. **`Platform::Ios.profile()` 位置**：实际位于 `crates/forma-design/src/platform.rs:97-101`。

---

## 5. 结论与修复路线锚点

在进入任何 Beta/GA 宣称前，必须按优先级执行 **Wave 24（P0 止血与能力解封）→ Wave 25（桌面 GPU/IME/A11Y/Web `<1.5 MB` 收敛）→ Wave 26（移动与鸿蒙原生宿主工程 + 真机硅片签收）**，完整拆分与文件所有权矩阵见 [`2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md`](../superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md)。

---

## 6. Wave 25 收敛与实测增量（`5edc207` / `c4819a3` / `4dfc5d1`）

> **审查与门禁状态**：Wave 25A（`5edc207`，`8 files, +133/-11`）→ 25B（`c4819a3`，`29 files, +5570/-929`）→ 25C-Fix（`4dfc5d1`，`14 files, +571/-69`，关闭独立审查 `dc0f5110` 全部 `2 Critical + 6 Important + Nits`）；最终独立复审 **`APPROVE`**（`0 Critical, 0 Important`，根 `Cargo.lock` `uniffi == 0`）。最终双平台门禁（`gate.sh` + Podman）将于文档提交后立即运行；以下虚拟机 / 模拟器 / Prism 转译数据**不构成**物理硅片或商业签名 GA 签收。

| 平台 | Wave 25 已关闭项（基于 `4dfc5d1`） | 关键实测指标 | 仍开放 / 顺延至 Wave 26 |
| --- | --- | --- | --- |
| **Web（`wasm32`）** | 关闭 `cjk-segmentation`、`embedded-cjk-font`、`parley/complex-scripts` 与 `forma-shell-web-demo` 默认 `embedded-latin-font`（保留 opt-in feature）；补齐 `FuicWebHost`（`CpuBackend::render_rgba()`、`register_font_data`、`dispatch_pointer`/`dispatch_key` 及 5 个 `#[wasm_bindgen]` 导出）；`TextEngine::register_font_data` 驱逐 `ShapeCache` 并注册通用/Hani 回退；`packages/forma-ts` 补齐零依赖 `node --test` | `release-small`：`rustc_wasm` `4,693,737 B`（`gz9 = 1,536,066 B`）、`raw_bindgen` `3,696,922 B`（**`gz9 = 1,313,706 B` / `1.25 MiB`**，低于 `1.5 MiB` `259,158 B` / `253.1 KiB`，较 Wave 24 `5,863,273 B` [`5.59 MiB`] **`-77.6%`**）、`opt_oz`（binaryen 134）`3,280,033 B`（**`gz9 = 1,364,815 B` / `1.30 MiB`**，低于 `1.5 MiB` `208,049 B` / `203.2 KiB`）；Chrome CDP `e2e.mjs` **`E2E PASS`**（`console.error=0 pageerror=0`, `full=5 partial=0 skipped=10`, `wb:theme dark -> high-contrast`, dynamic local font `true`, cross-origin/`data:` rejected `false`, `#case=selection-controls` `+42 ticks / 0 rebuilds / +42 skipped`）；`forma-text` **`33/0`**（default & `--no-default-features`）；`packages/forma-ts` **`6/0 PASS`** | `examples/forma-shell-web-demo` 可选内嵌字体资源（避免默认 404 控制台告警） |
| **Linux 桌面（Wayland）** | 零 `unsafe` SSD 协商（`zxdg_decoration_manager_v1`）、HiDPI `wl_output` 缩放（`commit_shm_frame` 内 `is_multiple_of` + 曼哈顿距离对齐）、`wl_surface.frame` VSync 节拍（100 ms 超时回退，无僵尸 `frame_pacers`）、`forma-workbench --features linux-wayland` 启动入口与统一 `HostLoopState` | `Ubuntu 26.04 ARM64` `wayland-0` GNOME Shell：`forma-platform --features linux-wayland,fbdev --lib` **`114/0`**（含 live SHM roundtrip）；`forma-workbench --features linux-wayland` exit `0`，`1120x700` RGBA PNG（`76,099 B`），**debug 构建**峰值 RSS `182,156 kB`（`~177.9 MiB`，区分于 release 单窗口 RSS） | Wayland GPU `SceneDirect` 受阻于零 `unsafe` 规则（`GpuWindowBackend::attach` 为 `unsafe fn` 且纯 Rust `wayland-backend` 省略 `display_ptr`/`as_ptr`）；`WorkbenchApp` 缺 `RecordedSceneFrame` 与 `set_scale_factor` 访问器 |
| **macOS** | VoiceOver 层级（`accessibilityParent` 主线程 `Weak` 探针验证弱引用/零循环引用，`accessibilityEnabled`/`Focused`/`Selected`/`Value`/`Identifier`，`Role::Tab` 省略 `"0"`/`"1"`，`NSAccessibilityLayoutChangedNotification` 与 `NSAccessibilityFocusedUIElementChangedNotification`，销毁清空子节点）；Retina 实时缩小曼哈顿距离修复（`image_size_points`）；`MacShellBridge::sync_window_chrome` 实现并接线 `drain_into`；`forma-workbench` live 环境信号排空、脏帧循环与 `FORMA_GPU=1` 显式回退日志 | `macos` **`36/0`**、`--features gpu` **`36/0`** | 桌面真机签收 |
| **Windows Win32** | 启用 `wgpu/dx12`（`range-alloc v0.1.5`，`MIT OR Apache-2.0`，根 `Cargo.lock` `uniffi == 0`）；`SetStretchBltMode(hdc, COLORONCOLOR)`；真实 OS 偏好（`RegGetValueW` `AppsUseLightTheme`、`SPI_GETHIGHCONTRAST`、`SPI_GETCLIENTAREAANIMATION`）；安全 `WM_SETTINGCHANGE`（`wparam == 0` 守卫 `lparam`）；原生菜单 `MenuHandle` RAII + `WM_COMMAND`；`Win32ShellBridge`；`SceneDirect` GPU attach；恢复 `clipboard_authorized = true` 默认 | `x86_64-pc-windows-gnu`：`forma-render --features gpu` 与 `forma-platform --features gpu` 均 exit `0`（0 warnings）；`Windows 11` `10.0.26300` **ARM64 Prism 转译 `x86_64`**：`forma-platform` **`120/0`**（`0.93s`），`win32::*` **`27/0`**（`6 bridge` / `9 decode` / `12 surface`） | Win32 UIA 实时树、独显 DX12 真机签收 |
| **嵌入式 Linux RPi** | 重烘焙 `'备'`（`U+5907`，`200/200` 字形，`missing=0`，Flash `20,222 B`，`+136 B`）；采用 `forma_design::embedded_hmi_pack()`；`DirectBackendSink` 直连条带流式（省 `600 KiB` @ `320x240`、`6.0 MiB` @ `1024x768`）；记录 DRM 双缓冲全视口契约；`forma-design` 修复 `use alloc::format;` | `Ubuntu 26.04 ARM64`：`forma-embedded-rpi` **`9/0`**，`--frames 5 --dump-ppm` `1024x768`（`strips=48`, `evdev=11`, `font_flash=20222B`, debug `sustained_fps=31.40`, `2,359,312 B` P6 PPM）；`forma-design --no-default-features --lib` **`107/0`** | 物理树莓派实板签收（`pending-physical-board`） |
| **HarmonyOS / 移动端** | `HarmonyosSurface` 旁路队列增加 256 FIFO 上限与 `x`/`y`/`delta_x`/`delta_y` `is_finite()` 守卫 | macOS **`15/0`**，OHOS 测试编译通过 | ArkTS `XComponent` + `hvigor`、`MateBook Pro` PC `2in1`、Android Kotlin/JNI `SurfaceView` + live `rquickjs`/UniFFI、iOS SwiftPM/`UIWindowScene`/`XCFramework`/Metal `SceneDirect`、真机与商业 AGC 签收 |

---

## 7. Wave 26 移动端与 HarmonyOS 原生壳层收敛与实测增量（`fa6aa14` / `33f8f3e` / `8583506` / `8d2745b`）

> **审查与门禁状态**：Wave 26A（`fa6aa14`）→ 26B（`33f8f3e`，`54 files, +7648/-592`）→ 26C-Fix（`8583506`，`10 files, +233/-66`，关闭审查 `966c431f` 的 `2 Critical + 7 Important` 及 `arch-lint` `[pub-raw-pointer]`）→ 26C-OHOS（`8d2745b`，`scripts/build-ohos-host.sh` `+13/-0`）；最终独立复审 **`APPROVE`**（`0 Critical / 0 Important`，根 `Cargo.lock` `uniffi == 0`）。**Final Dual Gate（`gate.sh` + Podman Linux）待本 docs 提交后立即执行**；以下模拟器 / 仿真器实测数据**不构成**物理真机硅片或商业 AGC 签收（`pending-physical-board` / `pending-commercial-agc`）。

| 平台 / 主题 | Wave 26 已关闭项 | 关键实测指标（`8583506` / `8d2745b`） | 仍开放边界（post-Wave 26） |
| --- | --- | --- | --- |
| **iOS（`27.2` Sim `iPhone 18 Pro` / Xcode `27.3` / Swift `6.4.4`）** | `crates/forma-platform/src/ios/`：Metal `SceneDirect`（`GpuWindowBackend::attach`，`gpu_backend` drop-first）、`UITextInput` IME、`IosSafeInsets`、`set_scale_factor`、256 FIFO 环境与语义动作队列、VoiceOver AccessKit 桥接、`push_touch_*` 有限值与 active-open 守卫；新增 Swift 6 `examples/forma-ios-host`（`UIWindowScene` + `CAMetalLayer` + `CADisplayLink` + `UITextInput` + VoiceOver） | `swift test` **`7/7`**、`iphonesimulator` Swift 6 `-typecheck` 0 warnings；`scripts/check-ios-rquickjs.sh` exit **`0`**（`aarch64-apple-ios-sim`）；`scripts/build-ios-xcframework.sh --sim-only` exit **`0`**（`FormaUniffi.xcframework`：`libforma_uniffi.a` `42M`、`Headers/FormaUniFFIFFI.h`、`Headers/module.modulemap`、`swift/FormaUniFFI.swift`）；live `iPhone 18 Pro`（`8583506`）：`forma-platform` **`135 passed, 0 failed, 0 ignored`**（`2.30s`），**`ios::*` `22/22`** | 物理 iOS 真机签收（`pending-physical-board`） |
| **Android 15（`pixel7_api35` / NDK `27.2.12479018`）** | `crates/forma-platform/src/android/`：`SceneDirect` GPU（`gpu_backends` 按窗同步尺寸，`ANativeWindow_release` 前 drop）、JNI 就绪的触摸/按键/IME/Predictive Back/`AndroidSafeInsets`/Material You `DynamicAccentChanged`/256 FIFO 环境与 AccessKit 桥接；`examples/android-e2e` 升级为纯 Java `FormaActivity` + `FormaSurfaceView`（`Choreographer`、`WindowInsets`、`OnBackInvokedCallback`、`BaseInputConnection`、`AccessibilityNodeProvider`、Material You `system_accent1_500`、`NativeWindowGuard` RAII、`MAX_JNI_UTF16_LEN`、严格 FIFO 排空、按 NDK 27.2 `jni.h` 核验 vtable 下标） | `scripts/check-android.sh` exit **`0`**（`rquickjs/bindgen` on `aarch64-linux-android`）；`scripts/check-android-run.sh`（`8583506`）exit **`0`**（`1m19s`）：**10 步交互式移动 Workbench v2 PASS**，`libforma_android_e2e.so` `3,982,328 B`，`classes.dex` `14,892 B`，**`forma-e2e.apk` `4,006,416 B`（`~3.82 MiB`，低于 `< 7 MB` = `7,340,032 B` 预算 `3,333,616 B`）**，4 个 `PT_LOAD` 段均 `0x4000`（16 KiB）对齐，`e2e_env dark=false hc=false reduced=false accent=Some([96, 118, 172, 255])`，`e2e_safe_area top=51.8 right=0.0 bottom=24.0 left=0.0`；live `pixel7_api35`（`8583506`）：`forma-platform` **`124 passed, 0 failed, 0 ignored`**（`0.48s`），**`android::*` `23/23`** | 自动化 `check-android-run.sh` 未注入 `e2e_back` 返回键、`preview.case_id` 打印待修复；物理 Android 真机签收（`pending-physical-board`） |
| **HarmonyOS NEXT（API `26`，`Mate 90 Pro` Mobile & `MateBook Pro` PC `2in1`）** | `bindings/forma-ohos-napi`：`#![deny(unsafe_code)]`、`CpuBackend` `render_session_rgba`、`register_font_data`、IME、深色模式、有限矩形守卫 `accessibility_summary`；新增 Stage `XComponent` + `hvigor` `examples/forma-ohos-host` 与 `scripts/build-ohos-host.sh`（`phone`/`tablet`/`2in1`，`"continuable": true`，`g_draw_mutex` -> `g_mutex` 锁序消除 `OHNativeWindow*` UAF，`onContinue` `REJECT (1)`，`napi_unwrap` 异常清除，打包 `libc++_shared.so` `1,262,504 B`，签名 `.hap` `~1.70 MB`） | `forma-ohos-napi` **`5/0`**；`forma-runtime-ts` OHOS `rquickjs/bindgen` exit **`0`**（`19.60s`）；`MateBook Pro` `scripts/test-ohos-hap.sh`（`8583506`）exit **`0`**（`80s`）：**`DLSYM_SUMMARY ok=5/5`**，**`FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5`**，`JS_RUNPROBE rc=0`；`scripts/build-ohos-host.sh --sign-and-test`（`8d2745b`）双端 exit **`0`**：`Mate 90 Pro`（`w=1280 h=2598 stride=5120 dark=0`）、`MateBook Pro`（`w=2091 h=1324 stride=8364 dark=0`），均输出 `FORMA_OHOS_HOST_READY rust_so=1`、`FORMA_OHOS_SURFACE_CREATED`、`FORMA_OHOS_FRAME_PRESENTED`、`FORMA_OHOS_XCOMPONENT_ONLOAD` | `forma_xcomponent_napi.cpp` 当前通过 `OH_NativeWindow` 渲染首帧，完整 JS→Rust 渲染待在 `DEPENDENCY-REGISTRY.md` 登记 `napi-ohos`/`napi-derive-ohos`；可选 `libforma_ohos_host.so` `-static-libstdc++`；商业 AGC（`pending-commercial-agc`）与真机签收（`pending-physical-board`） |
| **UniFFI 与证据口径对齐** | 修复 `scripts/gen-uniffi-bindings.sh` 与 `scripts/build-ios-xcframework.sh` 在 `bindings/forma-uniffi` 内执行 `uniffi-bindgen`（遵循 `uniffi.toml`，零宿主符号链接）；全部 8 份 `docs/acceptance/evidence/*/manifest.json` 标记为 `"status": "historical-stage6c-snapshot"` 与 `"superseded_by": "docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md"` | 全新 v0.33.0 绑定：`forma-uniffi` **`29/0`**，Swift `FormaUniFFI` typecheck OK，Python import OK，根 `Cargo.lock` `uniffi == 0`；8/8 `manifest.json` 合法 JSON；`spec04_workbench.rs` **`20/0`**（保留完整产物体积/SHA/性能校验） | 桌面/嵌入式遗留项不变：Win32 UIA 实时树、Wayland GPU `SceneDirect` + `WorkbenchApp` `RecordedSceneFrame`/`set_scale_factor`、可选 `forma-shell-web-demo` 内嵌字体资源、物理板签收 |

---

## 8. Wave 27 八平台能力收敛与实测增量（`f10caa4` / `9b2df5a` / `796905d`）

> **审查与门禁状态**：Wave 27A（`f10caa4`，`windows-sys` COM 特性 + 计划，`Cargo.lock` 未改动）→ 27B（`9b2df5a`，`24 files, +3523/-333`）→ 27C-Fix（`796905d`，`3 files, +61/-10`，关闭审查 `1548e4ea` 全部 `2 Important + 1 Nit`）；最终独立复审 **`APPROVE`**（`0 Critical / 0 Important`）。**Final Dual Gate（`gate.sh` + Podman）待本 docs 提交后立即执行**；以下模拟器 / 仿真器 / ARM64 Prism 转译数据**不构成**物理真机硅片或商业 AGC 签收（`pending-physical-board` / `pending-commercial-agc`）。

| 平台 / 主题 | Wave 27 已关闭项 | 关键实测指标（`796905d`） | 仍开放边界（post-Wave 27） |
| --- | --- | --- | --- |
| **HarmonyOS NEXT（API `26`，`Mate 90 Pro` & `MateBook Pro` 模拟器）** | 新增 `bindings/forma-ohos-napi/src/capi.rs`（12/12 `unsafe extern "C"` 符号、`catch_unwind`、`lib.rs` 保持 `#![deny(unsafe_code)]`、`arch_lint.rs` 单文件破例）；删除重复 C++ `RenderFormaInitialFrame`/`FHMC`；启用 `-static-libstdc++`（不再打包 `libc++_shared.so`，`libforma_ohos_host.so` 未压缩省 `845 KiB`） | `forma-ohos-napi` **`6/0`**；live `Mate 90 Pro`（`41s`，签名 `.hap` `10,626,858 B`，含随 `forma-platform` 默认特性嵌入 `libforma_ohos_napi.so` `10,044,256 B` [`~10.0 MB` / `9.58 MiB`] 的 Latin+CJK 字体）：**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=1280 h=2598 stride=5120 dark=0 ax=3`**；live `MateBook Pro`（`56s`，第 1 次遭遇瞬态模拟器/`hdc` 掉线后重试通过，签名 `.hap` `10,626,893 B`）：**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=2090 h=1324 stride=8360 dark=0 ax=3`** | `napi-ohos`/`napi-derive-ohos` 登记以打通 JS→Rust 直接 NAPI 绑定；可选解耦 `forma-ohos-napi` 默认特性将 `.hap` 由 ~10 MB 缩至 `<2 MB`；物理真机（`pending-physical-board`）与商业 AGC（`pending-commercial-agc`） |
| **Windows Win32（`Windows 11` `10.0.26300` ARM64 Prism 转译 `x86_64`）** | 真实 COM `IRawElementProviderSimple` + `WM_GETOBJECT`（`UiaRootObjectId`）+ 27 个 `Role` 编译期核验 `UIA_*ControlTypeId` 映射 + `Win32ShellBridge::drain_into` AccessKit 转发（仅统计 `Ok(())` 已应用更新） | macOS `win32` **`20/0`**；`x86_64-pc-windows-gnu --features gpu`：`forma-render` 与 `forma-platform` exit `0` / 0 warnings，`forma-workbench` `x86_64-pc-windows-gnu` exit `0`；live Prism：`forma-platform` **`140/0`**（`0.72s`）、**`win32::*` `36/0`**（`0.09s`）、全部 6 个目标 COM/AccessKit/bridge 测试 `ok` | 物理 x64/独显 DX12 真机与 Narrator/Inspect.exe 实测（`pending-physical-board`） |
| **桌面 `WorkbenchApp` `SceneDirect` + HiDPI** | `WorkbenchApp::render_scene_frame`、`sync_shell_fonts_to_target`、`set_scale_factor` | `forma-workbench --features gpu` **`6/0`**、`spec04_workbench` **`20/0`**；macOS live `FORMA_GPU=1` exit `0`，`1120×700` PNG（`82,502 B`）；Metal `CAMetalLayer` 已挂载，因后台/无头窗口 `acquire failed: Occluded` 优雅回退至 `CpuPixels`（非非遮挡 swapchain 直呈） | `gpu_window.rs` 将 `Occluded` 视为瞬态而非永久回退 CPU；Wayland GPU `SceneDirect`；非遮挡原生桌面 GPU 交互验收 |
| **Android 15（`pixel7_api35` 模拟器）** | `nativeTick` 排空 IME/环境 FIFO；`AndroidManifest.xml` 添加 `android:enableOnBackInvokedCallback="true"`；`check-android-run.sh` 注入 Back 按键并校验 `preview.case_id` | live `pixel7_api35`（`74s`）：**`e2e_back count=1`**，`extracted ax-tree.json: 27 shell nodes, case=ergonomic-form-card`，**`forma-e2e.apk` `4,010,512 B`（低于 `< 7 MB` 预算 `3,329,520 B`）**，4× `0x4000` 16 KiB `PT_LOAD`，`[android-e2e] PASS: e2e_input=9` | 物理 Android 真机签收（`pending-physical-board`） |
| **Web（`wasm32`）与基础设施** | `index.html` 裸 `/` 零 404；新增可复现 `scripts/check-web-e2e.sh`；`formaLoadFont` 加固；`surface_core.rs` 消除 5 目标编译警告；Swift `Int.min`/半代理对修复；`scripts/cross-check.sh` 统一 Podman `-v forma-cc-target:/target -e CARGO_TARGET_DIR=/target`；`scripts/check-ios-rquickjs.sh` POSIX `shlex` 单引号转义 | `scripts/check-web-e2e.sh`（`30s`，exit `0`）：`raw_gz9 = 1,313,699 B`（余量 `259,165 B`），`opt_gz9 = 1,364,810 B`（余量 `208,054 B`），`E2E PASS`，裸 `/` 0 errors/404s，`#case=selection-controls` `rebuilds_700ms=0`，`packages/forma-ts` **`6/0`**；`aarch64-apple-ios-sim --features gpu` 0 warnings；`swift test` **`8/8`** | 物理 RPi/移动端/桌面真机签收（`pending-physical-board`） |
