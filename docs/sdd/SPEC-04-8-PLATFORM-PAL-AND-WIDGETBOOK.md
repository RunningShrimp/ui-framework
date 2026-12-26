# SPEC-04：八端事件驱动 PAL 与自举 Widgetbook（`forma-workbench`）

> **覆盖波次**：Wave 3B–4 · **上游决策**：[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · **任务映射**：`W3-T5`–`W3-T6`、`W4-T1`–`W4-T5`（[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md)）  
> **对标标杆**：Flutter Embedder / Qt QPA / [Widgetbook](https://github.com/widgetbook/widgetbook) 八端自举。

---

## 1. 事件驱动 `PlatformHost` PAL 契约（`SPEC-04-R1`）

- **`SPEC-04-R1.1`（控制权反转）**：
  - 废除 `ShellRuntime` 私吞 `FrameEngine` 与 `poll() + thread::sleep(8ms)` 轮询。
  - `forma-platform` 提供统一事件驱动接口 `PlatformApp::run(handler: impl AppHandler)`；由上层 `forma-runtime::AppRunner` 拥有 `FrameEngine`、`WindowSession` 与前端（Rust/TS）。
- **`SPEC-04-R1.2`（显式能力位，禁假成功）**：
  - 每个平台适配器 `MUST` 返回 `PlatformCapabilities` 位（`PRESENT_PIXELS` / `GPU_SURFACE` / `MULTI_WINDOW` / `IME` / `ACCESSIBILITY` / `NATIVE_MENU` / `CLIPBOARD` / `SAFE_AREA`）。
  - 未实现或当前不可用的方法 `MUST` 返回 `Err(FormaError::CapabilityDenied)`，**严禁**像旧 stub / 鸿蒙空提交那样返回 `Ok(())`。
- **`SPEC-04-R1.3`（跨目标签名一致与 `unsafe` 隔离）**：
  - 同一方法在目标 OS 与非目标 host stub 上 `MUST` 拥有完全相同的函数签名。
  - 全部 `pub fn` 严禁接收/返回裸指针 `*mut c_void`（使用不透明安全句柄或限定于 `ffi.rs` 的生命周期封装）。
- **`SPEC-04-R1.4`（共享设施去重）**：
  - 在 `forma-platform` 内提取共享 `BaseWindowTable<H>`、`StubPlatform`、`AccessKitDecoder`（单一版本化解码器）与 `Option<Key>` 映射表（**未知按键返回 `None`，严禁映射为 `Escape`**）。
  - `PlatformEvent` `MUST` 包含完整物理/逻辑键与修饰键位（`Shift|Ctrl|Alt|Meta`）、`Pointer { id, kind, button, x, y, scale }`、`Wheel { dx, dy }`、`Ime(Begin|Preedit|Commit|Cancel)`、`Window(Resized{logical, physical, scale}|Focused|CloseRequested|Redraw|Suspended|Resumed)`。

---

## 2. 八端逐项修复与最低验收矩阵（`SPEC-04-R2`）

| # | 平台（按 `ADR-018 §6` 锁定版本） | 必须修复的具体缺陷 | 宿主层必验项 |
| --- | --- | --- | --- |
| 1 | **macOS 15+** | 随焦点更新 `active` 窗口；补 `MouseMoved` 悬停；`characters` 处理 Shift/死键；`NSMenu` 绑定真实 target；直呈 Metal Swapchain（**删除逐帧 PNG**）；接入 `NSTextInputClient`；修复 VoiceOver 增量合并（保留未变节点并处理 `removed`/`focus`） | Cmd 快捷键、多窗红蓝、窗口缩放、中文 IME 候选窗、VoiceOver 增删改 |
| 2 | **Windows 11 23H2+** | 修复 `loword`/`hiword` 有符号扩展；修复 `WM_CHAR` UTF-16 代理对；`SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` + `AdjustWindowRectExForDpi` + `WM_DPICHANGED`；`WM_DESTROY` 按窗清理且仅末窗退出；切断 `forma-rust-dsl` 生产依赖；接入 UIA 与 `WM_IME_*` | 跨屏 DPI、Emoji/生僻字输入、双层焦点环、多窗、UIA |
| 3 | **Linux GNOME 46+ (GTK4)** | 删除已被 GTK4 移除的 `gtk_main`/`gtk_main_quit`；改用 `GApplication` 主循环；实现 `GdkMemoryTexture` / `GLArea` 真实 `present`；补齐鼠标/触控/滚动；接 XDG Portal 强调色与 AT-SPI2 | 真像素显示、HeaderBar、键盘焦点、AT-SPI2、缩放 |
| 4 | **iOS 18+** | `CVPixelBuffer` 改 `IOSurface`-backed 并配对 `CVPixelBufferRelease`（实现 `Drop`）；`UIScene` + `CAMetalDisplayLink`；补触控/多点/手势；接安全区、`UITextInput` 与 VoiceOver；Zero-JIT 门禁 | 真机/模拟器显示、旋转、安全区、返回手势、VoiceOver、无内存泄漏 |
| 5 | **Android 15 (API 35)** | 修复 `pump_os()` UB（调用 `AInputQueue_getEvent`/`finishEvent`）；修复 `present_damaged` 的 `in_out_dirty` 与 `y1 * stride <= capacity` 校验；修复 `APP_CMD_TERM_WINDOW → INIT_WINDOW` 恢复 UAF；剥离 `host.rs` 硬编码 Demo 至 `examples/android-e2e/`（库本身零 `forma-rust-dsl` 依赖）；保持 arm64 `PT_LOAD ≥ 16 KiB`；接软键盘/Predictive Back/TalkBack | 挂起恢复不崩溃、真实坐标命中、16 KiB 设备/模拟器启动、TalkBack |
| 6 | **HarmonyOS Mobile 5+** | **`present` 按 `stride` 真正拷贝像素**并正确等待/关闭 `fence_fd`；补触控/折叠态/安全区/`InputMethod`/读屏 | 回读像素匹配、触控交互、折叠避让、读屏 |
| 7 | **HarmonyOS PC `2in1` 5+** | **独立于 Mobile 验证**：自由多窗、标题栏避让、键鼠悬停/焦点/快捷键、大屏密度 | 独立安装包、多窗缩放、键鼠焦点、独立证据包 |
| 8 | **Web (Chrome/Safari/Firefox)** | 用隐藏 `<input>` / `EditContext` 修复 `<canvas>` IME 无效问题；补 DOM/ARIA 语义镜像树供屏幕阅读器与键盘操作；`Drop` 正确 `remove_event_listener`；接入真实 `devicePixelRatio` | 三浏览器跑通、中文 IME、读屏可遍历、触摸/缩放 |

---

## 3. 自举八端 Widgetbook：`examples/forma-workbench`（`SPEC-04-R3`）

彻底取代手写 206 行 HTML/CSS/JS 的 [explorer/index.html](../../crates/forma-shell-web-demo/examples/explorer/index.html)。

### 3.1 架构与核心约束

- **`SPEC-04-R3.1`（100% 自举）**：工作台自身壳层（顶栏、可折叠目录树、搜索、可拖拽三栏 `SplitPane`、右侧 Knobs/Addons/Inspector、底部代码/令牌/事件日志）`MUST` 全部使用 **FormaUI 组件**构建，通过同一个 `AppRunner` 在 8 端运行。
- **`SPEC-04-R3.2`（隔离且持续存活的预览画布）**：`PreviewViewport` `MUST` 持有独立存活的 `FrameEngine` + `AdaptiveEnvironment` + `DlpRegistry`；**严禁**每次参数修改就销毁重建并只画 1 帧静态位图。宿主 `MUST` 将真实指针、滚轮、键盘、焦点与 IME 事件转发进入预览视口。

### 3.2 核心领域接口（平台无关）

```rust
// 概念契约
pub trait UseCaseCatalog {
    fn entries(&self) -> &[UseCaseEntry]; // folder/category/component/case/tags/source_snippet
}

pub enum KnobValue {
    Bool(bool), Int(i64), Double(f64), String(String),
    Color([u8; 4]), Enum { index: usize, options: Vec<String> },
    Slider { value: f64, min: f64, max: f64, step: f64 },
    Nullable(Option<Box<KnobValue>>),
}

pub trait WorkbenchAddon {
    fn id(&self) -> &str;
    fn controls(&self) -> View;
    fn apply(&self, env: &mut AdaptiveEnvironment, brand: &mut BrandStrategy, overlay: &mut InspectorFlags);
}
```

- **`SPEC-04-R3.3`（内置 8 大 Addons）**：
  1. `PlatformDlpAddon`（8 端官方设计包切换，且**切换语言不误切平台**）
  2. `ThemeModeAddon`（`Light` / `Dark` / `HighContrast`）
  3. `BrandStrategyAddon`（`NativeFirst` / `BrandAdaptive` / `CustomStyle` 第三方皮肤包即时切换）
  4. `DeviceFrameAddon`（窄/中/宽/平板/折叠态/横竖屏 + 安全区与铰链可视化）
  5. `TextScaleAddon`（`0.8x` – `3.0x` 连续缩放）
  6. `LocaleAddon`（`zh-CN` / `en-US` / `ar` RTL）
  7. `InspectorOverlayAddon`（bounds / padding / hit-rect / focus-order / AX role 叠加）
  8. `ZoomPanAddon`（预览画布缩放与平移）
- **`SPEC-04-R3.4`（双前端与深链）**：
  - 同时加载 `Forma-Rust` 与 `Forma-TS` 命名用例切片，展示实时动作日志与解析后的语义令牌表。
  - `RouterState` 序列化当前 `(case_id, knobs, addons)`：Web 映射为 URL hash，原生端映射为本地状态文件/启动参数，支持跨端复现同一预览现场。

---

## 4. 诚实八端发布验收与证据规范（`SPEC-04-R4`）

- **`SPEC-04-R4.1`（同一提交同源构建）**：八端产物 `MUST` 来自同一 git commit SHA，构建参数、工具链与目标 OS 版本全记录。
- **`SPEC-04-R4.2`（证据目录 `docs/acceptance/evidence/<platform>/`）**：每端 `MUST` 包含以下非占位文件（严禁 `<待填>`）：
  - `manifest.json`（commit、os_version、backend[gpu/cpu]、artifact_sha256、artifact_bytes、rss_bytes、cold_start_ms）
  - `smoke-two-frames.png`（同一窗口已知差异双帧回读证明，非单色且差异匹配预期）
  - `multi-window.png`（桌面/支持多窗端：红/蓝双窗不串帧证据）
  - `workbench-walkthrough.png` + `ax-tree.json` + `interaction-log.json`（切换三档风格、输入文字、触发控件、滚动列表与无障碍增删改记录）
  - `perf-runs.json`（≥5 轮完整耗时样本、P50/P95/P99、无挑最优）
- **`SPEC-04-R4.3`（诚实分级发布）**：缺任一必备证据的端 `MUST` 标记为 `Preview` 或 `Unsupported`，严禁宣称“8/8 已发布”。

---

## 5. 可证伪验收标准（Acceptance Criteria）

| ID | 验收项 | 断言条件 |
| --- | --- | --- |
| `SPEC-04-AC1` | `platform_capabilities_never_fake_ok` | 未实现呈现/IME/无障碍的适配器调用对应方法时返回 `Err(CapabilityDenied)` 且能力位为 `false` |
| `SPEC-04-AC2` | `unknown_key_maps_to_none_not_escape` | Linux/iOS/Android/HarmonyOS 未知按键码返回 `None`，零误触发 `Escape` |
| `SPEC-04-AC3` | `two_frame_pixel_readback_smoke` | 在 8 端每端宿主窗口先后提交已知不同的红/蓝/棋盘帧，宿主机截屏/缓冲回读像素差异与期望一致 |
| `SPEC-04-AC4` | `android_resume_and_16k_alignment` | Android 15 上触发 `TERM_WINDOW → INIT_WINDOW` 不崩溃并继续出图；arm64 `.so` 全部 `PT_LOAD` `p_align >= 16384` |
| `SPEC-04-AC5` | `workbench_is_self_hosted_zero_html_shell` | `examples/forma-workbench` 运行界面无手写 HTML/CSS/JS 目录/检查器外壳；画布内点击按钮/拖动滑块/输入文本实时更新状态与 AX |
| `SPEC-04-AC6` | `workbench_knobs_and_addons_live_update` | 切换 `BrandStrategy`（默认/品牌/自定义）、`Dark/HighContrast`、`TextScale 300%` 与 `RTL` 时，**预览实例不销毁**、画布像素与 AX 实时同步 |
| `SPEC-04-AC7` | `workbench_loads_both_rust_and_ts_cases` | 同一工作台目录可同时打开一个 `Forma-Rust` 用例与一个 `Forma-TS` 用例并响应交互 |
| `SPEC-04-AC8` | `router_state_roundtrip_reproduces_view` | 序列化并重启恢复 `(case_id, knobs, addons)` 后，预览语义树与渲染结果一致 |
| `SPEC-04-AC9` | `evidence_manifest_zero_placeholders` | 声明 `GA` 的每个平台目录下 5 类证据文件齐全、`manifest.json` 的 commit 一致、不含 `<待填>` 且 `perf-runs.json` 含全部轮次 |
