# FormaUI 未来发展方向与 18 个月演进路线图调研报告

> **日期**：2026-12-27 · **状态**：战略决策已拍板（2026-12-27）  
> **代码基线**：`HEAD` `00dd255` + 工作区未提交 Wave 10 改动（`ADR-023`）  
> **调研方法**：5 个专项研究代理并行审计全仓源码/文档 + 2025–2026 行业竞品与前沿技术趋势调研，并经交叉核验  
> **关联文档**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-021](../adr/ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md) · [ADR-022](../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md) · [ADR-023](../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md) · [RELEASE-SIGN-OFF.md](../acceptance/RELEASE-SIGN-OFF.md) · [INSTANCE.md](../project/INSTANCE.md)

---

## 执行摘要

FormaUI 已经筑成四项在 2026 年跨端 UI 领域极为稀有的工程资产：**零依赖 `no_std` 微内核**、**内核级 MCP + HITL 安全治理运行时（`forma-ax` 仅 5.4k 生产 LOC）**、**像素级确定性无头 CPU 验证引擎（`VirtualClock` + `vello_cpu`）**，以及 **`435 KB` 纯 Rust `no_std` 嵌入式条带渲染器**。

但五路并行审计同时揭示了制约项目从「高完成度原型矩阵」迈向「真实被采用开源框架」的两大结构性症结：
1. **孤岛综合征（Engine Without a Car）**：Wave 10 `Reactor` / `ComputePool` / `IncrementalHighlighter`、`GpuWindowBackend::present_frame`、`FrameEngine::push_overlay` / `DragSession`、`forma-ax` 实时 MCP 挂载以及 Linux GTK4 输入事件绑定，目前在生产路径上均处于未接线或「0 调用方」状态。
2. **ADR-018 后的范围反弹与广度成瘾**：11 个核心 crate 封顶之下，内部代码量已从重构前 `40,555` 生产 LOC 反弹至 `72,023` 生产 LOC（全仓 **`121,156` LOC**，+78%），同时推进 7 条产品线，而 `INSTANCE.md` 仍全为 `UNKNOWN`、全仓 **0 个真实旗舰应用**、`Forma-TS` 在 6/8 平台被禁用。

本报告推荐采取 **「双锚定位」战略（Wedge A + Wedge C）**：**MIT / Apache-2.0 宽松开源的 Rust UI 运行时，聚焦 AI 可操作桌面/开发者工具 与 嵌入式/边缘 HMI（含伴侣控制台）**，用 18 个月、两款真实自举旗舰应用（`Forma-Inspect` 与 `Forma-HMI-Twin`）倒逼内核闭环、真 GPU 交换链与开发者 DX 成熟。

---

## 一、核心诊断：稀有护城河与两大结构性症结

### 1.1 已经筑成的 4 张稀有底牌

1. **内核级 AI 原生与安全治理闭环（`crates/forma-ax`）**：
   - 全 crate `12,386` LOC 中生产代码仅 **`5,407` LOC**（43.7%），测试与示例占 `6,979` LOC（56.3%，其中 `src/server.rs` 单文件含 `3,585` 行内联测试）。
   - `#![forbid(unsafe_code)]`，唯一外部依赖为 `serde_json`；内置 **11 个 MCP 工具**、有界 `@eN` 紧凑语义快照与增量 diff（`MAX_COMPACT_NODES=150`、`MAX_COMPACT_TOKENS=2500`）、`GovernanceGate` + `RiskTier` + `TransactionLog`（回滚检查点上限 256）、不可绕过的人类独占 `HitlLedger` 单次审批凭据、零依赖 FIPS 180-4 SHA-256 链式 `AuditJournal`，以及 EI-01/02/03/04/08 + WCAG 2.2 / APCA Lc（正文 `≥75` / 大字 `≥60`）人因审计引擎。
2. **零外部依赖 `no_std` 微内核 + 极小嵌入式图形栈**：
   - `forma-kernel`（`7,001` LOC，`no_std + alloc`，0 外依）、`forma-design`（`9,193` LOC，0 外依，17 个无头 FSM + W3C DTCG）、`forma-layout`（`1,171` LOC，Taffy 0.9）与 `forma-render/src/embedded`（`StripRenderer`，`0 unsafe`，6 种像素格式，`475 B` 5×7 ROM 字体）组成纯 Rust `no_std + alloc` 全链路。
   - `examples/forma-embedded-demo` 在 `release-small` 档位下实测仅 **`435,776 B`（~426 KiB）**，较 `release`（`624,976 B`）缩减 `30.27%`。
3. **像素级确定性无头验证能力**：
   - `VirtualClock`（支持 `until="springs_settled"`）+ `vello_cpu` + `HeadlessShell` 可在无显示器 Linux 容器内毫秒级运行完整交互流程、输出叠加红色 `hit_rects` 与 APCA Lc 热图的局部裁剪 PNG 及 SSIM 回归结果，无需启动 Chromium、Xvfb 或移动模拟器。
4. **严格的架构边界与上游生态借力**：
   - `ADR-018` 的 11 核心 crate `L0–L4` 单向 DAG 由 `forma-cli arch-lint`（基于 `cargo metadata`）强制校验；全仓 `unsafe_code = deny`（严格隔离至各端 `ffi.rs` 与 `gpu_window.rs`）；复用 Linebender 生态（`taffy 0.9`、`parley 0.14`、`vello` / `vello_cpu 0.5`）避免重复造轮子。

### 1.2 症结 A：六大「代码孤岛（Engine Without a Car）」

多项高价值能力已经编写完成并通过单元测试，但在真实运行时路径上处于 **0 调用方** 或未接线状态：

