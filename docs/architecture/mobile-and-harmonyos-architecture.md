# FormaUI 移动端（iOS / Android）与鸿蒙全场景（HarmonyOS Mobile / HarmonyOS PC）深度架构设计规范

> **SSOT 对账说明（ADR-018 / Wave R0–R4）**：本文为历史架构设计基线，现行分层拓扑、依赖边界与命名均以 [FORMAUI-ARCHITECTURE-MASTER.md](./FORMAUI-ARCHITECTURE-MASTER.md) 为准。  
> 多端壳层已收敛至统一 `crates/forma-platform`，设计语言体系收口为可组合 `Theme` + `ControlSkinSpec`（移除旧版 4 个遗留 trait）。  
> 工具面、MCP（单一 JSON-RPC 2.0 协议）与工程门禁统一由 `forma-ax` / `forma-cli` 承载。

> **基准日期**：2026 年 12 月 9 日  
> **上游关联文档**：
> - [FormaUI 总体架构蓝图](./FORMAUI-ARCHITECTURE-MASTER.md)
> - [核心引擎与人体工学 API 设计规范](./core-engine-and-ergonomic-api.md)
> - [五大平台设计语言与四轴自适应架构规范](./platform-design-languages-and-adaptive-architecture.md)
> - [AI-Native Harness 与治理体系规范](./ai-native-harness-and-governance.md)
> **文档定位**：将 FormaUI 的六层解耦架构全面扩展至 **iOS 27**、**Android 16/17**、**鸿蒙移动端（HarmonyOS 5.1 / 6.0+，覆盖直板/双折/三折/阔折/平板）** 以及 **鸿蒙 PC 端（HarmonyOS PC / `2in1`，覆盖笔记本/台式机/MateBook Fold 折叠双屏电脑）**，实现“一套语义原语代码，横跨 8 大目标终端、7 套官方平台设计语言包（DLP），零 WebView、零 JIT 合规、AI 原生闭环”。

---

## 目录