| 孤岛子系统 | 已建资产 | 真实断层与代码定位 |
| --- | --- | --- |
| **Wave 10 Reactor / ComputePool** | `reactor/`（`1,472` LOC）六阶段事件循环 + `compute.rs`（`682` LOC）3 通道优先级池 | 在单测外 **0 调用方**；`AppRunner` / `ShellRuntime` / `native/scheduler.rs` 仍使用旧轮询循环，`ComputeBridge::drain_budgeted` 未接入 `FrameEngine` P0/P1 |
| **Wave 10 增量语法高亮** | `forma-text/src/highlight*.rs`（`1,510` LOC，O(1) 状态匹配停止） | `crates/forma-rust-dsl/src/widgets/text_code.rs:283-284` 每次 `to_element()` 都新建 `IncrementalHighlighter::new()` 并全量 `set_document()`，缓存完全失效 |
| **GPU 场景直通渲染** | `GpuWindowBackend::present_frame*` + `ladder::decide` | `crates/forma-runtime/src/present.rs:29` 的 `PresentTarget::present` 强制传入 CPU `&PixelBuffer`；`crates/forma-render/src/gpu_window.rs:258` 拒绝所有非 Apple 平台；macOS `surface.rs:500-503` 也仅调 `present_bitmap`（CPU→GPU 上传），`present_frame` 全仓 **0 调用方**；`ladder::decide` **0 生产调用方** |
| **Overlay 浮层 / 拖拽 / 虚拟滚动 / 主题边框** | `FrameEngine::push_overlay`、`DragSession`、`VirtualWindowState` | `forma-rust-dsl` 中 **0 组件调用 `push_overlay` 与 `DragSession`**（`Select`/`Popover`/`Tooltip`/`Drawer`/`CommandPalette` 全以内联 Flex 渲染，`SplitPane`/`Slider` 退化为点击按钮）；`LogViewer` 每帧新建 `VirtualWindowState` 无法滚动；`widgets/` 硬编码调用 `DefaultPack.tokens()` **54 次**，边框忽略 Dark/HighContrast/DTCG 主题 |
| **AI 原生 Live MCP 挂载** | `forma-ax` 11 工具 MCP Server + `UiActionRegistry` | 未接入 `AppRunner` / `WindowSession`；`forma-cli` 的 `mcp serve`/`inspect`/`audit`/`capture` 仅服务硬编码的 `SceneKind::{Demo, List}`，无法 attach 真实用户应用 |
| **Linux GTK4 实时输入控制器** | `crates/forma-platform/src/linux/{surface,keymap}.rs` | `crates/forma-platform/src/linux/ffi.rs` 仅创建 `GtkWindow` + `GtkPicture` + `GdkMemoryTexture`，**未绑定任何 GTK4 输入控制器**（键盘/点击/移动/滚轮/IME），依赖宿主外部注入事件，且实时 RSS 高达 **`215.9 MB`** |

### 1.3 症结 B：`ADR-018` 后的「范围反弹与广度成瘾」

`AGENTS.md` 中 `<15k LOC` Rust 微内核的目标**对 `forma-kernel` 单独成立**（`7,001` 总 LOC / `4,648` 非测试 LOC，虽仍高于 `SPEC-02` 的 `≤2,200` 目标），但全仓在 `ADR-018` 保持「11 核心 crate」数量不变的情况下出现了剧烈内部膨胀：

- **重构前（`7ce1ce9`，2026-12-26）**：23 crate，全仓 `87,946` LOC（`40,555` 生产 LOC）。
- **重构后（`00dd255` + Wave 10，2026-12-27）**：11 核心 crate + 外围成员，全仓 **`121,156` LOC**（**`91,281` 非测试 LOC**，`29,875` 测试 LOC）。核心 11 crate 生产代码达 **`72,023` LOC**，较重构前**反增 +78%**：

| Crate / 成员 | 总 LOC | 非测试 LOC | 测试 LOC | 战略观察 |
| --- | ---: | ---: | ---: | --- |
| `crates/forma-runtime` | 20,304 | 16,586 | 3,718 | 吸收了 engine、shell、IR、Reactor、ComputePool、text_edit |
| `crates/forma-rust-dsl` | 17,463 | 13,988 | 3,475 | 由 `4,734` 暴涨 +269%（26 个组件模块覆盖 9 场景） |
| `crates/forma-ax` | 12,386 | 6,026 | 6,360 | 核心差异化护城河（MCP / `@eN` / 审计 / HITL 治理） |
| `crates/forma-design` | 9,193 | 7,179 | 2,014 | 翻倍（`4,513` → `9,193`）；17 无头 FSM、DTCG、11+1 Pack |
| `crates/forma-platform` | 9,131 | 7,665 | 1,466 | 8 OS 后端 + `fbdev`/`evdev`（`1,053` LOC） |
| `crates/forma-render` | 7,441 | 6,610 | 831 | 增长 2.6×（`2,899` → `7,441`），新增 `no_std` 条带渲染与 GPU |
| `crates/forma-kernel` | 7,001 | 4,648 | 2,353 | 干净 `no_std` 零外依；仍承载 `accesskit`/`hitl`/`extension` |
| `crates/forma-text` | 5,037 | 3,857 | 1,180 | 增长 4.2×（`1,189` → `5,037`）；Parley + 增量语法高亮 |
| `crates/forma-runtime-ts` | 3,782 | 2,522 | 1,260 | QuickJS 桥接；`v0.1.0` 中在 6/8 平台被禁用 |
| `crates/forma-cli` | 3,258 | 2,199 | 1,059 | 7 个工具子命令；仍缺 `new`/`dev`/`build`/`test` |
| `crates/forma-layout` | 1,171 | 743 | 428 | 精干的 Taffy 0.9 `no_std + alloc` 适配层 |
| **11 核心 Crate 小计** | **96,167** | **72,023** | **24,144** | **较重构前 23 crate 生产代码 +78%** |
| `bindings/forma-uniffi` | 2,511 | 2,110 | 401 | Swift/Kotlin/Python + 社区 C++/C#/Go/Dart/RN JSI |
| `examples/*` + `tests/parity` | 22,478 | 17,148 | 5,330 | `forma-workbench` 单体即 `13,569` LOC |
| **Workspace 总计** | **121,156** | **91,281** | **29,875** | **同时维护 7 条并行产品线** |

> [!WARNING]
> **定位真空与宣传错位**：`docs/project/INSTANCE.md` 中所有产品定位字段（`PROJECT_NAME`、`OMTM`、`商业模式`、Gates `G1–G5.5`）仍为 `UNKNOWN`/`pending`；`packages/forma-ts` 仍为 `UNLICENSED / private: true`；主文档仍将 `Forma-TS` 宣传为默认主前端，但 8 端中有 6 端以 `--no-default-features` 禁用。

---

## 二、五大维度深度审计

### 2.1 核心引擎与图形架构（对标 GPUI / Vello Hybrid / Slint / Impeller）

- **子系统成熟度**：
  - **Production**：`forma-kernel`（代际 `NodeId`、无毛刺 Push-Pull 响应式 DAG + `MAX_REACTIVE_DEPTH=64` + 事务回滚、P0–P7 帧调度、W3C 捕获/目标/冒泡 + EI-07 祖先链审批盾、AccessKit v1–v3 编解码）、`forma-layout`（Taffy 0.9 Flexbox/Grid/Block + 双向脏传播缓存）、`forma-text`（Parley 0.14 + O(1) LRU + 可变字体 + 零依赖 UAX #29）、`forma-render::CpuBackend`（`ADR-020` R1 已落地：滑窗模糊 5.85× 提速、`parallel` 8 线程 3.55×）、`forma-render::embedded::StripRenderer`（`ADR-022` Phase E1）。
  - **Partial / Unwired**：`forma-kernel::extension.rs`（`SceneItem` 升级至 8 种原语，但缺 `GlyphRun`，`ImageBuffer::rgba` 仍为 `Vec<u8>`，含 ~1.7k LOC 上层治理/JSON AST）、`forma-layout`（基线对齐硬编码 `|_, _| 0.0`、`round_layout` 未感知 DPR、`BTreeMap` 查表与 `child_ids` 堆分配）、`forma-text`（彩色字体 `COLR`/`sbix` 静默丢弃、`editing.rs:22` `thread_local!` 重复注册 2.33 MiB 字体）、`forma-render::gpu`（`PollType::Wait` 同步回读导致比 CPU 慢 40–60%：`2.008 ms` vs `1.259 ms`；`BackdropBlur` 实为纯色半透明占位；无 `PipelineCache`）、`forma-runtime`（`engine.rs` 达 `3,329` 生产 LOC；存在 `ShellRuntime`/`AppRunner`/`Reactor` 三套宿主模型并存）。
- **ADR-020 / 022 / 023 完成度**：
  - `ADR-020`：**R1 100% 完成**，**R2–R4（零拷贝图像、`GlyphRun`+`glifo` 图集、`Scene::append`、`PipelineCache`、直通 GPU、Dual-Kawase 模糊）0% 启动**。
  - `ADR-022`：**Phase E1 100% 完成**，**Phase E2（直出 RGB565/Mono1bpp 免 4× RGBA8888 中间缓冲、CJK 位图子集字体、DRM/KMS、真机 `<100 ms` 启动实测）未建**。
  - `ADR-023`（Wave 10）：代码与单测已落地（工作区未提交），但 `Reactor`/`ComputePool`/持久化 `IncrementalHighlighter` 均未接入生产主路径。
- **Top 5 性能瓶颈**：
  1. `FrameEngine::refresh_glyphs()`（`engine.rs:2012`）在任一脏帧清空并重塑**全树文本节点**（每次调用 `ttf_parser::Face::parse`）并在 `record_node_items()` 克隆每个 `Path`，叠加 `ImageBuffer` 4× 深拷贝，构成 Workbench 脏帧 `10.02 ms` 中约 `8.3 ms` 的非光栅开销。
  2. `PresentTarget` 强绑 CPU `&PixelBuffer`，在架构上阻断零回读 GPU 交换链提交。
  3. `ImageSourceCache` 命中时仍全字节哈希 1.55 MB RGBA（`~0.075 ms`/次），GPU `encode_items` 无缓存每帧拷贝。
  4. `CpuBackend::draw_damaged`（`lib.rs:519-528`）在场景中存在**任意** `PushLayer` / `BackdropBlur` 时直接退化为全屏重绘。
  5. 全仓分散 **26 个 `BTreeMap<NodeId, _>`** 侧表（`TableCounts`，`engine.rs:124-179`），缺少代际稠密槽位数组。

### 2.2 8+1 平台与嵌入式生产就绪矩阵