1. [全场景演进定位：从 5 端扩展至 8 端 7 套官方 DLP](#1-全场景演进定位从-5-端扩展至-8-端-7-套官方-dlp)
2. [移动端统一内核与合规基线（iOS 27 × Android 16/17）](#2-移动端统一内核与合规基线ios-27--android-1617)
   - [2.1 iOS 27 壳层桥接（`forma-shell-ios`）与 Apple HIG Liquid Glass 2.0](#21-ios-27-壳层桥接forma-shell-ios与-apple-hig-liquid-glass-20)
   - [2.2 Android 16/17 壳层桥接（`forma-shell-android`）与 Material 3 Expressive](#22-android-1617-壳层桥接forma-shell-android与-material-3-expressive)
   - [2.3 移动端双轨运行时与商店合规红线（无 JIT / 16KB 页对齐 / 内存限额）](#23-移动端双轨运行时与商店合规红线无-jit--16kb-页对齐--内存限额)
3. [鸿蒙底座统一架构：`forma-shell-ohos` 极薄 ArkTS 壳 + Rust 原生核心](#3-鸿蒙底座统一架构forma-shell-ohos-极薄-arkts-壳--rust-原生核心)
   - [3.1 渲染管线：`OH_ArkUI_SurfaceHolder` + `OHNativeWindow` + Vulkan/GLES](#31-渲染管线oh_arkui_surfaceholder--ohnativewindow--vulkangles)
   - [3.2 Rust 交叉编译工具链（`aarch64-unknown-linux-ohos` + `ohos-rs`）](#32-rust-交叉编译工具链aarch64-unknown-linux-ohos--ohos-rs)
   - [3.3 无障碍、输入法与安全区桥接（`OH_ArkUI_AccessibilityProvider` / `OH_InputMethod` / `AvoidArea`）](#33-无障碍输入法与安全区桥接oh_arkui_accessibilityprovider--oh_inputmethod--avoidarea)
4. [鸿蒙移动端专项设计（`harmonyos-mobile` DLP × 一多与全形态折叠）](#4-鸿蒙移动端专项设计harmonyos-mobile-dlp--一多与全形态折叠)
   - [4.1 鸿蒙 HDS 沉浸光感（Immersive Light）设计语言包](#41-鸿蒙-hds-沉浸光感immersive-light设计语言包)
   - [4.2 一多 15 格二维断点与三折叠（Mate XT）/ 阔折叠（Pura X）自适应](#42-一多-15-格二维断点与三折叠mate-xt-阔折叠pura-x自适应)
   - [4.3 鸿蒙特色原生能力：分布式接续 `onContinue`、实况窗（Live View）与触感反馈](#43-鸿蒙特色原生能力分布式接续-oncontinue实况窗live-view与触感反馈)
5. [鸿蒙 PC 端专项设计（`harmonyos-pc` DLP × 自由多窗 × 键鼠穿越 × 折叠双屏电脑）](#5-鸿蒙-pc-端专项设计harmonyos-pc-dlp--自由多窗--键鼠穿越--折叠双屏电脑)
   - [5.1 自由多窗、沉浸式自定义标题栏五步链与窗口三键避让](#51-自由多窗沉浸式自定义标题栏五步链与窗口三键避让)
   - [5.2 Desktop Extension Kit：顶部状态栏托盘、底部 Dock 快捷栏与三层菜单体系](#52-desktop-extension-kit顶部状态栏托盘底部-dock-快捷栏与三层菜单体系)
   - [5.3 键鼠悬停光效（`hdsEffect` 点光源/流光）、三次分发键盘流与快捷键](#53-键鼠悬停光效hdseffect-点光源流光三次分发键盘流与快捷键)
   - [5.4 UDMF 跨应用/跨端拖拽、键鼠穿越与 PC 持久化文件授权](#54-udmf-跨应用跨端拖拽键鼠穿越与-pc-持久化文件授权)
   - [5.5 多屏 DPI 动态适配与折叠电脑（MateBook Fold）双屏/八指虚拟键盘态](#55-多屏-dpi-动态适配与折叠电脑matebook-fold双屏八指虚拟键盘态)
6. [四端核心能力、设计语言与工程预算横向对比总表](#6-四端核心能力设计语言与工程预算横向对比总表)
7. [AI-Native 双协议打通：Forma `@action` ↔ MCP × 鸿蒙小艺意图 / 智能体框架（HMAF）](#7-ai-native-双协议打通forma-action--mcp--鸿蒙小艺意图--智能体框架hmaf)
8. [无头 CI、设备真机调试与全端自动化验证闭环（`forma` × `hvigorw` × `hdc`）](#8-无头-ci设备真机调试与全端自动化验证闭环forma--hvigorw--hdc)
9. [可溯源官方参考资料索引](#9-可溯源官方参考资料索引)

---

## 1. 全场景演进定位：从 5 端扩展至 8 端 7 套官方 DLP

在前序跨端架构中，FormaUI 已确立 **macOS / Windows / Linux / Web** 及移动端的五套基础设计语言包。本规范正式将 **鸿蒙移动端（HarmonyOS Mobile）** 与 **鸿蒙 PC 端（HarmonyOS PC / `2in1`）** 提升为**官方一等公民平台**，补齐全球全场景跨端拼图。

### 1.1 官方 7 套平台设计语言包（DLP）矩阵

| DLP 标识 | 目标终端 | 核心设计语言基线（2026） | 核心材质与动效特征 | 宿主壳层核心职责 |
| :--- | :--- | :--- | :--- | :--- |
| `apple-hig-2026` | macOS 27 + **iOS 27 / iPadOS 27** | Apple HIG（Liquid Glass 2.0） | 实时折射玻璃 + 连续透明度滑块、临界阻尼弹簧、胶囊/同心圆角 | `UIWindowScene`、`NSGlassEffectView`、全局菜单栏、Core Haptics、`UITextInput` |
| `windows-fluent2` | Windows 11 | Microsoft Fluent 2（WinAppSDK 2.0） | `SystemBackdropElement`（Mica/Acrylic）、Fast-out 曲线、双层焦点环 | Win32 窗口、Snap Layouts、系统托盘、UIA |
| `android-m3-expressive` | **Android 16 / 17** | Material 3 Expressive | 动态取色（Material You）、`Spatial`/`Effects` 双弹簧、35 种几何形变、预测返回 | `SurfaceView`、Edge-to-Edge `WindowInsets`、Jetpack `FoldingFeature`、`InputConnection` |
| `gnome-adwaita` | Linux 桌面 | GNOME 51 / Libadwaita 1.10 | 扁平层次、`AdwBreakpoint` 单窗收敛、XDG 强调色 Portal | Wayland/X11、XDG Portals、AT-SPI2 |
| `web-adaptive` | 现代 Web | W3C DTCG 2025.10 + Interop 2026 | CSS Anchor / Popover / View Transitions、渐进 WebGPU/Wasm | 浏览器历史/剪贴板/影子无障碍 DOM |
| **`harmonyos-mobile`** | **鸿蒙手机 / 双折 / 三折 / 阔折 / 平板** | **2026 HDC 沉浸光感（Immersive Light）+ HDS** | 3 档光感强度 × 5 级材质（`Ultra_Thin~Ultra_Thick`）、一多 15 格断点、三折悬浮 `HdsTabs` | Stage `UIAbility`、`OH_ArkUI_SurfaceHolder`、`AvoidArea`、`onContinue` 接续、Live View、Intents/HMAF |
| **`harmonyos-pc`** | **鸿蒙电脑（`2in1`：笔记本 / 台式机 / MateBook Fold）** | **HarmonyOS PC 桌面规范 + 沉浸光感 + `hdsEffect`** | 自由多窗、点光源悬停（`pointLight`）+ 边缘流光、窗口三键自动避让、高密度生产力排版 | `Desktop Extension Kit`（状态栏/Dock）、`window.startMoving()`、UDMF 跨端拖拽、持久化 `FileShare`、双屏/虚拟键盘避让 |

> **关键设计原则**：鸿蒙移动端与鸿蒙 PC 端**共享底层 `forma-shell-ohos` 原生引擎与 Rust 交叉编译链**，但在 L5 设计语言层拆分为 **`harmonyos-mobile`** 与 **`harmonyos-pc`** 两套独立调优的官方 DLP（如同 macOS 与 iOS 共享 Apple 底座却遵循截然不同的桌面/移动交互人体工学），确保“同一套业务代码在 Mate XT 手机与 MateBook Fold 电脑上都毫无违和感”。

---

## 2. 移动端统一内核与合规基线（iOS 27 × Android 16/17）

移动端不同于桌面的核心约束在于：**严格的系统沙盒与商店审核红线（无 JIT / 16KB 页对齐 / 内存上限）**、**高频手势与可变刷新率功耗控制（ProMotion / ARR）**、**复杂形态跳变（折叠铰链 / 分屏 / 自由窗口）**以及**软键盘同步动画与无障碍营养标签合规**。

```text
┌────────────────────────────────────────────────────────────────────────────┐
│  FormaUI 业务代码（Forma-TS 预编译字节码 或 Forma-Rust 原生 AOT 静态库）       │
├────────────────────────────────────────────────────────────────────────────┤
│  L4–L6 forma-kernel + forma-ui + 四轴自适应引擎 + EI-01~08 + forma-mcp      │
├─────────────────────────────────────┬──────────────────────────────────────┤
│  forma-shell-ios (Swift/ObjC++薄壳) │  forma-shell-android (Kotlin/JNI薄壳) │
│  · UIWindowScene (iOS 27 强制)      │  · Activity + SurfaceView            │
│  · CAMetalLayer → wgpu Metal 4      │  · ANativeWindow → wgpu Vulkan/ANGLE │
│  · CAMetalDisplayLink (ProMotion)   │  · ARR + ANativeWindow_setFrameRate  │
│  · UITextInput + UIKeyboardGuide    │  · BaseInputConnection + InsetsAnim  │
│  · UIAccessibilityContainer         │  · AccessibilityNodeProvider / AK    │
│  · CoreHaptics + SwiftPM 分发       │  · OnBackInvokedDispatcher + WindowM │
└─────────────────────────────────────┴──────────────────────────────────────┘
```

### 2.1 iOS 27 壳层桥接（`forma-shell-ios`）与 Apple HIG Liquid Glass 2.0

1. **强制 `UIScene` 生命周期与自由窗口重建**：
   - 严格适配 Xcode 27 / iOS 27 SDK 要求，默认脚手架全面基于 `UIWindowScene` / `UISceneDelegate` 启动（弃用旧 `AppDelegate` 窗口模式）。
   - 监听 `UIWindowScene` 与宿主 `UIView` 的 `bounds` 和 `safeAreaInsets` 实时变更即时重建 `wgpu` Metal Swapchain——绝不假设 `supportedInterfaceOrientations` 或全屏锁定（适配 iPad 自由窗口、Mac iPhone Mirroring 及未来折叠形态）。
2. **Metal 4 + ProMotion 120Hz 节能调度**：
   - `wgpu` 通过 `SurfaceTargetUnsafe::CoreAnimationLayer` 直接绑定 `CAMetalLayer`，并利用 Metal 4 Residency Set 降低每帧提交开销。
   - 脚手架自动在 `Info.plist` 注入 `CADisableMinimumFrameDurationOnPhone = true`，并通过 **`CAMetalDisplayLink`** 与 `preferredFrameRateRange` 按内核脏状态动态升降频：静止期降频至 `10–24 Hz`，常规滚动 `60–80 Hz`，高优先物理弹簧/拖拽切至 `120 Hz`。
3. **Liquid Glass 2.0 融合与 EI-02 可读性护栏**：
   - `SurfaceRole::Chrome` / `Transient` 在 iOS 27 上优先读取系统连续透明度滑块值 `glass_opacity ∈ [0.0, 1.0]`，系统级浮层/导航栏可选挂接原生玻璃背景材质，内容区采用预编译光学折射 + 背景亮度方差采样着色器；一旦背景文字对比度跌破 `APCA Lc ≥ 75` 或用户开启“降低透明度”，自动触发 EI-02 雾度抬升。
4. **文本编辑、触感与无障碍营养标签**：
   - 宿主 `FormaMetalView` 原生实现 `UITextInput` + `UITextInteraction` + `UIKeyboardLayoutGuide`，完整托管 CJK 组合输入（`markedTextRange`）、系统放大镜、选区手柄与听写，并实时回传 `caretRect` 给 `forma-text`。
   - 交互语义原语自动映射 `CoreHaptics`（轻点/切换/破坏性警示三级触觉）；无障碍层通过 `UIAccessibilityContainer`（待 `accesskit_ios` 从 `0.1.x` 成熟后平滑统一）导出与 MCP 同源的虚拟节点树，原生满足 App Store **Accessibility Nutrition Labels** 全 9 项指标（含 200%+ Dynamic Type、VoiceOver、Reduced Motion）。

### 2.2 Android 16/17 壳层桥接（`forma-shell-android`）与 Material 3 Expressive

1. **Vulkan 首选管线 + 帧卡顿闭环（Android 17 QPR2）**：
   - 通过 `SurfaceView` → `ANativeWindow` → `wgpu` Vulkan 后端渲染（老旧 GPU 回退至 ANGLE/GLES3）；在 Android 17 QPR2 (SDK 37.2+) 自动挂接 `SurfaceView.registerOnJankDataListener()`，将系统级 `JankData` 实时回灌至 L6 `forma-mcp` 性能剖析工具，让 AI Agent 可直接观测真实掉帧归因；并在浮层区域联动 `SurfaceView.setBlurRegions()`。
2. **ARR 自适应刷新率（Android 16/17）**：
   - 启动时通过 `Display.hasArrSupport()` 与 `Display.getSuggestedFrameRate()` 探测设备能力；渲染线程按动画活跃度直接调用 NDK `ANativeWindow_setFrameRateWithChangeStrategy()` 动态声明目标帧率，并默认开启 `Window.setFrameRatePowerSavingsBalanced(true)`。
3. **Predictive Back（预测性返回）原生路由联动**：
   - `forma-ui` 的 `NavigationStack` 与 Android 16+ `OnBackInvokedDispatcher` 深度绑定：
     - **栈深度 > 1**：注册进度感知回调，将手指滑动进度 `progress ∈ [0, 1]` 实时驱动 Rust 侧页面跟手缩退与物理弹簧回弹；
     - **栈深度 == 1（根页）**：**内核自动注销拦截回调**，并将返回控制权无阻交回系统，保证 Android 16+ 原生 `back-to-home` 预测动画 100% 流畅，同时用 `PRIORITY_SYSTEM_NAVIGATION_OBSERVER` 做无侵入状态保存。
4. **零 opt-out 折叠屏、大屏与软键盘逐帧动画**：
   - 面向 Android 17（移除大屏/折叠屏 opt-out，2027-04 Google Play 强制验收）从第一天即强制支持任意宽高比、旋转、分屏、桌面窗口与 App Bubble；通过 Jetpack `WindowInfoTracker.windowLayoutInfo()` 将 `FoldingFeature`（`bounds` / `orientation` / `FLAT|HALF_OPENED` / `isSeparating`）注入四轴自适应引擎的 **Axis 1 铰链信号**，在桌面悬停态自动将播放/预览区与控制区分离避开折痕。
   - Edge-to-Edge 强制开启，通过 `WindowInsetsAnimation.Callback` 实现键盘弹起与自绘内容区的逐帧零撕裂同步；自定义 `BaseInputConnection` 适配 Android 17 新增的 `TextAttribute.isTextSuggestionSelected()` 与 `AccessibilityEvent.setTextChangeTypes()`。
   - 无障碍直接集成成熟的 **`accesskit_android`（v0.7.4+）** 映射 `AccessibilityNodeProvider`，同步支持 Android 16 新增的 `setSupplementalDescription()`、`setFieldRequired()`、`setExpandedState()` 与高对比度轮廓文字监听。

### 2.3 移动端双轨运行时与商店合规红线

| 合规与工程红线 | 强制要求（2026–2027） | FormaUI 架构级保障方案 |
| :--- | :--- | :--- |
| **Apple App Store 无 JIT 与代码执行合规** | DPLA 3.3.1(B)（2025-10 修订）+ 审核指南 2.5.2：禁止 `MAP_JIT` 申请与下发改变核心功能的代码 | `Forma-TS` 嵌入纯字节码解释器 **`QuickJS-NG`**（构建期预编译为 `.qbc` 随包静态打包，**零 JIT、零 `MAP_JIT`、严格 W^X**）；禁止生产包热下发改变业务边界的逻辑；`Forma-Rust` 全量 AOT 静态编译为 `XCFramework` 经 SwiftPM 分发 |
| **Android 16 KB 内存页强制红线** | Google Play 自 **2027-02-01** 起拒收不支持 16 KB 页的 64 位更新 | `forma build --target android` 强制校验 NDK ≥ r28、AGP ≥ 8.5.1，自动注入 `-Wl,-z,max-page-size=16384`，并在 `forma-arch-lint` 禁止硬编码 `4096` 页常量，CI 自动跑 `readelf -l` 验证全部 `PT_LOAD p_align ≥ 0x4000` |
| **Android 17 更安全的原生 DCL（Safer Native DCL）** | API 37+ 强制动态加载 `.so` 只读不可覆写 | 所有 Rust/QuickJS 原生代码随 APK `lib/arm64-v8a/` 打包直载，零运行时下载释放 `.so` |
| **Android 17 应用内存上限与低内存回收** | Android 17 按设备总 RAM 严格执行内存上限 | `forma-render` 内置有界纹理/字形图集池（移动端默认上限 ≤ 48 MB），接入 `onTrimMemory` / `didReceiveMemoryWarning` 一键释放离屏缓存与压缩 `ShapeCache` |

---

## 3. 鸿蒙底座统一架构：`forma-shell-ohos` 极薄 ArkTS 壳 + Rust 原生核心

鸿蒙原生系统（HarmonyOS 5.1 / 6.0+，无 AOSP 兼容层）采用 **Stage 模型（`UIAbility` / `WindowStage`）+ ArkTS + Native NDK（musl libc）**。FormaUI 针对鸿蒙移动与鸿蒙 PC 设计统一的 **`forma-shell-ohos`** 底座，采用**“极薄 ArkTS Stage 壳（< 300 行模板代码，由 CLI 自动生成）+ Rust Native 核心（`libforma_ohos.so`）”**架构，避免开发者手写繁琐的 ArkTS/N-API 胶水。

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│  ArkTS 极薄系统入口壳（forma cli 自动维护，业务开发者无需手写 ArkTS）             │
│  · EntryAbility (UIAbility) ：生命周期 / onContinue 接续 / Want / WindowStage  │
│  · Index.ets ：承载单一根 NodeContent / XComponent 宿主 + 系统能力桥接代理      │
│  · System Bridges ：Desktop Extension Kit / FilePicker / FileShare / UDMF    │
│                     LiveView / Intents Kit / Agent Framework Kit (HMAF)      │
└───────────────────────────────┬──────────────────────────────────────────────┘
                                │  ohos-rs (napi-ohos 零拷贝异步通道 + 回调注册)
┌───────────────────────────────▼──────────────────────────────────────────────┐
│  libforma_ohos.so（aarch64-unknown-linux-ohos / x86_64 模拟器，Rust Tier 2）  │
│  · Surface 托管 ：OH_ArkUI_SurfaceHolder + OH_ArkUI_SurfaceCallback           │
│  · GPU 渲染     ：OHNativeWindow → wgpu Vulkan (VK_OHOS_SURFACE) / EGL GLES3  │
│  · 输入与无障碍 ：OH_InputMethod (主线程回调) + OH_ArkUI_AccessibilityProvider │
│  · 内核与业务   ：forma-kernel + Forma-TS (QuickJS-NG) / Forma-Rust + MCP     │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 3.1 渲染管线：`OH_ArkUI_SurfaceHolder` + `OHNativeWindow` + Vulkan/GLES

1. **全面采纳官方新基线，告别旧式 `OH_NativeXComponent` 陷阱**：
   - 依据 HarmonyOS 5.1 / 6.0 官方最新规范，旧式 `OH_NativeXComponent` 依赖构造期硬编码 `id` 与 `libraryname`、销毁时序脆弱且缺失高级手势/无障碍直连；`forma-shell-ohos` 全面采用 **`OH_ArkUI_SurfaceHolder` + `OH_ArkUI_SurfaceCallback` + `ArkUI_NodeHandle`** 新一代原生托管管线。
   - 通过 `ArkUI_XComponentSurfaceConfig` 显式声明不透明标志优化系统合成，并在 `OnSurfaceCreated` / `OnSurfaceChanged` / `OnSurfaceDestroyed` 回调中以严格互斥锁与代数句柄保护 `OHNativeWindow*` 生命周期，根绝野指针崩溃。
   - 通过 `ArkUI_NodeHandle` 原生接入可变帧率（`SetFrameRate`）与系统高级手势（长按、系统拖拽起手）。
2. **Vulkan 1.3 首选 + GLES 3.0 兜底**：
   - 首选后端：`wgpu` 启用 `VK_USE_PLATFORM_OHOS`，声明 `VK_KHR_SURFACE_EXTENSION_NAME` 与 `VK_OHOS_SURFACE_EXTENSION_NAME`，以 `VK_STRUCTURE_TYPE_SURFACE_CREATE_INFO_OHOS` 调用 `vkCreateSurfaceOHOS` 创建 `VkSurfaceKHR`，直接运行 **Vello Sparse Strips** 管线；在支持设备上可选挂接 HarmonyOS 6.0+ **XEngine / Graphics Accelerate Kit** 实现高刷低功耗渲染。
   - 兜底后端：老旧或虚拟 GPU 自动退化至 `OHNativeWindow` → `EGLNativeWindowType`（GLES3）或 `vello_cpu` 软件光栅化，确保全机型 100% 可点亮。

### 3.2 Rust 交叉编译工具链（`aarch64-unknown-linux-ohos` + `ohos-rs`）

- **零配置 `forma build --target ohos` 封装**：
  - 自动探测或拉取 Rust Tier 2 目标 `aarch64-unknown-linux-ohos`（真机纯 64 位 `arm64-v8a`）与 `x86_64-unknown-linux-ohos`（DevEco 模拟器）。
  - 自动生成 musl 交叉链接包装器（封装 HarmonyOS Native SDK `clang`，透传 `-target aarch64-linux-ohos`、`--sysroot=<ohos-sdk>/native/sysroot` 与 `-D__MUSL__`），开发者无需手动编写 `.cargo/config.toml` 或 `CMakeLists.txt`。
  - 集成 **`ohos-rs`（`napi-ohos` + `napi-derive-ohos`）** 自动注册 N-API 模块并生成 `.d.ts` 声明，异步调度默认对齐 `tokio` 或轻量 `ohos-ffrt`。

### 3.3 无障碍、输入法与安全区桥接

1. **无障碍（`OH_ArkUI_AccessibilityProvider`）**：
   - 基于 `ArkUI_NodeHandle` 调用 `OH_ArkUI_AccessibilityProvider_Create(handle)` 并注册 `OH_ArkUI_AccessibilityProviderCallbacksWithInstance`（支持多窗口多实例，这对鸿蒙 PC 自由多窗尤为关键）。
   - 将 `forma-kernel` 的稳定 `NodeId` 语义树直接映射响应 `FindAccessibilityNodeInfosById`、焦点查询与操作指令；主动状态变化通过 `OH_ArkUI_SendAccessibilityAsyncEvent` 上报，并通过 Rust **RAII Drop Guard** 封装 `Create`/`Destroy` 成对释放，彻底消灭 Native 内存泄漏。
2. **输入法（`OH_InputMethod`）**：
   - 封装四层 NDK 头文件（`inputmethod_controller_capi.h`、`text_editor_proxy_capi.h`、`inputmethod_proxy_capi.h` 及 `text_config/cursor_info/avoid_info`），利用 Rust 状态机严格锁定 `Create → Attach → Interact → Detach → Destroy` 生命周期。
   - 强制调用 **`OH_TextEditorProxy_SetCallbackInMainThread`** 将全部输入法回调收敛至 UI 主线程，规避 C API 非线程安全风险，完美支持鸿蒙系统中文/多语种输入法、光标定位与软键盘避让。
3. **安全区与避让区（`AvoidArea`）**：
   - 监听 `windowClass.on('avoidAreaChange')`，统一采集全部 5 类避让区域（`TYPE_SYSTEM`、`TYPE_CUTOUT`、`TYPE_SYSTEM_GESTURE`、`TYPE_KEYBOARD`、`TYPE_NAVIGATION_INDICATOR`），自动执行 `px2vp` 换算后实时写入四轴自适应引擎的 **Axis 1 `SafeInsets`**；并在 `module.json5` 按需声明 `avoid_cutout: "true"`。

---

## 4. 鸿蒙移动端专项设计（`harmonyos-mobile` DLP × 一多与全形态折叠）

### 4.1 鸿蒙 HDS 沉浸光感（Immersive Light）设计语言包

`forma-dlp` 新增官方设计语言包 **`harmonyos-mobile`**（遵循 W3C DTCG 2025.10 规范），深度还原 2026 HDC 确立的鸿蒙视觉与交互体系：

- **沉浸光感材质映射**：
  - 将 FormaUI 五类 `SurfaceRole` 精准映射至鸿蒙 5 级沉浸光感材质（`Ultra_Thin` / `Thin` / `Regular` / `Thick` / `Ultra_Thick`），并实时订阅系统 3 档光感强度设置（默认均衡档），在折射率、边缘高光与透明度之间平滑插值，同时受内核 **EI-02（`APCA Lc ≥ 75`）** 实时亮度方差兜底。
  - 标题栏支持与滚动位置联动的三种原生模糊动效策略（通用模糊、过渡模糊、渐变模糊，对齐 `HdsNavigation` `ScrollEffectType`）。
- **排版、图标与物理动效**：
  - 字体默认接入 **HarmonyOS Sans（鸿蒙黑体）** 与统一圆角/间距阶梯；系统图标族映射至 **`HarmonyOS Symbol`**（支持多色与层级动效）；物理弹簧参数对齐方舟图形弹簧曲线，并在 `Reduced Motion` 下遵守 EI-05 归零空间位移。
- **语义原语结构投影**：
  - `Navigation` 原语自动按窗口断点演进为：窄屏底部导航栏 / **三折双屏及三屏态悬浮磨砂 `HdsTabs`（搭配分区 `HdsTabsMiniBar`）** / 宽屏分栏（单栏 → 双栏 → 三分栏，对齐 `HdsSideBar` + `HdsNavigation`）。

### 4.2 一多 15 格二维断点与三折叠（Mate XT）/ 阔折叠（Pura X）自适应

FormaUI 的四轴自适应引擎原生吸收鸿蒙“**面向窗口而非设备类型**”的一多理念，在 Axis 1 中直接内建与鸿蒙官方完全对齐的 **5 × 3 = 15 格二维断点矩阵**：

| 横向宽度断点（`vp`） | `HEIGHT_SM`（横向宽窗） | `HEIGHT_MD`（类方形窗） | `HEIGHT_LG`（纵向窄窗） | 典型鸿蒙移动形态 |
| :--- | :--- | :--- | :--- | :--- |
| **`xs`**（`< 320`） | 极简卡片 | 紧凑小窗 | 穿戴/迷你小窗 | 悬浮极小窗 / 阔折叠外屏极窄态 |
| **`sm`**（`[320, 600)`） | 横屏分栏 | **阔折叠小外屏（Pura X）** | 直板手机 / 三折叠单屏态 | 单栏底导航 + 半模态 Sheet |
| **`md`**（`[600, 840)`） | 宽屏双栏 | **双折叠展开 / 三折叠双屏态 / 阔折叠展开** | 竖屏平板分栏 | 双栏分栏 + 悬浮 `HdsTabs` + 跟手弹窗 |
| **`lg`**（`[840, 1440)`） | 横屏平板 / **三折叠三屏态（Mate XT）** | 折叠电脑竖态 | 大平板竖屏 | 三分栏（`HdsSideBar`）+ 侧边辅助栏 |
| **`xl`**（`≥ 1440`） | **鸿蒙 PC（MateBook Pro / 展开态 Fold）** | 超宽屏多窗 | 超大外接竖屏 | 自由多窗 + 桌面高密度排版（自动切 `harmonyos-pc`） |

**折叠专项人体工学适配**：
- **三折叠（Mate XT 9 种折叠态）**：通过 `forma-shell-ohos` 订阅折叠姿态、左右铰链角度与握持信号；在双屏/三屏展开态自动激活**智感握姿偏移**、**跟手弹窗（Anchor to Touch）**与**跟手半模态**，底部 `HdsTabs` 切换为悬浮磨砂胶囊避免误触边缘，外接键盘时立即切入 Axis 2 `Keyboard` 焦点环模式。
- **阔折叠 / 阔直板（Pura X 系列）**：针对小外屏到宽比例内屏的高宽比剧烈跳变，由 `forma-kernel` 保留节点树与 Signals 维持完整业务与滚动锚点状态，零重建即时重算 15 格二维断点，严禁任何硬编码设备宽高。

### 4.3 鸿蒙特色原生能力：分布式接续 `onContinue`、实况窗与触感

FormaUI 将鸿蒙独有的跨设备与系统级体验抽象为可选的 **Capability 插件（L4 扩展 Trait `ServicePlugin`）**，业务代码通过声明式 API 一行接入，在非鸿蒙平台自动静默降级为无操作：

1. **分布式接续（`forma.continuity` ↔ `async onContinue`）**：
   - 天然复用 `forma-kernel` 的**确定性状态检查点（`CheckpointSnapshot`）**！
   - 当用户发起手机 → 平板 → 鸿蒙 PC 接续时，`forma-shell-ohos` 自动分级迁移：
     - **快照 `< 100 KB`**：直接序列化进 `wantParam` 毫秒级随路传输；
     - **快照 `≥ 100 KB`**：自动写入 `@kit.ArkData` `distributedDataObject`，由 `async onContinue` 严格 `await save()` 完成后再返回 `OnContinueResult.AGREE`（杜绝官方警示的“拉起丢数据”坑）；媒体/附件自动映射至 `distributedFilesDir`（绝不传递本机绝对路径或 FD）。
   - 对端设备在 `onCreate` / `onNewWant` 恢复 `CheckpointSnapshot`，并立即依据目标终端（如从手机 `sm` 接续至鸿蒙 PC `xl`）按新 DLP 无缝重排界面。
2. **实况窗（`forma.liveActivity` ↔ Live View Kit / iOS Live Activities）**：
   - 统一封装鸿蒙 **Live View Kit** 与 iOS Live Activities 的实时状态契约（出行、外卖、航班、赛事等合规场景）；在鸿蒙侧内置 **Push Kit 远端更新 Token 桥接**（规避本地进程被挂起导致实况窗停更）并由 `forma-arch-lint` 校验权限与模板合规。
3. **打包与上架合规**：
   - `forma build --target ohos --release` 统一产出 **App Pack（`.app`）**（直板/双折/三折/阔折/平板共享单一 `products/default` HAP，PC 可按需复用同一 HAP 或独立 `products/pc` HAP），强制校验全量 `arm64-v8a` `.so` 对齐、证书 `.cer` / Profile `.p7b` 一致性、`compatibleSdkVersion` 可见范围及所有 `user_grant` 权限的 `reason` 字段完整性。

---

## 5. 鸿蒙 PC 端专项设计（`harmonyos-pc` DLP × 自由多窗 × 键鼠穿越 × 折叠双屏电脑）

2025–2026 年鸿蒙电脑（`deviceTypes: ["2in1"]`，涵盖 MateBook Pro / 擎云 HM650 台式机 / MateBook Fold 18 英寸折叠双屏电脑）已形成完整且鲜明的桌面交互范式。FormaUI 通过 **`harmonyos-pc` DLP + `forma-shell-ohos` PC 桥接模块**，让同一套语义代码在鸿蒙 PC 上获得媲美原生的桌面生产力体验。

### 5.1 自由多窗、沉浸式自定义标题栏五步链与窗口三键避让

1. **原生自由多窗优先**：
   - `forma build --target ohos-pc` 自动在 `module.json5` 注入 `deviceTypes: ["2in1"]` 与 `supportWindowMode: ["floating", "fullscreen", "split"]`（彻底规避误落入 1:1 / 9:18 兼容模式的陷阱）。
   - 窗口尺寸与位置由 `AppShell({ window: { minSize, maxSize, rememberRect: true } })` 声明，自动映射至 `window.setWindowLimits()` 与 API 14+ `windowStage.setWindowRectAutoSave()`，并保持 `metadata` 与 `onWindowStageCreate` 参数一致消除启动闪跳。
   - 多窗口支持通过 `forma.window.open()` 创建独立主窗、`WindowType.TYPE_FLOAT` 顶层悬浮窗或 API 20+ 电脑端画中画（PiP，运行时由 `PiPWindow.isPiPEnabled()` 探测）。
2. **沉浸式自定义标题栏五步自动化链**：
   - 当业务代码声明 `AppShell({ titleBar: "immersive" })` 时，`forma-shell-ohos` 自动执行官方标准五步链：
     1. 调用 `mainWindow.setWindowDecorVisible(false)` 隐藏系统默认标题栏背景、保留右上角原生三键（放大/缩小/关闭及 hover 分屏菜单）；
     2. 调用 `mainWindow.setWindowDecorHeight(56)` 同步标题栏高度；
     3. 调用 `mainWindow.setDecorButtonStyle({ buttonIconSize: 24 })` 对齐页面顶部工具图标尺寸；
     4. 订阅 `mainWindow.on('windowTitleButtonRectChange')` 与 `on('avoidAreaChange')`，将右上角系统三键真实矩形写入 Axis 1 `TitleBarInsets`，`AppShell` 顶栏自动加等宽安全 `padding` 避让，窗口失焦时同步置灰；
     5. 在标题栏空白拖拽热区的按下事件中**原生调用 `window.startMoving()`**（API 14+/15+ 支持跨扩展屏流畅拖动与 `stopMoving()`），严禁使用卡顿且不可跨屏的 `moveWindowTo()` 模拟拖动！

### 5.2 Desktop Extension Kit：顶部状态栏托盘、底部 Dock 快捷栏与三层菜单体系

鸿蒙 PC 的顶部栏承担**系统状态栏与托盘**职责（不同于 macOS 共享全局 App MenuBar），底部为**快捷栏（Dock）**。FormaUI 的桌面壳层语义原语在 `harmonyos-pc` 上自动投影至 HarmonyOS 6.0+ **`@kit.DeskTopExtensionKit`**：

- **系统托盘（`TrayIcon` → `statusBarManager`）**：
  - 自动生成并注册 `StatusBarViewExtensionAbility`，运行时先通过 API 26+ `isStatusBarCapabilitySupported()` 探测能力；
  - 支持左键弹出自绘业务快操面板（`QuickOperation` + `updateQuickOperationHeight()`）、右键多级菜单（`StatusBarGroupMenu` + API 24+ 双图标精细刷新）、API 22+ 悬停提示（`updateStatusBarHoverTips()`）及 API 26+ `onIconHover()` 联动。
- **底部 Dock 分组与右键快操（`DockBadge / DockGroup` → `quickBarManager`）**：
  - 自动执行 `isQuickBarCapabilitySupported()` → `getQuickBarGroups()` 去重（规避重复 `groupKey` 错误码 `1020210005`）→ `addQuickBarGroup()` → `setWindowToGroup(ctx, String(winId), groupKey)`，并将应用快捷动作注册为 `addQuickTask()`。
- **三层原生菜单体系**：
  - ① 窗口顶栏内嵌菜单（对齐 `HdsNavigation`）；② 任意交互组件声明 `contextMenu` 自动绑定右键/长按上下文菜单（`bindContextMenu`）；③ 脱离具体组件的命令面板/全局菜单映射至 API 18+ `promptAction.openMenu()`。

### 5.3 键鼠悬停光效（`hdsEffect`）、三次分发键盘流与快捷键

1. **PC 级悬停与沉浸光影**：
   - 当 Axis 2 检测到 `PointerKind::Mouse | Trackpad` 时，交互原语自动激活桌面悬停态（对齐 `.hoverEffect(Auto/Scale/Highlight)`）与高密度紧凑布局；在自绘渲染管线中以预编译 GPU 着色器精准复刻 HarmonyOS 6.0+ **`hdsEffect`** 的**点光源悬停照亮（`pointLight` 扩散高光）**、**按压阴影（`pressShadow`）**与**边缘流光（`EdgeFlowLight`）**，并在滚动容器内自动节流光源计算以保稳态 120 FPS（且在 `getSystemMaterialTypes()` 低档设备上自动降级）。
   - 坐标体系原生消费 API 20+ 多屏全局坐标（`globalDisplayX`/`globalDisplayY`），清晰区分鼠标连续跟踪（`onMouse`）、手写笔悬浮（`SourceTool.Pen` / `onHoverMove`）与统一点击。
2. **三次分发键盘流与跨端快捷键映射**：
   - `forma-shell-ohos` 严格对接鸿蒙键盘三次分发顺序：`onKeyPreIme`（优先于输入法，同时用于密码输入安全拦截防明文泄漏）→ IME 消费 → `onKeyEventDispatch` / `onKeyEvent` 与焦点走焦（`tabIndex` / `tabStop` / `nextFocus`）。
   - 业务代码只需声明平台无关语义快捷键（如 `Shortcut.Primary("S")`、`Shortcut.PrimaryShift("P")`）：在 macOS 自动映射 `Cmd+S`，在 Windows / Linux / **HarmonyOS PC** 自动映射 **`Ctrl+S`** 并对接系统 `.keyboardShortcut()` 语义，同时完整兼容鸿蒙电脑系统快捷键体系与 **EI-04 键盘焦点闭环**。

### 5.4 UDMF 跨应用/跨端拖拽、键鼠穿越与 PC 持久化文件授权

1. **统一拖拽与“键鼠穿越”零代码透明支持**：
   - FormaUI 的 `DragSource` / `DropTarget` 原语在鸿蒙侧原生封装 **`@kit.ArkData` UDMF（`UnifiedData` / `UnifiedRecord` / `UniformDataType`）**。
   - 多选拖拽遵循官方建议上限（≤ 500 项）并在选中态增量构造记录；大文件与跨设备拖拽自动启用 API 18+ **`setDataLoadParams()`** 延迟供数，接收端通过 **`event.startDataLoading(DataSyncOptions)`** 异步落盘至 `distributedFilesDir` 并把实时进度通过 `Signal<TransferProgress>` 喂给 UI，零阻塞主线程。
   - 正因严格遵守 UDMF 标准与合法可读 URI 规范，**鸿蒙电脑与鸿蒙平板/手机之间的「键鼠共享（键鼠穿越）」拖拽与分布式剪贴板无需业务写一行网络代码即可开箱透明工作！**
2. **PC 原生文件选择器与持久化权限生命周期托管**：
   - `forma.fs.pickFile()` / `pickFolder()` / `saveFile()` 在鸿蒙 PC 上映射 `@kit.CoreFileKit` 的 `picker.DocumentViewPicker`（含 PC 专属 `DocumentSelectMode.FOLDER` 文件夹选择与 `authMode` 定向授权）及 3D 公共目录 API（`Environment.getUserDownloadDir/DocumentDir/DesktopDir`）。
   - 针对鸿蒙“Picker 临时权限重启失效”的核心工程痛点，FormaUI 内置 **`FormaPersistVault`** 自动托管完整持久化闭环：
     1. `canIUse('SystemCapability.FileManagement.AppFileService.FolderAuthorization')` 探测 + `FILE_ACCESS_PERSIST` 校验；
     2. 获权后自动调用 `fileShare.persistPermission()`（C++：`OH_FileShare_PersistPermission`）并加密登记 URI；
     3. 下次应用启动访问该 URI 时**按需惰性调用 `fileShare.activatePermission()`**（严格遵守官方禁止盲目全量激活规范），并在移除文档时自动 `revokePermission()`；
     4. 自动在 `module.json5` 声明 API 24+ `ohos.fileshare.supportPreservePersistentPermission` 支持卸载重装权限保留，并兼容 API 26.0.1+ 外接 U 盘/TF 卡拔插 30 天持久化权限自动恢复。

### 5.5 多屏 DPI 动态适配与折叠电脑（MateBook Fold）双屏/八指虚拟键盘态

1. **多屏异构 DPI 与真实可用区追踪**：
   - 按窗口当前 `mainWindow.getWindowProperties().displayId` 调用 `display.getDisplayByIdSync(displayId)` 获取当前所在屏真实分辨率与 DPI（兼容 MateBook Pro `3120×2080` 内置屏至擎云 HM650 `136–400 DPI` 外接 4K 显示器）；
   - 订阅 `display.on('add' | 'remove' | 'change')`、API 23+ `onChangeWithAttribute` 以及 `displayClass.on('availableAreaChange')`，窗口跨屏拖动瞬间无缝重算像素密度、重建字体图集清晰度并按真实 `getAvailableArea()` 约束弹窗不越界。
2. **折叠双屏电脑（MateBook Fold 18"）全形态自适应**：
   - 布局严禁判断机型型号，默认由 15 格横纵断点驱动（展开态 `xl` 等效大屏笔记本，其余态 `lg` 等效平板）。
   - 针对折叠专属交互，通过 `display.isFoldable()` + `getFoldStatus()` + `on('foldAngleChange')` + `getCurrentFoldCreaseRegion()` 将中轴物理折痕区注入 Axis 1，提供语义原语 `FoldSplitLayout`（对齐 `FoldSplitContainer`）：
     - **全屏展开态（180°）**：完整大屏桌面工作台；
     - **半折悬停态（90°–150°）**：上下半屏自动逻辑分离，上屏呈现预览/主画布、下屏呈现工具栏/时间轴并精确避让中轴折痕；
     - **八指虚拟键盘 / 吸附物理键盘态**：监听 `AvoidAreaType.TYPE_KEYBOARD` + `availableAreaChange` 自动将活动工作区与全部模态/浮层（`KeyboardAvoidMode.DEFAULT`）收敛至上半逻辑屏，确保输入框与确认按钮 100% 不被下半屏虚拟键盘遮挡。

---

## 6. 四端核心能力、设计语言与工程预算横向对比总表

| 工程维度 | iOS 27（移动端） | Android 16/17（移动端） | 鸿蒙移动端（HarmonyOS 5/6） | 鸿蒙 PC 端（HarmonyOS PC / `2in1`） |
| :--- | :--- | :--- | :--- | :--- |
| **宿主薄壳层** | `forma-shell-ios`（Swift + `UIScene`） | `forma-shell-android`（Kotlin + JNI） | `forma-shell-ohos`（极薄 ArkTS Stage + `ohos-rs`） | 复用 `forma-shell-ohos` + `Desktop Extension Kit` |
| **原生图形 Surface** | `CAMetalLayer` → `wgpu` Metal 4 | `SurfaceView` (`ANativeWindow`) → `wgpu` Vulkan | `OH_ArkUI_SurfaceHolder` (`OHNativeWindow`) → `wgpu` Vulkan (`VK_OHOS_SURFACE`) | 同左 + 多窗口独立 `VkSurfaceKHR` |
| **高刷与节能调度** | `CAMetalDisplayLink` + ProMotion 120Hz | ARR + `ANativeWindow_setFrameRate` | `ArkUI_NodeHandle` `SetFrameRate` + XEngine | 120Hz 自由多窗 + 失焦降频置灰 |
| **官方设计语言包** | `apple-hig-2026`（Liquid Glass 2.0） | `android-m3-expressive`（双物理弹簧） | **`harmonyos-mobile`**（沉浸光感 + HDS） | **`harmonyos-pc`**（沉浸光感 + `hdsEffect` 点光源） |
| **形态与折叠适配** | 自由缩放窗口 + Dynamic Island + SafeArea | 零 opt-out 任意缩放 + `FoldingFeature` 铰链 | 一多 15 格断点 + 三折 9 态 / 阔折外内屏 | 自由多窗 + 沉浸三键避让 + MateBook Fold 双屏/虚拟键盘 |
| **系统级输入与无障碍** | `UITextInput` + `UIAccessibilityContainer` | `InputConnection` + `accesskit_android` | `OH_InputMethod` + `OH_ArkUI_AccessibilityProvider` | 三次键盘分发 + `keyboardShortcut` + 多实例无障碍 |
| **特色系统与跨端能力** | CoreHaptics / Live Activities / 营养标签 | Predictive Back / `JankData` / `setBlurRegions` | 分布式 `onContinue` / 实况窗 / 小艺意图 & HMAF | 状态栏托盘 / Dock / UDMF 键鼠穿越拖拽 / 持久化 `FileShare` |
| **合规硬红线** | 零 JIT（QuickJS-NG 字节码）/ 强制 `UIScene` | 16KB 页对齐（2027-02）/ 只读 `.so` DCL | 纯 64 位 `arm64-v8a` / `.app` 统一签名 / 权限 `reason` | 声明 `"2in1"` 禁兼容模式 / 按需 `activatePermission` |
| **包体与内存预算** | IPA 增量 `< 6 MB`；空闲 `< 35 MB` | 单 ABI APK `< 7 MB`；空闲 `< 40 MB` | HAP 原生增量 `< 7 MB`；空闲 `< 35 MB` | PC HAP `< 8 MB`（TS）/ `< 6 MB`（Rust）；单窗 `< 25 MB` |

---

## 7. AI-Native 双协议打通：Forma `@action` ↔ MCP × 鸿蒙小艺意图 / 智能体框架（HMAF）

FormaUI 在 L6 层的杀手级创新在于**“一次声明业务语义意图，自动投影至全生态 AI 协议”**——开发者编写一次标准的 `action({ name, description, risk, input, run })`，构建编译器即自动完成三路协议投影：

```text
                        ┌─→ [全平台通用] 应用内嵌 MCP Server (stdio / Streamable HTTP)
                        │     供 Claude Code / Cursor / Codex 调试、操作与自验证
  FormaUI 业务 @action ─┼─→ [鸿蒙系统意图] 自动生成 insight_intent.json + Intents Kit 装饰器
  (Schema + 语义描述 +   │     接入小艺语音推荐、全局本地搜索与意图直达
   RiskTier + HITL)     └─→ [鸿蒙智能体生态] 自动生成 Agent Framework Kit (HMAF) Function 契约
                              无缝联动 HarmonyOS 6+ 小艺开放平台与应用内 FunctionComponent
```

1. **零重复维护消除协议漂移**：
   - 在鸿蒙平台，`forma build --target ohos` 自动扫描所有标记 `exposeToSystem: true` 的 `@action`，在编译期合成全工程唯一的 `src/main/resources/base/profile/insight_intent.json` 与 Intents Kit 桥接声明，确保自然语言描述、参数 Schema 与应用真实业务逻辑 100% 同步（零幻觉）。
2. **统一内核级 HITL 安全边界**：
   - 无论是外部开发期编码 Agent 通过 MCP 调用，还是用户通过小艺智能体（HMAF）在运行期触发，`risk: "mutating" | "destructive"` 动作均经由 `forma-kernel` 的不可绕过 HITL 审批盾进行二次确认与安全审计日志落盘，彻底防护跨应用提示词注入。
3. **跨端状态无缝移交 AI 上下文**：
   - 当鸿蒙手机通过 `onContinue` 将当前任务接续至鸿蒙 PC 时，紧凑语义树快照（`@eN`）与正在进行的 AI 会话上下文可随 `distributedDataObject` 同步流转，用户可在电脑大屏上继续完成复杂编辑。

---

## 8. 无头 CI、设备真机调试与全端自动化验证闭环（`forma` × `hvigorw` × `hdc`）

遵循《AI 友好型开发框架特征》中的“无头非交互优先”与“行为验证优于人工肉眼走查”原则，`forma` CLI 将四大平台底层工具链封装为**统一非交互、结构化 JSON 输出、确定性退出码（0–6）**的自动化工作流：

### 8.1 统一无头构建与测试命令矩阵

```bash
# 1. 零显示器秒级跑通全 7 套官方 DLP × 四轴自适应 × EI-01~08 行为与视觉回归（单台 Linux CI 即可执行）
forma test --matrix-dlp=all --json
# 覆盖：apple-hig-2026 / windows-fluent2 / android-m3-expressive / gnome-adwaita / web-adaptive / harmonyos-mobile / harmonyos-pc
# 含：三折 9 态断点、MateBook Fold 虚拟键盘避让、Android 17 自由缩放、iOS 27 300% 字号与玻璃 APCA Lc≥75 探针

# 2. 鸿蒙移动与鸿蒙 PC 全链路无头构建、签名与真机/无头模拟器闭环验证（自动编排 ohpm + hvigorw + hdc）
forma build --target ohos-mobile --release --json   # 内部执行 aarch64-unknown-linux-ohos + ohpm + hvigorw --no-daemon + 签名校验
forma build --target ohos-pc     --release --json   # 强制校验 deviceTypes:["2in1"]、窗口限制、权限 reason 与 arm64-v8a 对齐

# 3. 挂载鸿蒙无头模拟器或真机执行端到端设备行为与 MCP 视觉自检
forma device test --target ohos-pc --headless-emulator --json
# 底层自动编排：
#   Emulator -start <pc_profile> -noWindow -hdcport <port> -streamOutput
#   hdc wait && hdc file send *.hap /data/local/tmp/ && hdc shell bm install -p ...
#   hdc fport tcp:9229 tcp:9229   # 转发应用内嵌 forma-mcp 端口供 AI Agent 直接抓取 @eN 语义树与截屏
#   hdc shell aa start -a EntryAbility -b <bundle> -m entry
#   hdc hilog / hvigorw onDeviceTest -p module=entry -p coverage=true
```

### 8.2 四端专项自动化门禁清单（集成入 `forma check` 与 CI 外环）

| 门禁规则 ID | 适用端 | 自动化校验内容（失败返回结构化“错误即 Prompt”JSON） |
| :--- | :--- | :--- |
| `FORMA-IOS-001` | iOS 27 | 校验 `UIScene` 配置完整、`CADisableMinimumFrameDurationOnPhone=true`、二进制零 `MAP_JIT` 符号引用 |
| `FORMA-AND-001` | Android 16/17 | `readelf -l` 扫描全部 `.so` 满足 `PT_LOAD p_align ≥ 16384`（16 KB 页对齐）且无 `4096` 硬编码；验证无大屏/旋转禁用声明 |
| `FORMA-OHOS-001` | 鸿蒙全场景 | 校验 `arm64-v8a` ABI 齐全、`.cer`/`.p7b` 签名一致、全部 `user_grant` 具备有效 `reason`、禁止使用已废弃 `OH_NativeXComponent` |
| `FORMA-OHOS-PC-001` | 鸿蒙 PC | 校验 `deviceTypes` 含 `"2in1"` 与 `"floating"`、沉浸标题栏接入 `windowTitleButtonRectChange` + `window.startMoving()`、禁止用 `moveWindowTo` 模拟拖动 |
| `FORMA-OHOS-CONT-001` | 鸿蒙分布式 | 校验 `onContinue` 异步等待 `distributedDataObject.save()`、严禁跨设备传递本机绝对路径或 FD |
| `FORMA-EI-FOLD-001` | 全折叠终端 | 无头矩阵模拟 Mate XT 9 态 / Pura X 外内屏 / MateBook Fold 半折虚拟键盘 / Android 铰链态，校验零截断、折痕避让与 `EI-01~08` 全绿 |

---

## 9. 可溯源官方参考资料索引

### 9.1 iOS 27 与 Android 16/17 官方资料
- **Apple / iOS 27**：[iOS & iPadOS 27 Release Notes](https://developer.apple.com/documentation/ios-ipados-release-notes/ios-ipados-27-release-notes) | [CAMetalLayer](https://developer.apple.com/documentation/quartzcore/cametallayer) | [CAMetalDisplayLink](https://developer.apple.com/documentation/quartzcore/cametaldisplaylink) | [CADisableMinimumFrameDurationOnPhone](https://developer.apple.com/documentation/bundleresources/information-property-list/cadisableminimumframedurationonphone) | [WWDC26 Session 278: Modernize UIKit](https://developer.apple.com/videos/play/wwdc2026/278/) | [WWDC26 Session 219: Reading App Accessibility](https://developer.apple.com/videos/play/wwdc2026/219/) | [App Review Guidelines](https://developer.apple.com/app-store/review/guidelines/) | [DPLA 3.3.1(B) Update (2025-10)](https://developer.apple.com/news/?id=fnkpd51y) | [Accessibility Nutrition Labels](https://developer.apple.com/help/app-store-connect/manage-app-accessibility/overview-of-accessibility-nutrition-labels/)
- **Google / Android 16 & 17**：[Android 17 Summary](https://developer.android.com/about/versions/17/summary) | [Android 17 QPR2 (JankData & BlurRegions)](https://developer.android.com/blog/posts/android-17-qpr-2-is-live-in-aosp) | [Android 17 Resizability Changes](https://developer.android.com/about/versions/17/changes/ff-restrictions-ignored) | [Support 16 KB Page Sizes (2027-02 Cutoff)](https://developer.android.com/guide/practices/page-sizes) | [Adaptive Refresh Rate (ARR)](https://developer.android.com/develop/ui/views/animations/adaptive-refresh-rate) | [Predictive Back Gesture](https://developer.android.com/guide/navigation/custom-back/predictive-back-gesture) | [Make Your App Fold Aware](https://developer.android.com/develop/adaptive-apps/guides/foldables/make-your-app-fold-aware) | [Android 16 Features & Accessibility](https://developer.android.com/about/versions/16/features) | [QuickJS-NG](https://github.com/quickjs-ng/quickjs) | [AccessKit Releases](https://github.com/AccessKit/accesskit/releases)

### 9.2 鸿蒙移动端（HarmonyOS 5.1 / 6.0+）官方资料
- **版本与渲染 NDK**：[HarmonyOS 6.0.0(20) 版本概览](https://developer.huawei.com/consumer/cn/doc/doccenter-release-notes/overview-600) | [自定义渲染 XComponent / SurfaceHolder 指南](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/napi-xcomponent-guidelines) | [Vulkan Surface 开发指导](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/vulkan-guidelines) | [OHNativeWindow 参考](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/oh-nativexcomponent-native-xcomponent-nativewindow)
- **Rust / 无障碍 / IME / 安全区**：[rustc OpenHarmony Tier 2 Support](https://doc.rust-lang.org/rustc/platform-support/openharmony.html) | [ohos-rs GitHub](https://github.com/ohos-rs/ohos-rs) | [ArkUI C API（Accessibility）](https://developer.huawei.com/consumer/en/doc/harmonyos-references/arkui-module) | [InputMethod C API](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/capi-inputmethod) | [安全区域 AvoidArea 参考](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/ts-universal-attributes-expand-safe-area)
- **一多、折叠屏与 HDS 沉浸光感**：[一多响应式布局最佳实践](https://developer.huawei.com/consumer/cn/doc/doccenter-multi-device/bpta-multi-device-responsive-layout) | [三折叠应用开发最佳实践（Mate XT）](https://developer.huawei.com/consumer/cn/doc/doccenter-multi-device/bpta-matext-guide) | [阔折叠应用开发最佳实践（Pura X）](https://developer.huawei.com/consumer/cn/doc/best-practices/bpta-purax-guide) | [HdsNavigation 参考](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/ui-design-hdsnavigation) | [沉浸光感视觉设计规范](https://developer.huawei.com/consumer/cn/doc/doccenter-ux-design/immersivelight-0000002612101053)
- **分布式、实况窗、意图/智能体与上架合规**：[应用接续 onContinue 指南](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/app-continuation-guide) | [Live View Kit 实况窗指南](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/live-view-kit-guide) | [Intents Kit 小艺意图框架](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/intents-kit-guide) | [Agent Framework Kit (HMAF)](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/hmaf-introduction) | [《鸿蒙智能体框架白皮书》(2026-06)](https://developer.huawei.com/consumer/cn/doc/guidebook/ai-agent-0000002355199797) | [HAP 打包与签名规范](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/hap-package) | [华为应用市场审核指南 (50104)](https://developer.huawei.com/consumer/cn/doc/App/50104)

### 9.3 鸿蒙 PC 端（HarmonyOS PC / `2in1`）官方资料
- **自由多窗与标题栏**：[电脑应用开发最佳实践](https://developer.huawei.com/consumer/cn/doc/doccenter-multi-device/bpta-pc-guide) | [窗口沉浸式与自由窗标题栏案例](https://developer.huawei.com/consumer/cn/doc/doccenter-multi-device/bpta-multi-device-window-immersive) | [顶部窗口控制条避让指南](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/multi-window-controlbar-adapt) | [电脑设计规范](https://developer.huawei.com/consumer/cn/doc/design-guides/2in1-0000001777531700)
- **状态栏、Dock、键鼠光效与快捷键**：[Desktop Extension Kit 状态栏指南](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-Guides/statusbar-extension-guide) | [多设备交互最佳实践](https://developer.huawei.com/consumer/cn/doc/doccenter-multi-device/bpta-multi-interaction) | [hdsEffect 高级视效参考](https://developer.huawei.com/consumer/cn/doc/doccenter-references/api/ui-design-hdseffect) | [键盘输入事件指南](https://developer.huawei.com/consumer/cn/doc/doccenter-capabilities/arkts-interaction-development-guide-keyboard)
- **UDMF 拖拽、文件持久化与多屏/折叠电脑**：[支持统一拖拽开发指南](https://developer.huawei.com/consumer/cn/doc/doccenter-capabilities/arkts-common-events-drag-event) | [授权持久化 FileShare 指南](https://developer.huawei.com/consumer/cn/doc/doccenter-capabilities/file-persistpermission) | [@ohos.display 多屏屏幕属性](https://developer.huawei.com/consumer/cn/doc/doccenter-references/api/js-apis-display) | [FoldSplitContainer 参考](https://developer.huawei.com/consumer/en/doc/harmonyos-references/ohos-arkui-advanced-foldsplitcontainer) | [MateBook Fold 折叠与虚拟键盘说明](https://consumer.huawei.com/cn/support/content/zh-cn16048768/)
- **无头 CLI 构建与调试**：[搭建命令行 CI 流水线（hvigorw + ohpm + hap-sign-tool）](https://developer.huawei.com/consumer/cn/doc/doccenter-deveco-studio/ide-command-line-building-app) | [hdc 命令行调试参考](https://developer.huawei.com/consumer/cn/doc/doccenter-capabilities/hdc) | [命令行启动无头模拟器（-noWindow）](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/ide-emulator-command-line)