| 平台 | 渲染 | 输入 / IME | 原生无障碍 | 窗口 / 生命周期 | 打包 / 体积 / 性能 | `Forma-TS` |
| --- | --- | --- | --- | --- | --- | --- |
| **macOS** (`arm64`) | Partial：`vello_cpu` → `NSBitmapImageRep`；`FORMA_GPU=1` 也仅位图上传 | Partial：缺 `Backspace/Delete/Home/End`、`Cmd/Ctrl`、`NSTextInputClient` IME、剪贴板 | Partial：唯一原生桥 `MacShellBridge`（无 VoiceOver 回调） | Partial：多窗口 `2ms` 轮询，无 VSync/`DisplayLink` | `11.77 MB`，冷启 `48.7 ms`，无 `.app`/DMG CLI | Live (`rquickjs 0.9.0`) |
| **Linux GNOME** | Partial：`vello_cpu` → `GtkPicture`；**RSS `215.9 MB`** | **Stub**：`linux/ffi.rs` 零 GTK4 输入控制器绑定 | Missing：无 AT-SPI2 / AccessKit | Partial：多窗口 Wayland clamp | `12.18 MB`，冷启 `18.8 ms`，`⌘` tofu | Live |
| **Windows 11** | Partial：`vello_cpu` → GDI `StretchDIBits` | Partial：有 UTF-16 解码；缺 IME/退格/快捷键/剪贴板 | Missing：无 UIA | Partial：多窗口 `8ms` 轮询，无 VSync | `10.81 MB`，冷启 `7.0 ms`，Live WS `47.4 MB` | Disabled（`rquickjs-sys` 缺 `aarch64-msvc`） |
| **Web / WASM** | Partial：`vello_cpu` → Canvas2D `putImageData` | Partial：有隐藏 `<input>` IME，缺 `Backspace/Delete`、存在焦点抢占 bug | Partial：DOM ARIA 镜像每帧 `set_inner_html("")` 重建 | Partial：单窗口 | **阻塞**：**`9.50 MB` raw / `5.34 MB` gzip**，图标 tofu | Disabled（不应内嵌 QuickJS，应直连宿主 JS） |
| **iOS 27.2** | Partial：`vello_cpu` → `CVPixelBuffer` 3× 整数放大 | **Stub**：仅 8 键，无 `UITextInput`/手势/剪贴板 | Missing：无 VoiceOver | Partial：缺 `UIWindowScene` SwiftPM 模板 | `.app` **`17.76 MB`**（超 `<15 MB`），首帧 **`604.9 ms`**（超 `<400 ms`） | Disabled |
| **Android 15** | Partial：`vello_cpu` → `ANativeWindow_lock` 软拷 | Partial：`AInputQueue`；缺软键盘 IME/预测性返回/多指 | Missing：无 TalkBack | Partial：旧 `NativeActivity`，生命周期状态机完整 | `10.52 MB` APK（16 KiB `PT_LOAD` 通过），冷启 **`758 ms`** | Disabled |
| **HarmonyOS Mobile** | Partial：`OH_NativeWindow` 每帧 `mmap`/`munmap` CPU 拷贝 | **Stub**：宿主推送，缺 `OH_InputMethod`/`AvoidArea` 监听 | Missing：无 `OH_ArkUI_AccessibilityProvider` | Partial：旧 `OH_NativeXComponent` | 仅本地调试签名 HAP，无 AGC 发布打包 | Disabled |
| **HarmonyOS PC `2in1`** | Partial：同上 CPU 软拷，无 `hdsEffect` | **Stub**：缺 `OH_InputMethod`/Ctrl/UDMF 拖拽 | Missing：无多实例无障碍 | Partial：缺沉浸式标题栏 5 步链与托盘/Dock | 同上本地调试签名 | Disabled |
| **Embedded Linux / MCU** | Partial：`StripRenderer`（`0 unsafe`）+ `fbdev`；缺 DRM/KMS 与直出扫描 | Partial：旋钮/D-pad 状态机 + `evdev` 解码 | 强：`embedded_hmi_pack`（`|Lc|≥75`） | Partial：单全屏 `fbdev`，缺热插拔 | `435 KB`，**缺裸机 MCU CI 与真机基准** | N/A（Rust AOT） |

### 2.3 双前端 DSL、UniFFI 多语言与组件/设计系统深度

| 维度 | `Forma-Rust`（`15,619` LOC） | `Forma-TS`（`3,308` + `1,108` LOC） | `Forma-UniFFI`（`2,110` LOC） |
| --- | --- | --- | --- |
| 传输机制 | 原生 `View` → `UiCommand` IR | `rquickjs 0.9.0` → `FUIC` v1 `ArrayBuffer` | Proc-macro Actor `FormaSession` + `FormaLayoutEngine` |
| 平台覆盖 | 8/8 全覆盖 | 原生仅 2/8（macOS/Linux） | Swift / Kotlin / Python + 社区多语言绑定 |
| 语义/色彩/组件对齐 | 7 `View`、27 `Role`、13 `ColorRole`、13 原语 + ~65 Tier-2 + 17 FSM | 漂移：6 `NODE_KIND`、仅 17 `ROLE_BYTE`、8 色槽、**0 Tier-2 组件、0 FSM** | 仅 6 `FfiViewNodeKind`、10/13 `ColorRole`、**0 Tier-2、0 FSM** |
| 响应式与事件 | `View` 无生命周期但与 `Scope` 解耦；计数器需 ~100 行胶水与字符串 `action_prefix` | 重复维护 Rust `ReactiveBridge`；`oxc` 仅在 `dev-dependencies`，禁 ES Module/TSX | 无响应式；`mount_view_tree` 每次全量 `unmount` + 重挂；仅 `tick()` 轮询动作 |

- **设计系统（`forma-design`）**：11 个内置 Pack、APCA 强制门禁、17 个零依赖 Tier-1 无头 FSM 与 Wave 10 响应式原语均已扎实落地；但 W3C DTCG 2025.10 仍缺结构化色彩（`oklch`/`display-p3`）、复合 token（`typography`/`shadow`/`border`）与 `ColorRole::Info`；`TextRole` 仅 3 档（缺 `Display`/`Headline`/`Label`/`Mono`）；**无矢量图标/SVG/资源注册表**（仍用 `"v"`/`">"`/`"×"` ASCII 占位）。
- **组件真实深度**：Tier-1 FSM、`CodeView`（架构上）、零依赖矢量微图表与 `HitlApprovalCard` 深度扎实；但浮层组件全未接 `overlay_stack`，拖拽组件全未接 `DragSession`，`LogViewer`/`DataTable` 虚拟滚动未闭环，表单无校验控制器，`MarkdownView` 仅支持块级解析，核心无应用路由。

### 2.4 AI 原生能力（`forma-ax`）与开发者工具链（`forma-cli`）

- **`forma-ax` 的独特护城河（业界竞品难以复制）**：
  1. **一源四出 `P0→P7` 确定性帧循环**：同一棵 `NodeArena` + `GeometryIndex` + `AccessibilityTree` 同步驱动像素、OS AX (`AccessKit v3`)、`@eN` 紧凑快照/diff（`≤2,500 tokens`）与 EI/APCA 校验。
  2. **零显示器毫秒级验证**：`VirtualClock` + `vello_cpu` + `HeadlessShell` 天然适合 Coding Agent 闭环自测。
  3. **内核级安全边界**：静态工具目录防注入 + `ui-state-not-instructions` 输出信封 + `RiskTier` + `HitlLedger` + 链式 SHA-256 审计日志。
  4. **零 iframe 原生生成式 UI 潜力**：将 A2UI 1.0 JSONL 流直接编译进 `UiCommand` IR 与宿主 Trust Catalog，规避 MCP Apps 当前依赖沉重 HTML iframe 的结构性痛点。
- **当前缺口**：0 行 A2UI 1.0 / AG-UI / MCP Apps（`ui://`）运行时代码；MCP `transport.rs` 缺 `resources/*`、`prompts/*` 与 SSE 变更推送；AccessKit v3 矩形尚未在 P7 自动同步且仅 macOS 消费 v2/v3；`forma-cli` 45% 为仓内硬编码门禁（`arch-lint`/`size-report`/`bench`），55% 为硬编码 Demo（`mcp`/`inspect`/`audit`/`capture`），**0 个应用开发者命令**；`ai-native-harness-and-governance.md` 与 `ADR-H01`–`H06` 仍残留重构前 `forma-harness` 过期描述。

---

## 三、2026 行业竞品格局与非对称机会

2025–2026 年三大趋势正在重塑 UI 框架格局：
- **渲染栈**：Linebender 推出 **`vello_hybrid`**（CPU Sparse Strips 编码 + 轻量 GPU 光栅，规避移动端 TBDR 与 WebGL2 重型计算着色器）与 **`glifo`** 字形图集；Zed **GPUI** 已独立开源（Apache-2.0）；**Flutter Impeller** 成为默认渲染引擎。
- **AI 原生 UI 协议**：**Google A2UI 1.0**（2026-11 稳定）、**MCP Apps (SEP-1865)**、**AG-UI**、**W3C WebMCP**、**Android AppFunctions**、**Apple App Intents** 全面兴起；Vercel `agent-browser` 将 `@eN` 紧凑无障碍快照确立为行业标准。
- **市场分化**：消费级移动端已被 Flutter（46% 份额 + Dart MCP + A2UI 1.0）、Lynx、CMP、Tauri 2 与 ArkUI 挤成红海；而 **嵌入式 / 工业 HMI** 因 Qt 商业许可昂贵与 C++ 内存安全/欧盟 CRA 压力、LVGL 受限于 C 生态、Slint 嵌入式商用需按出货量付版税且绑定 `.slint` DSL，出现了清晰的 **MIT/Apache-2.0 纯 Rust 窗口**。

| 框架 | 核心架构与渲染 | AI 原生能力 | 嵌入式 / MCU | 协议与商业模式 | FormaUI 的非对称切入点 |
| --- | --- | --- | --- | --- | --- |
| **Slint** | `.slint` DSL → Software / FemtoVG / Skia | 强（内嵌 MCP + headless CI） | 强（`<300 KB` RAM） | GPLv3 / **嵌入式付费版税** | **MIT/Apache-2.0 免版税** + 纯 Rust 免私有 DSL + 内核 HITL |
| **GPUI (Zed)** | 纯 Rust GPU 120 FPS + Taffy | 低（无内置 MCP/AX 引擎） | 不支持 | Apache-2.0 | 确定性无头 CPU CI + 内置 MCP/HITL + 嵌入式一体 |
| **Dioxus** | Rust RSX → WebView / Blitz Native | 中（RSX LLM 友好） | 不支持 | MIT / Apache-2.0 | 零 WebView 确定性 + 内核 Agent 安全 + 嵌入式 |
| **Iced** | MVU + `wgpu` / tiny-skia | 低 | 不支持 | MIT | 细粒度响应式 + 内置 MCP/HITL + 嵌入式 |
| **Tauri 2** | Rust + OS WebView | 依赖 Web 生态，无统一原生 MCP | 不支持 | MIT / Apache-2.0 | 免 WebView 140 MB+ 内存差异 + 毫秒级无头 CI |
| **Flutter** | 3 树 + Impeller AOT GPU | 标杆（Dart MCP + A2UI 1.0） | 不支持 MCU | BSD-3-Clause | 更小二进制/内存 + 纯 Rust `no_std` 延伸至设备端 |
| **ByteDance Lynx** | 双线程 QuickJS/PrimJS + 原生组件 | 成长中 | 不支持 MCU | Apache-2.0 | 纯 Rust 单核、桌面/边缘/HMI 轻量部署 |
| **Compose MP** | `@Composable` + Skiko/Skia | 强（Hot Reload MCP） | 不支持 MCU | Apache-2.0 | 规避 JVM 180–380 MB 内存与重体积 |
| **LVGL** | C 保留式条带渲染 | 低 | 绝对王者（数十 KB） | MIT | 现代 Flexbox/Grid + 同一套代码延伸至桌面/Web 伴侣台 + AI 自动化测试 |

---

## 四、产品战略定位、两处关键分歧与取舍清单

### 4.1 四个候选战略切入点（Beachhead Wedges）

- **Wedge A — AI 可操作跨端桌面/工具 UI 运行时**：服务构建 Agentic 桌面应用、内部 AI-Ops 控制台与开发者工具的团队。直击 Electron/Playwright 沉重脆弱与缺少内核级 HITL 安全护栏的痛点。
- **Wedge B — 全场景 8 OS + MCU 单核引擎**：当前 `FORMAUI-ARCHITECTURE-MASTER.md` 叙事。TAM 大但属**致命消耗战**，正面撞击 Flutter / RN / Lynx / Kuikly / ArkUI / CMP / Qt 巨头。
- **Wedge C — 宽松开源 Rust 嵌入式/边缘 HMI + 伴侣控制台**：对标替代 Qt 与 Slint，服务工业自动化、机器人、医疗、车载副屏与 IoT 团队（MIT/Apache-2.0 免版税，一套代码覆盖设备屏 + 桌面诊断台 + 无头自动化 HIL 测试）。
- **Wedge D — UniFFI 多语言可嵌入布局/UI 引擎**：适合作为 Wedge A/C 的二级分发渠道（如 Python 自动化脚本绑定），不宜独立作为全框架主身份。

### 4.2 交叉核验暴露的两大战略分歧（待决策）

1. **鸿蒙 NEXT（Mobile + PC `2in1`）定位**：
   - *蓝海论（平台视角）*：主流 Rust/跨端框架几乎无人原生区分鸿蒙 Mobile 与 PC `2in1`，FormaUI 已有双端实跑 HAP 与双 DLP，推进 `OH_ArkUI_SurfaceHolder` + `onContinue` + HMAF 可形成区域独特性。
   - *稀释论（战略视角）*：国内鸿蒙已有 ArkUI/ArkUI-X、OpenHarmony-Flutter、腾讯 Kuikly、字节 Lynx 激烈竞争；同时维护 8 个 OS 的原生 IME/无障碍/GPU/商店签名将拖垮小团队。
2. **`Forma-TS` 定位**：
   - *补全论（DSL/平台视角）*：Web 端直连宿主 JS 引擎（0 KB 额外体积），移动端/Win-ARM64 迁至 `quickjs-ng` + `.qbc` 字节码预编译，单 Schema 自动生成 `FUIC` 编码器与 `.d.ts`，兑现双同构愿景。
   - *收敛论（战略视角）*：在 Rust 主链路尚未闭环前，并行维护 TS 运行时 + 词法转译 + 组件镜像会成倍放大维护成本；应诚实降级为实验性脚本/插件运行时。

### 4.3 推荐战略：**「双锚定位」（Wedge A + Wedge C）**

> **推荐定位**：**FormaUI —— 面向 AI 可操作桌面应用、开发者/运维工具与边缘/嵌入式 HMI 的宽松开源（MIT / Apache-2.0）Rust UI 运行时。**

**核心逻辑**：两条锚点共享**同一套纯 Rust 技术栈（Desktop + Headless Linux CI + Embedded Linux/MCU + Web 预览）**，所有近期工程投入（真 GPU 交换链、OS IME/剪贴板/无障碍、消灭 6 大孤岛、`forma` 开发者 CLI、旗舰应用自举）对两者 100% 复用，同时彻底避开与移动巨头的正面消耗战。

### 4.4 明确取舍清单（践行 `ADR-017`）

| 坚决加码（Double Down） | 明确延后 / 降级 / 裁剪（Defer / Prune） |
| --- | --- |
| 1. **先接线、后扩写**：打通 Wave 10、Overlay/Drag、GPU 直通与 Live MCP<br>2. **真 GPU 交换链与数据平面升级**（`ADR-020` R2–R3 + `vello_hybrid` + `glifo`）<br>3. **AI 原生协议产品化**：零 iframe A2UI 1.0 / MCP Apps + Headless Agent-QA SDK<br>4. **桌面与嵌入式生产底线**：完整键位/CJK IME/剪贴板/OS 无障碍 + DRM/KMS 与真机 MCU<br>5. **开发者 DX 与自举旗舰应用**：`forma new/dev/test/attach`、MIT/Apache-2.0 协议、1–2 款真实产品 | 1. **移动端（iOS/Android）与鸿蒙暂降 Tier-2 Preview**：保留现有适配器编译通过，停止宣称与 Flutter/ArkUI 同级 GA，待赞助/独立维护者驱动再升级<br>2. **冻结 `Forma-TS` 的「默认主前端」定位**：诚实定位为可选脚本/插件层（除非拍板专项补全 8 端）<br>3. **核心 crate 停止新增 Tier-2 业务组件**：`forma-rust-dsl` 封顶，行业 Kits 移出 `crates/`（shadcn 式可复制模板）<br>4. **收窄 UniFFI 语言矩阵**：聚焦 **Python**（AI/机器人/HIL 自动化）或独立 `FormaLayoutEngine`<br>5. **放弃「像素级仿冒 7 套 OS 皮肤」**：转向 W3C DTCG 2025.10 + 人因不变量（APCA/热区/高对比 HMI）+ 可插拔主题 |

---

## 五、Top 8 优先工程开发方向（P0 → P2）

### P0-1：消灭 6 大「代码孤岛」（最高 ROI，零新外依）
- **Runtime**：将 `reactor/` 接入 `AppRunner` / `ShellRuntime` 并淘汰重复轮询；在 `FrameEngine` P0/P1 接入 `ComputeBridge::drain_budgeted`；将 `IncrementalHighlighter` 持久化至按 `NodeId` 索引的编辑器状态，修复 `text_code.rs:283` 每帧全量重扫。
- **组件**：在 `mount.rs` 增加声明式 `overlay` / `on_drag` 挂载，打通 `FrameEngine::overlay_stack` 与 `DragSession`；新增 `border_role: Option<ColorRole>` 清除 `widgets/` 全部 54 处 `DefaultPack.tokens()` 硬编码；修复 `LogViewer`/`DataTable` 虚拟滚动持久化。
- **AI**：为 `AppRunner` 增加 `#[cfg(feature = "mcp")]` `LiveBridge`，使 `forma mcp serve` / `forma attach` 可挂载任意运行中应用。
- **Linux**：在 `linux/ffi.rs` 绑定 GTK4 输入控制器（或评估轻量 Wayland/`wgpu` 窗口，将 `215.9 MB` RSS 压至 `<40 MB`）。

### P0-2：`ADR-020` R2–R3 数据平面重构与直通 GPU 交换链
- `forma_kernel::ImageBuffer::rgba` 改为 `alloc::sync::Arc<[u8]>` + 单调 `content_id: u64`（保持 `no_std` 零外依），消除 4× 深拷贝与全字节哈希。
- 新增 `SceneItem::GlyphRun`，启用 `vello_cpu/text`（`glifo`）与 `vello::Scene::draw_glyphs`；`refresh_glyphs()` 改为仅重算 `DirtyFlags::TEXT | LAYOUT` 脏节点；移除 `editing.rs` 重复的 `thread_local!` 字体注册；修复彩色 Emoji（`COLR`/`sbix`）丢失。目标：Workbench 脏帧 `10.02 ms` → **`<3–4 ms`**。
- 扩展 `PresentTarget` 支持场景直通 `present_frame(&RecordedSceneFrame, &[Rect])`；泛化 `GpuWindowBackend::attach` 覆盖全桌面/Web/移动；接入 `wgpu::PipelineCache` 与 `ladder::decide`；**重点评估采用 `vello_hybrid`**（与 `vello_cpu` 共享 `vello_common`）。
- 修复 `CpuBackend::draw_damaged` 遇任意 `PushLayer`/`BackdropBlur` 全屏回退；GPU 端以 Dual-Kawase 模糊替换纯色占位。

### P0-3：跨平台生产交互与无障碍底线
- 扩展 `NativeKey` 与全端 keymap（`Backspace`/`Delete`/`Home`/`End` + `Ctrl`/`Meta`/`Alt`/`Shift` + 右键/多指触控）。
- 实现桌面 CJK IME（macOS `NSTextInputClient`、Win32 `WM_IME_COMPOSITION`、Linux `GtkIMContext`/Wayland `text-input-v3`）与系统剪贴板、文件对话框。
- 完善 `ADR-010` AccessKit v3 布局矩形 P7 自动同步，在 Windows（UIA）与 Linux（AT-SPI2）补齐 `OsShellBridge`；Web 端 `sync_aria_dom` 改为 keyed 增量 diff 并接入 `window.matchMedia`。

### P0-4：重塑开发者体验（DX）、协议确立与 `forma-cli` 产品化
- 确立并统一 **MIT OR Apache-2.0** 许可证；更新/归档 `INSTANCE.md`、`FORMAUI-ARCHITECTURE-MASTER.md`、`ai-native-harness-and-governance.md`、`ADR-H01`–`H06` 与 `.well-known/skills/index.json`。
- 在 `forma-rust-dsl` 新增轻量 `MountedApp` 封装与类型安全回调（`on_click`/`on_select`/`on_change`），将计数器样例从 ~100 行降至 ~20 行。
- 升级 `forma-cli`：新增 `forma new`、`forma dev`（DTCG/TS `<80ms` 热重载 + 评估 Rust `subsecond` 热补丁）、`forma attach <addr>`（DTD 风格实时审查）、`forma test --headless`（`TestApp` 语义测试 DSL + `<2k token` 失败诊断包）。

### P1-5：AI-Native 协议卡位
- 实现 **零 iframe A2UI 1.0 + AG-UI + MCP Apps (`ui://`) 原生渲染器**，直接映射到 `primitives::catalog` → `UiCommand` IR，并内置 `HitlLedger` 与 `audit_ergonomics` 拦截。
- 补全 MCP 2025+：`resources/list`、`resources/read` 与基于 `DirtyFlags::SEMANTICS` 的 Streamable HTTP SSE 主动推送。
- **一次声明 `agent_action` → 多协议投射**：Embedded MCP、Web **W3C WebMCP**，以及按需扩展 Android AppFunctions / Apple App Intents。

### P1-6：内核数据结构优化与 `forma-runtime` 模块化瘦身
- 用零依赖 `no_std` 代际稠密数组 `SecondaryTable<T>` 替换全仓 **26 个 `BTreeMap<NodeId, _>`**；`NodeArena` 新增零分配 `first_child`/`next_sibling` 遍历。
- 拆分 `engine.rs`（`3,329` 生产 LOC）为 cohesive 子模块，抽离 `forma-ax/src/server.rs` 的 `3,585` 行内联测试至 `tests/`。
- 将 `forma-text` 已算出的 `first_baseline` 接入 `forma-layout/src/world.rs:157` 并支持 DPR 感知像素对齐；将 `MotionRuntime` 泛化为 `SpringTrack` 属性动画表（走 `TRANSFORM_ONLY` 快路径）。

### P1-7：嵌入式 Phase E2 硬件实证 & 设计系统完善
- `StripRenderer` 实现直接 RGB565/Mono1bpp 扫描输出（`128×64` OLED 条带内存 `4.2 KB` → `128 B`）；新增预烘焙位图/CJK 子集字体；增加 Linux **DRM/KMS** 原子翻页后端；补齐 `thumbv7em-none-eabihf` / `riscv32imac` 裸机 CI 与树莓派 + RP2350/ESP32-S3 真机基准。
- `dtcg.rs` 补齐 W3C DTCG 2025.10（`oklch`/`display-p3`、复合 token、`ColorRole::Info`）；新增零依赖 24×24 矢量 `Icon` 注册表；扩展 `TextRole`；在 `forma-design/src/state/` 新增无头 `RouterState` 与 `FormState` FSM；`MarkdownView` 补齐行内富文本解析。

### P2-8：Web 瘦身、UniFFI 实用化与移动/鸿蒙按需升级
- Web：`wasm-opt -Oz` + 可选外置字体，将 WASM gzip 由 `5.34 MB` 压至 **`<1.5 MB`**，并引入 WebGPU 与浏览器原生 JS 桥。
- UniFFI：`FormaSession::mount_view_tree` 改全量卸挂为增量 `update()`，补齐 `FfiActionHandler` 回调与全量 Token，优先打磨 **Python 绑定** 服务于 AI/机器人/HIL 测试。
- 移动/鸿蒙（按战略决策推进）：鸿蒙升级 `OH_ArkUI_SurfaceHolder` + `OH_InputMethod` + `OH_ArkUI_AccessibilityProvider` + AGC 签名；Android 升级 Kotlin `SurfaceView` + `.aab`；iOS 升级 SwiftPM `UIWindowScene` + `CAMetalLayer`。

---

## 六、18 个月分阶段演进路线图与商业模式

> **铁律**：每个大版本必须交付 **1 个真实可用、可公开传播的旗舰应用（Dogfooding）**，而非仅扩充组件画廊。

### 第一阶段（0–4 个月：`v0.2` – `v0.3`）—— 消除孤岛、真 GPU、开发者 DX
- **工程交付**：确立 MIT/Apache-2.0；完成 **P0-1 ~ P0-4**；Linux 实时 RSS `<40 MB`；在 1 块树莓派 + 1 块 MCU（RP2350/ESP32-S3）真机完成实测基准与视频。
- **旗舰应用 #1：`Forma-Inspect`（轻量级 MCP Server & Agent 桌面调试器）**
  - `<8 MB` 二进制、`<30 MB` 内存，含 TreeView、DataTable、增量语法高亮日志视图、Command Palette、HITL 审批卡片，且**支持通过 MCP 自我审查**。

### 第二阶段（5–10 个月：`v0.5` – `v0.8`）—— AI-Native 协议卡位 & 嵌入式 HMI 生产化
- **工程交付**：上线零 iframe **A2UI 1.0 / AG-UI / MCP Apps 原生渲染器**；发布 `forma-test` 无头 Agent-QA SDK + GitHub Action（公开对比 Playwright/Electron 的速度与 Token 优势）；完成 `ADR-020` R4（120Hz VSync + Dual-Kawase 模糊）与嵌入式 Phase E2（DRM/KMS + CJK 位图 + Python HIL 绑定）；核心 crate 上架 `crates.io`，发布 `llms.txt` 与官方 Skills。
- **旗舰应用 #2：`Forma-HMI-Twin`（边缘设备屏 + 桌面伴侣控制台参考系统）**
  - 一套 Rust 代码同时运行在树莓派触控+旋钮 HMI（DRM/KMS）与 macOS/Win/Linux 桌面诊断台，外部 AI Agent 通过 MCP 查询遥测并在人类 HITL 授权下校准参数。

### 第三阶段（11–18 个月：`v1.0+`）—— API 稳定、外部生态与可持续商业化
- **工程交付**：锁定 `forma-kernel` / `forma-design` / `forma-ax` / `FUIC v2` 1.0 契约；外部化 `kits/` 模板生态（`forma add <kit>`）；按真实需求将 WebGPU 或鸿蒙/移动端升级回 Tier-1。
- **Month 18 生态目标**：3,000–5,000+ GitHub Stars、≥5 个外部生产应用/设备、≥15 名持续外部贡献者。
- **商业可持续模型（Open Core，零版税陷阱）**：核心运行时与嵌入式永久 MIT/Apache-2.0（精准对标 Qt/Slint 痛点），商业化聚焦企业级 LTS + 欧盟 CRA/功能安全合规包、云端无头视觉/Agent-QA 看板，以及定制化鸿蒙/车载/工业平台集成支持。

---

## 七、已拍板战略决策与执行对齐（2026-12-27）

经项目负责人确认，以下 3 项战略决策正式锁定，作为后续 `Wave 10` 合拢、`Wave 11` 整改、`INSTANCE.md` 回填及新 ADR 演进的依据：

1. **决策 1 — 主航道战略定位（三锚并行）**：
   - 锁定 **AI 可操作桌面/工具** + **宽松协议 Rust 嵌入式/边缘 HMI** + **鸿蒙 NEXT（Mobile + PC `2in1`）差异化突破** 三条并行主航道。
   - *路线图对齐*：保留 iOS / Android 为 Tier-2 Preview（维持编译与基础适配，不硬碰 Flutter/RN）；将鸿蒙 NEXT（`OH_ArkUI_SurfaceHolder`、`OH_InputMethod`、`OH_ArkUI_AccessibilityProvider`、PC `2in1` 沉浸式标题栏与 UDMF / 桌面扩展、`onContinue` 连续性及 HMAF/Intents 投射）提升至中短期核心差异化主线，在第二阶段与 `Forma-Inspect` / `Forma-HMI-Twin` 同步交付鸿蒙 PC+Mobile 标杆验证。

2. **决策 2 — 语言架构策略（Rust 承担项目内核，对外提供统一多语言 API）**：
   - 确立 **Rust 引擎为唯一真相源（Single Source of Truth）**，停止在 `Forma-TS` 侧维护重复运行时/响应式逻辑。
   - *路线图对齐*：围绕 `ADR-019` 统一多语言 API（`bindings/forma-uniffi` 增量 `update()` + `FfiActionHandler` 回调 + 鸿蒙 `ohos-rs`/ArkTS NAPI + Web `wasm-bindgen` 宿主桥 + `Forma-TS` 统一 Schema 生成）对外输出一致 API，实现「一个 Rust 微内核 + 一致的多语言 API」。

3. **决策 3 — Wave 11 近期切入点**：
   - 锁定 **先合拢 Wave 10（`ADR-023`），再依次推进 Wave 11A（P0-1「消灭 6 大孤岛」）与 Wave 11B（P0-2「数据平面与 GPU 直通」）**。
   - *执行顺序*：
     - **Step 1**：在隔离 worktree（`feat/wave11-remediation`）合拢并验绿当前工作区未提交的 Wave 10（`ADR-023`）。
     - **Step 2（Wave 11A / P0-1）**：接通 `Reactor` / `ComputePool` / `CodeView` 持久化增量高亮，打通 `overlay_stack` / `DragSession` 与消除 `widgets/` 中 54 处 `DefaultPack.tokens()` 硬编码，为 `AppRunner` 接入 Live MCP Attach，并补齐 Linux GTK4 输入控制器。
     - **Step 3（Wave 11B / P0-2）**：落地 `Arc<[u8]>` + `content_id` 零拷贝图像、`SceneItem::GlyphRun` + `glifo` 脏节点重排、`PresentTarget` 场景直通 GPU 与 `vello_hybrid` 评估（同时为桌面、嵌入式 Linux 与鸿蒙 `VK_OHOS_SURFACE` 铺路）。
