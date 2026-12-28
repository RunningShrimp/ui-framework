# 2026 五大平台设计语言深度调研与“语义原语 + DLP + OS 壳层桥接”四轴自适应架构规范

> **SSOT 对账说明（ADR-018 / Wave R0–R4）**：本文为历史架构设计基线，现行分层拓扑、依赖边界与命名均以 [FORMAUI-ARCHITECTURE-MASTER.md](./FORMAUI-ARCHITECTURE-MASTER.md) 为准。  
> 多端壳层已收敛至统一 `crates/forma-platform`，设计语言体系收口为可组合 `Theme` + `ControlSkinSpec`（移除旧版 4 个遗留 trait）。  
> 工具面、MCP（单一 JSON-RPC 2.0 协议）与工程门禁统一由 `forma-ax` / `forma-cli` 承载。

> **基准日期**：2026 年 12 月 9 日  
> **上游关联文档**：[2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)  
> **文档定位**：承接新一代跨平台 UI 框架六层架构蓝图（L1 平台抽象层、L5 设计系统层、L6 AX-First 语义层），系统调研 2026 年五大主流平台设计语言最新演进，提出**“语义原语（Semantic Primitives）+ 平台设计语言包（DLP）+ OS 壳层桥接（OS Shell Bridge）”**三层解耦模型、**四轴自适应引擎（Four-Axis Adaptive Matrix）**与**八大人体工学不变量（Ergonomic Invariants）**可执行工程规范。

---

## 目录

1. [核心问题陈述：跨平台设计系统的三重结构性张力](#1-核心问题陈述跨平台设计系统的三重结构性张力)
2. [2026 五大平台设计语言核心规范深度调研](#2-2026-五大平台设计语言核心规范深度调研)
   - [2.1 Apple HIG（Liquid Glass：WWDC25 首发 → WWDC26 2.0 演进）](#21-apple-higliquid-glasswwdc25-首发--wwdc26-20-演进)
   - [2.2 Windows Fluent 2（Windows 11 + Windows App SDK 2.0 / WinUI 3）](#22-windows-fluent-2windows-11--windows-app-sdk-20--winui-3)
   - [2.3 Android Material 3 Expressive（Android 16/17 + 物理弹簧体系）](#23-android-material-3-expressiveandroid-1617--物理弹簧体系)
   - [2.4 GNOME Libadwaita（GNOME 49–51 / Libadwaita 1.8–1.10 收敛自适应）](#24-gnome-libadwaitagnome-4951--libadwaita-18110-收敛自适应)
   - [2.5 Web 平台现代标准体系（W3C DTCG 2025.10 + Interop 2026 + WCAG 2.2/APCA）](#25-web-平台现代标准体系w3c-dtcg-202510--interop-2026--wcag-22apca)
   - [2.6 五大平台核心规范横向对比总表](#26-五大平台核心规范横向对比总表)
3. [三层解耦核心架构：语义原语 + 平台设计语言包（DLP）+ OS 壳层桥接](#3-三层解耦核心架构语义原语--平台设计语言包dlp--os-壳层桥接)
   - [3.1 总体架构拓扑与数据流](#31-总体架构拓扑与数据流)
   - [3.2 第一支柱：语义原语层（Semantic Primitives — 意图与行为 SSOT）](#32-第一支柱语义原语层semantic-primitives--意图与行为-ssot)
   - [3.3 第二支柱：平台设计语言包（DLP — 五维热插拔契约）](#33-第二支柱平台设计语言包dlp--五维热插拔契约)
   - [3.4 第三支柱：OS 壳层桥接层（OS Shell Bridge — 自绘与原生的黄金分割线）](#34-第三支柱os-壳层桥接层os-shell-bridge--自绘与原生的黄金分割线)
4. [四轴自适应引擎（Four-Axis Adaptive Matrix）](#4-四轴自适应引擎four-axis-adaptive-matrix)
   - [4.1 正交四轴信号模型定义](#41-正交四轴信号模型定义)
   - [4.2 四轴冲突仲裁优先级协议（Deterministic Resolution）](#42-四轴冲突仲裁优先级协议deterministic-resolution)
   - [4.3 典型极端场景求解推演](#43-典型极端场景求解推演)
5. [八大人体工学不变量规范（Ergonomic Invariants）](#5-八大人体工学不变量规范ergonomic-invariants)
   - [5.1 不变量清单与量化红线总表（EI-01 至 EI-08）](#51-不变量清单与量化红线总表ei-01-至-ei-08)
   - [5.2 核心不变量数学与运行时守卫细节](#52-核心不变量数学与运行时守卫细节)
6. [工程契约定义、与六层框架集成及自动化校验门禁](#6-工程契约定义与六层框架集成及自动化校验门禁)
   - [6.1 内核核心接口 Schema（Rust 契约示例）](#61-内核核心接口-schemarust-契约示例)
   - [6.2 W3C DTCG 2025.10 兼容的 DLP 清单与表面材质映射表](#62-w3c-dtcg-202510-兼容的-dlp-清单与表面材质映射表)
   - [6.3 与既有六层 UI 框架蓝图的集成映射与验证闭环](#63-与既有六层-ui-框架蓝图的集成映射与验证闭环)
7. [可溯源官方参考资料索引](#7-可溯源官方参考资料索引)

---

## 1. 核心问题陈述：跨平台设计系统的三重结构性张力

在前序调研报告《[2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)》第 7 节指出的八大痛点中，渲染与布局的底层技术正在快速收敛（`wgpu/Vello + Taffy + Parley + AccessKit`），但**上层设计语言与交互体验的跨平台割裂**却在 2025–2026 年进一步加剧：Apple 推出实时光学折射的 **Liquid Glass**，Google 推出强情绪与弹簧物理的 **Material 3 Expressive**，Microsoft 在 Windows App SDK 2.0 开放任意控件级的 **`SystemBackdropElement`（Mica/Acrylic）**，GNOME 51 / Libadwaita 1.10 强化单窗移动/桌面收敛，Web 则借 **Interop 2026** 与 **W3C DTCG 2025.10** 将锚点定位、顶层浮层与样式令牌标准化。

新一代跨平台 UI 框架若沿用旧范式（“一套硬编码皮肤画遍全端”或“对每个平台写死一套独立 Widget 树”），必然陷入三重结构性张力：

1. **视觉统一与平台“恐怖谷（Uncanny Valley）”的张力**：强行把 Material 悬浮按钮和阴影画在 macOS 27 Golden Gate 窗口里，或把 macOS 交通灯和橡皮筋回弹搬到 Windows 11 企业软件中，都会在滚动惯性、按钮确认顺序、焦点环、窗口圆角和右键菜单等微妙处引发强烈的“异物感”。
2. **单一代码库与多维运行环境的张力**：现实设备早已不是简单的“手机 vs 电脑”二分法——iPad 随时接拔妙控键盘、折叠屏在 360dp 与 840dp 间动态展开、4K 桌面窗口被平铺为 500px 窄条、大屏笔记本同时具备触控屏与鼠标。仅靠“平台判断 + 宽度断点”必然导致交互失灵。
3. **高阶美学材质动效与生理可读性/能耗底线的张力**：2025 年 Apple Liquid Glass 初代因过度通透导致复杂背景上的文字辨识度下滑，迫使 Apple 在 WWDC26（iOS 27 / macOS 27）紧急补加全局透明度滑块与边缘加固；物理弹簧过冲也会诱发前庭敏感用户眩晕。**美学可以平台化、个性化，但人类视觉与运动生理底线不可妥协。**

为一次性根治这三重张力，本规范提出：**语义原语（表达“做什么”）× 平台设计语言包 DLP（表达“在某文化下长什么样、怎么动”）× OS 壳层桥接（划清“何处交由系统托管”）**三层解耦体系，由**四轴自适应引擎**实时驱动，并以**八大人体工学不变量**作为不可突破的内核护栏。

---

## 2. 2026 五大平台设计语言核心规范深度调研

### 2.1 Apple HIG（Liquid Glass：WWDC25 首发 → WWDC26 2.0 演进）

- **版本基线与演进脉络**：
  - **WWDC25（2025-06）**：Apple 面向 iOS 26 / iPadOS 26 / macOS 26 Tahoe / visionOS 26 发布近十年最大视觉革新 **Liquid Glass**——基于实时 GPU 渲染的光学折射与动态高光材质，使导航与工具层悬浮于内容之上，色彩实时受底层内容与明暗环境调制。
  - **WWDC26（2026-06 发布，2026-09 随 iOS 27 / iPadOS 27 / macOS 27 Golden Gate 正式推送）**：针对初代通透度争议与窗口圆角不一致问题推出 Liquid Glass 2.0 精修：
    1. **连续透明度偏好滑块**：系统设置新增全局 Liquid Glass 滑块（从 `ultraclear` 至 `fully tinted`），框架必须监听**连续浮点透明度偏好**，而非传统二元开关；
    2. **光学可读性加固**：强化杂乱背景下的漫反射模糊、加暗玻璃轮廓边、提亮镜面高光；
    3. **macOS 27 几何与侧边栏回归克制**：跨所有应用（含第三方）强制统一收紧的**一致窗口圆角半径**；侧边栏由 Tahoe 的悬浮卡片式回归**贴边（edge-to-edge）**布局以消除多余阴影，并恢复**强调色（Accent Color）侧边栏图标**；
    4. **自动滚动边缘效应（Automatic Scroll Edge Effect）**：顶栏承载密集控件时自动形成更高不透明度的视觉隔离带。
- **核心设计规范**：
  - **几何与密度**：强调**同心圆角（Concentric Corner Radius）**；触摸界面全面**胶囊化（Capsule）**以突出可点击性，而 macOS 桌面高密度面板（`Mini` / `Small` / `Medium` 控件）**坚持使用圆角矩形**，避免胶囊在高密度检视器中过度抢戏。
  - **排版与色彩**：统一系统字体 `SF Pro` + `Dynamic Type`（iOS 默认正文 `17pt` / 大标题 `34pt`；macOS 默认正文 `13pt`）；全语义系统色（如 `systemBlue`、`label`、`secondaryLabel`）随明暗与环境色自适应；惯用 `4pt / 8pt` 节奏。
  - **无障碍三级材质/动效降级**：`Reduced Transparency`（增雾化遮蔽背景）、`Increased Contrast`（趋向黑白高对比并叠加清晰描边）、`Reduced Motion`（削弱高光位移并关闭弹性形变）。
  - **壳层与交互惯例**：macOS 顶部全局菜单栏、左上角交通灯窗口控制、主修饰键 `Cmd`、确认按钮居右（Cancel 左 / Primary 右）、弹性橡胶带滚动（Rubber-banding）、触控最小命中目标 `44×44 pt`。

### 2.2 Windows Fluent 2（Windows 11 + Windows App SDK 2.0 / WinUI 3）

- **版本基线与 2026 关键突破**：
  - Fluent 2 是五大设计语言中 **Token 工程化程度最高、企业级桌面生产力密度最成熟** 的体系（`Global → Alias → Component` 严格分层，跨 WinUI 3 / Fluent UI React v9 / Web Components / iOS / Android 对齐）。
  - **Windows App SDK 2.0（2.0.1，2026）+ WinUI 3 Gallery 2.9 重大更新**：新增轻量级控件 **`Microsoft.UI.Xaml.Controls.SystemBackdropElement`**，允许开发者在视觉树**任意局部区域**（侧边栏、卡片、飞出层、自定义面板）放置带 `CornerRadius` 的原生 DirectComposition **Mica 或 Acrylic** 材质，并支持全透明窗口局部贴附系统材质，彻底终结 WinUI 3 过去“只能整窗施加系统背景”的历史限制；同步在 SDK 1.8/2.0 修复原生 Storage Pickers 关闭后窗口键盘焦点丢失的经典壳层问题。
- **核心设计规范**：
  - **材质四分法与严格语义分工**：
    - **Mica / Mica Alt**：不透明但微妙采色用户桌面壁纸（窗口移动时仅单次采样、极低 GPU 损耗），**专用于持久化主窗口底板与标题栏**；
    - **Acrylic**：半透明毛玻璃叠加轻微噪点纹理，**严禁大面积铺底，仅限瞬态浮层（右键菜单、Tooltip、飞出层、搜索联想）**；
    - **Smoke**：半透明暗色遮罩，用于模态弹窗背后隔离视线；
    - **Solid**：常规不透明表面。
  - **自动节能与失焦退化**：窗口失去焦点（Inactive）、系统关闭透明效果、开启省电模式或低端硬件时，Mica 与 Acrylic **强制自动降级为中性纯色**（视觉上同时承担“当前窗口是否激活”的状态提示）。
  - **控件密度与视觉焦点**：按钮标准三档高度 `24px / 32px / 40px`（Small / Medium / Large），正文默认 `14px`（`Segoe UI Variable` 动态光学字重）；键盘焦点采用经典的**双描边视觉环（外白内黑/反色双框）**，保证在任意明暗背景下 100% 清晰可见。
  - **壳层与交互惯例**：右上角窗口控制按钮 + 原生 **Snap Layouts** 悬停分屏触发、主修饰键 `Ctrl`、确认按钮居左（Primary 左 / Cancel 右）、高对比度主题通过系统 `Forced Colors`（Contrast Themes：Aquatic / Desert / Dusk / Night Sky）驱动。

### 2.3 Android Material 3 Expressive（Android 16/17 + 物理弹簧体系）

- **版本基线与 2026 演进**：
  - **Material 3 Expressive（M3E）** 于 2025 年 5 月发布，并在 2025–2026 年随 **Android 16 / Wear OS 6** 及 2026 Google I/O 持续深化（作为 M3 之上的扩展令牌与组件层，而非推倒重来的 M4），核心目标是以**情感化表达（Emotion-driven UX）**提升关键操作的发现率与愉悦感。
- **核心设计规范**：
  - **物理弹簧动效系统（Motion Physics System）**：正式宣布传统“固定时长 + 贝塞尔缓动”令牌停止维护，全面切换为由**阻尼比 $\zeta$（Damping Ratio）**与**刚度 $k$（Stiffness）**驱动的弹簧物理系统（质量 $m=1$）：
    - **双预设方案**：`Expressive`（默认，空间运动带克制过冲回弹，更富弹性生命力）与 `Standard`（稳重收敛）；
    - **双正交家族**：
      - **Spatial Springs（空间弹簧）**：用于位置、尺寸、缩放、旋转、圆角与形状形变，允许 $\zeta < 1$（如 Expressive Fast Spatial 阻尼比可低至 `0.6` 呈现轻快过冲）；
      - **Effects Springs（效果弹簧）**：用于颜色、透明度与海拔阴影变化，**无论哪种方案均严格临界阻尼（$\zeta = 1.0$），绝对禁止颜色/透明度过冲闪烁**；
    - **三档尺寸速度**：`Fast`（按钮/开关等小控件）、`Default`（底部表单/侧栏等局部过渡）、`Slow`（整屏切换）；
    - **无障碍降级**：`prefers-reduced-motion` 开启时，Spatial 令牌瞬时归零（`duration = 0`），Default/Slow Effects 折叠为 Fast Effects。
  - **形态库与按压形变**：扩展 35 种几何装饰形态与平滑 `RoundedPolygon` 形变；按钮升级为 **5 档尺寸（XS–XL）**，支持圆形/方形形态选择与**按压即时圆角形变（Press Morph）**；新增 `SplitButton`、悬浮工具栏（Floating Toolbar）、波浪进度条、多边形形变 `LoadingIndicator`、展开式 Navigation Rail 与带间隔（Gap）的分组列表。
  - **色彩与排版**：延续基于感知均匀 **HCT 色彩空间** 的 Dynamic Color（Monet 墙纸取色 + 5 级 Surface Container 明度阶梯），增强容器内文本饱和度对比；每级字号新增 **`Emphasized` 强调变体**（结合可变字体 Variable Font 轴动画）。
  - **自适应布局与壳层**：五级 **`WindowSizeClass`** 宽度断点（`Compact <600dp` / `Medium 600–839dp` / `Expanded 840–1199dp` / `Large 1200–1599dp` / `Extra-Large ≥1600dp`）驱动 Canonical Layouts（List-Detail / Supporting Pane / Feed）；Android 16+ 强制 **Edge-to-Edge** 沉浸与 `WindowInsets` 避让、预测性返回手势（Predictive Back）、最小触控目标 `48×48 dp`。

### 2.4 GNOME Libadwaita（GNOME 49–51 / Libadwaita 1.8–1.10 收敛自适应）

- **版本基线与 2025–2026 演进**：
  - Libadwaita 已完成与 GTK 4 的设计解耦，成为 Linux 桌面与移动收敛（Convergence）的现代标杆：
    - **Libadwaita 1.8（GNOME 49，2025-09）**：全面拥抱 **CSS Media Queries**（取代旧式分裂文件 `style-dark.css` / `style-hc.css`），新增 `AdwShortcutsDialog` 与 `AdwShortcutLabel`，强化 `.body` 行高与偏好组模型绑定；
    - **Libadwaita 1.9（GNOME 50，2026 春）**：推出期待已久的通用 **`AdwSidebar`**（原生支持分区、Tooltip、右键菜单、拖放目标），正式废弃自动加载分体样式表，并配合 GTK 新图标格式推进状态化/可变线宽图标；
    - **Libadwaita 1.10（GNOME 51 + GTK 4.23.1，2026-09）**：引入**声明式样式 API**、为 `AdwSidebar` / `AdwViewSwitcherSidebar` 增加 `:prefix`/`:suffix` 插槽、增强自适应窗口预览，并**新增 Android 构建支持**。
- **核心设计规范**：
  - **“从最受限环境出发”的收敛自适应**：桌面最小支持尺寸 `1024×600px`，手机形态无缝收敛至 `360×294px`；明确反对把窗口切碎成过多小面板，而是采用渐进披露与标准自适应容器原语：
    - `AdwBreakpoint` / `AdwBreakpointBin`：声明式断点切换布局属性；
    - `AdwNavigationSplitView` / `AdwOverlaySplitView`：宽屏双栏、窄屏自动折叠为页面导航栈；
    - `AdwClamp`：大屏下为内容或列表施加**最大宽度钳制**，杜绝超长文本行与控件物理离散；
    - `AdwDialog`：桌面自动居中模态窗，窄屏自动下沉为底部表单（Bottom Sheet）。
  - **扁平克制材质与语义变量**：拒绝重度实时折射模糊，以清晰明度层次区分窗口/视图/卡片（`--window-bg-color`、`--view-bg-color`、`--card-bg-color`、`--accent-bg-color`），**边框颜色由 `currentColor` 自动派生**，确保普通模式与高对比度模式零手工维护自动适配；支持按钮 `.suggested-action` 与 `.destructive-action` 强语义着色。
  - **壳层与交互惯例**：HeaderBar 客户端窗口装饰（CSD）、通过 **XDG Desktop Portal** 桥接系统 Accent Color / 明暗 / 高对比 / 文件选择 / 通知（兼容 Flatpak 沙箱）、Wayland `preferred_scale` 分数缩放、AT-SPI2 无障碍树。

### 2.5 Web 平台现代标准体系（W3C DTCG 2025.10 + Interop 2026 + WCAG 2.2/APCA）

- **版本基线与 2025–2026 里程碑**：
  - Web 并非单一视觉风格，而是定义跨端互操作底线的**开放元平台标准集合**。2025–2026 年三大里程碑使其原语能力完成代际跃升：
    1. **W3C Design Tokens Format Module `2025.10`（首个稳定版 v1，2025-10 发布）**：由 Google、Microsoft、Meta、Adobe、Figma、Amazon 等联合定稿，正式标准化 `$value` / `$type` / `$description` 与复合 Token JSON 交换格式，Style Dictionary 4 原生一等支持——成为本架构 DLP 包的**标准序列化载体**。
    2. **Interop 2026 跨浏览器 Baseline 集中落地**：Chrome/Edge、Safari、Firefox 联合达成跨引擎一致，核心 UI 能力彻底告别第三方 JS Polyfill：
       - **CSS Anchor Positioning（锚点定位）**：纯声明式将 Tooltip/Popover/Menu 锚定至触发元素，并支持触边自动翻转与 `@container anchored(...)` 状态响应；
       - **Popover API（新增 `popover="hint"` 分层提示）+ `<dialog closedby>` + `:open`**：顶层（Top Layer）原生焦点管理与失焦轻关（Light Dismiss）标准化；
       - **View Transitions**：同文档已达 Baseline，跨文档（MPA）进入 Interop 2026 协同；
       - **Container Size & Style Queries（`@container style(...)`）** 与 **Scroll-driven Animations**、**WebGPU**。
    3. **WCAG 2.2 AA 全面普及与 APCA（WCAG 3 感知对比度）工程化**：确立 `2.5.8` 最小目标尺寸（`24×24 CSS px`）、`2.4.11` 焦点不被遮挡（Focus Not Obscured）、`1.4.4` 200% 文本缩放不破版，并结合 **APCA（Accessible Perceptual Contrast Algorithm）** 弥补传统 WCAG 2.x 暗色模式对比度误判缺陷。
- **核心环境偏好协议**：完整覆盖 `prefers-color-scheme`、`prefers-reduced-motion`、`prefers-reduced-transparency`、`prefers-contrast`、`forced-colors`、`pointer: fine | coarse`、`hover: hover | none`、`dynamic-range: high`——直接启发本架构的**四轴自适应运行时信号模型**。

### 2.6 五大平台核心规范横向对比总表

| 规范维度 | Apple HIG（Liquid Glass 2.0, 2026） | Windows Fluent 2（WinAppSDK 2.0, 2026） | Android M3 Expressive（2026） | GNOME Libadwaita（1.10 / GNOME 51） | Web 现代标准（Interop 2026 + DTCG） |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **核心哲学** | Clarity / Deference / Depth + 实时光学玻璃 | 企业生产力效率 + 严密三层 Token 体系 | 情感化表达 + 物理弹簧 + 动态色彩 | 内容极简优先 + 移动/桌面单窗收敛 | 开放语义原语 + 渐进增强 + 互操作 |
| **标志性材质** | **Liquid Glass**（折射+高光+全局连续透明度滑块） | **Mica**（常驻底板）+ **Acrylic**（瞬态浮层）+ `SystemBackdropElement` | **Tonal Surface Container** 5 级明度色阶（极少用模糊） | **纯色语义分层**（Window/View/Card）+ `currentColor` 边框 | CSS `backdrop-filter` / `light-dark()` / 随宿主退化 |
| **材质降级策略** | 随滑块、`Reduced Transparency` 增雾、`Increased Contrast` 黑白描边 | 失焦窗口/省电/关闭透明自动降为中性纯色 | 依赖 HCT 色度/明度映射高对比主题，无模糊负担 | Media Queries 自动切换暗色与高对比度（强边框） | `prefers-reduced-transparency` + `forced-colors` |
| **动效物理模型** | 弹簧物理 + 随几何/手势移动的镜面高光 + 橡皮筋滚动 | 克制快速缓动 + Connected Animations（少过冲） | **6 档 Spring Tokens**（Spatial 允许过冲 / Effects $\zeta=1$ 零过冲） | 轻量流畅弹簧/过渡，平滑缩放无跳变 | CSS `linear()` 弹簧近似 + View Transitions + Scroll-driven |
| **色彩/Token体系** | 语义系统色 + 环境自适应（未强推 JSON 标准） | **Global → Alias → Component**（极严密） | **HCT / Monet Dynamic Color** + M3E 高饱和角色 | CSS 变量（`--accent-*`/`--window-*`）+ Portal 同步 | **W3C DTCG 2025.10** 标准 JSON 交换规范 |
| **形态与密度** | 触控**胶囊** / macOS 紧凑面板**圆角矩形**；同心圆角；27 版统一窗口圆角 | 紧凑高效（Button `24/32/40px`），正文 `14px` | 35 种几何形态 + 按压圆角形变；5 档按钮（XS–XL） | 清晰卡片/盒装列表（Boxed Lists），留白舒适 | 按容器/输入模态自适应，无强制单一形状 |
| **自适应体系** | Size Classes（Compact/Regular）+ SplitView + 同心容器 | 响应式断点 + NavigationView（Left/Top/Minimal） | **5 级 `WindowSizeClass`** + Canonical Layouts | **`AdwBreakpoint`** + `NavigationSplitView` + **`AdwClamp`** | **Container Size & Style Queries** + Anchor Positioning |
| **最小热区基线** | 触控 `44×44 pt` | 桌面 `32px`（紧凑 `24px`）；触控 `40–48px` | 触控 `48×48 dp`（间隔 `≥8dp`） | 桌面紧凑控件 / 移动端触控友好高度 | **WCAG 2.2 AA `24×24 CSS px`**（AAA `44px`） |
| **对话框确认顺序** | Cancel 左 / **Primary 右** | **Primary 左** / Cancel 右 | Cancel 左 / **Primary 右**（M3 推荐） | Cancel 左 / **Primary 右**（或顶部栏左右） | 依宿主 OS 惯例或右侧主行动 |
| **窗口与壳层特征** | 全局顶栏菜单、左上交通灯、27 贴边侧栏、`Cmd` 键 | 右上三键 + Snap Layouts、窗内菜单、`Ctrl` 键 | 强制 Edge-to-Edge `WindowInsets` + Predictive Back | HeaderBar CSD + XDG Desktop Portal + Wayland 分数缩放 | 浏览器视口 / PWA `window-controls-overlay` |

---

## 3. 三层解耦核心架构：语义原语 + 平台设计语言包（DLP）+ OS 壳层桥接

### 3.1 总体架构拓扑与数据流

为打破“纯自绘像外星软件”与“纯原生绑定碎片化高维护”的两难，本架构将业务 UI 代码与平台视觉实现彻底正交解耦：**业务层永远只编写平台无关的“语义原语”**，渲染管线在运行时结合**四轴自适应信号**与当前激活的 **DLP（Design Language Pack）**完成皮肤与布局解析，并将系统级边界通过 **OS Shell Bridge** 原生托管。

```text
┌───────────────────────────────────────────────────────────────────────────────────┐
│                          业务应用层（单一声明式源码，零平台分支）                     │
│   仅声明意图：AppScaffold / SplitNavigation / Surface(role: Chrome) / ActionTrigger │
└─────────────────────────────────────────┬─────────────────────────────────────────┘
                                          ▼
┌───────────────────────────────────────────────────────────────────────────────────┐
│  支柱一：语义原语层（Semantic Primitives — 意图、状态机与 AX 语义 SSOT）             │
│  · 拓扑原语（Scaffold / Split / DestinationSet） · 浮层原语（Modal / Anchored）     │
│  · 交互原语（Action / Selection / Text / List）  · 表面语义（SurfaceRole 5 角色）   │
│  · 强制绑定：Stable NodeId + AX Role + Accessible Name + Keyboard/Focus Policy     │
└──────────────┬───────────────────────────────────────────────┬────────────────────┘
               │ (实时读取四轴 Signals)                          │ (1:1 同源投影)
               ▼                                               ▼
┌──────────────────────────────────────────────┐  ┌─────────────────────────────────┐
│  四轴自适应解析引擎（Four-Axis Solver）        │  │  同源语义与验证出口               │
│  [轴1 空间几何] [轴2 输入模态]                 │  │  · AccessKit OS 无障碍树增量同步  │
│  [轴3 平台文化] [轴4 无障碍/环境/算力]         │  │  · AI-Native MCP 紧凑快照 (@e1)  │
│  → 按确定性优先级仲裁 + 八大人体工学不变量守卫  │  │  · EI-01~08 运行时/CI 守卫断言   │
└──────────────────────┬───────────────────────┘  └─────────────────────────────────┘
                       │ 解析出 ResolvedStyle / ResolvedAnatomy / ResolvedMotion
        ┌──────────────┴───────────────────────────────┐
        ▼                                              ▼
┌─────────────────────────────────────────┐  ┌──────────────────────────────────────┐
│  支柱二：平台设计语言包（DLP 热插拔层）    │  │  支柱三：OS 壳层桥接层（Shell Bridge） │
│  内置五大官方包 + Brand Overlay 覆写     │  │  委托宿主 OS 托管系统边界：            │
│  1. dlp-apple-liquid-glass (2.0)        │  │  · 窗口装饰/圆角/交通灯/Snap Layouts  │
│  2. dlp-windows-fluent2 (WinAppSDK 2.0) │  │  · 合成器材质挂钩 (Glass/Mica/Acrylic) │
│  3. dlp-android-m3e (Expressive)        │  │  · 全局菜单栏 / 系统文件选择 / Portal  │
│  4. dlp-gnome-adwaita (1.10)            │  │  · 原生 IME / 剪贴板 / 拖拽 / 托盘通知 │
│  5. dlp-web-standard (Interop 2026)     │  │  · 偏好实时订阅(含连续 Glass 透明度)   │
└──────────────────────┬──────────────────┘  └──────────────────┬───────────────────┘
                       ▼                                        ▼
┌───────────────────────────────────────────────────────────────────────────────────┐
│     统一底层执行引擎：Signals DAG → Taffy 布局 → Parley 排版 → wgpu / Vello 渲染     │
└───────────────────────────────────────────────────────────────────────────────────┘
```

### 3.2 第一支柱：语义原语层（Semantic Primitives — 意图与行为 SSOT）

语义原语层拒绝暴露平台私有控件（如禁止业务直接调用 `MacTrafficLightBar` 或 `AndroidBottomSheet`），也拒绝退化为无语义的原始画框（`Div` / `Container`）。它提供四大类、约 24 个高内聚语义原语，每个原语同时封装**视觉槽位契约 + 无头行为状态机（Headless State Machine）+ 键盘焦点策略 + AccessKit/MCP 语义描述**：

| 原语族 | 核心语义原语 | 平台无关意图声明 | 跨平台 / 自适应形态自动映射示例 |
| :--- | :--- | :--- | :--- |
| **1. 导航与拓扑** | `AppScaffold` | 应用顶级结构容器（主导航、工具栏、主画布、辅助面板） | 自动编排安全区 Insets、滚边隔离效果（Apple Scroll Edge）、HeaderBar CSD（GNOME） |
| | `SplitNavigation` | 主从分栏拓扑（Primary + Detail + 可选 Inspector） | `Expanded+` 显示双/三栏；`Compact` 自动折叠为导航推送栈（对齐 `AdwNavigationSplitView`） |
| | `DestinationSet` | 应用一级目的地集合（3–8 项） | `Compact`+触控→Bottom Bar；`Medium`→Navigation Rail；桌面→贴边 Sidebar（macOS 27 / Fluent / `AdwSidebar`） |
| | `CommandSurface` | 顶层命令集（菜单、工具栏、快捷指令面板） | macOS 自动桥接**全局顶部菜单栏**；Win/Linux 渲染窗内菜单或 HeaderBar 溢流菜单；全端响应 `Cmd/Ctrl+K` |
| **2. 层级与浮层** | `ModalPresentation` | 阻断式任务/确认/偏好配置容器 | 桌面→居中 Dialog（或 macOS Window Sheet）；`Compact`/移动端→自动下沉为可手势拖拽的 Bottom Sheet |
| | `AnchoredOverlay` | 锚定于触发源的非模态浮层（Popover / Menu / Tooltip） | 复用 **CSS Anchor Positioning** 同款翻转/防溢出约束算法；区分 `auto`（轻关）与 `hint`（不打断主浮层的 Tooltip） |
| | `TransientFeedback` | 非阻断即时状态反馈（含可选 Undo 动作） | 移动端→底部 Snackbar（避让 FAB/手势条）；桌面端→角落/顶部 Toast |
| **3. 交互与表单** | `ActionTrigger` | 可执行操作触发器（`intent: primary \| secondary \| destructive \| subtle \| ghost`） | 自动套用平台主色、按压微动效（M3E Press Morph / Fluent Subtle Fill / Liquid Glass Specular）、对话确认左右顺序 |
| | `ActionBar` / `SplitAction` | 关联动作组 / 主动作+下拉扩展动作 | 对齐 M3E `SplitButton`、macOS 胶囊工具组、WinUI SplitButton；极端窄屏自动折叠次要项至溢出菜单 |
| | `SelectionControl` | 布尔/单选/多选/分段选择（`Toggle` / `RadioGroup` / `Segmented` / `Picker`） | 桌面高密度选圆角矩形；触控选胶囊/大热区；长选项在移动端可桥接滚轮/底部选择器 |
| | `TextField` / `RichEditor` | 单行/多行/搜索输入（内置 IME、BiDi、校验状态） | 原生 IME 候选窗坐标同步、自动匹配搜索框语义（macOS/iOS 玻璃胶囊、Fluent 底部强调线、M3E 填充/描边） |
| | `CollectionView` | 虚拟化列表/网格/分组设置列表（含 `ContentClamp` 约束） | GNOME/macOS 渲染为分组圆角 Boxed List；M3E 渲染为带 Gap 的分组列表；大屏自动启用最大行宽钳制 |
| **4. 表面材质语义** | `Surface(role)` | 声明表面层级与功能角色，**严禁业务硬编码模糊半径或像素色值** | 将 `Canvas` / `Elevated` / `Chrome` / `Transient` / `Scrim` 交由 DLP 与轴 4 算力/无障碍策略实时解析 |

### 3.3 第二支柱：平台设计语言包（DLP — 五维热插拔契约）

**Design Language Pack（DLP）** 是严格类型化、兼容 **W3C DTCG 2025.10** 的可插拔资产包。每一套 DLP 必须完整实现**五维契约（5-Tuple Contract）**：

1. **三层视觉令牌（`Tokens`）**：
   - `Primitive`：色板（推荐使用感知均匀的 **OKLCH / HCT** 定义色阶）、字阶基准、空间阶梯；
   - `Semantic`：角色别名（`surface.canvas`、`text.primary`、`accent.fill`、`border.subtle`、`status.destructive`）；
   - `Component`：各原语在 `Default / Hover / Pressed / Focused / Selected / Disabled` 六态下的精确绑定。
2. **表面材质协议（`Materials`）**：
   - 为五种抽象 `SurfaceRole` 定义首选材质配方（如调用 OS 合成器材质或 Vello Shader）以及**四级强制降级阶梯**：`Full（全特效） → Balanced（低开销模糊/轻采色） → Solid（节能/失焦纯色） → HighContrast（高对比实色+强制描边）`。
3. **统一物理动效表（`Motion`）**：
   - 采用借鉴 M3 Expressive 的**统一弹簧物理抽象**（避免不同平台混用贝塞尔与弹簧导致内核双轨）：每套 DLP 提供 `Spatial(fast, default, slow)` 与 `Effects(fast, default, slow)` 六组 `(damping_ratio, stiffness)` 参数。例如：
     - `dlp-android-m3e`：`Expressive` 方案下 Spatial `ζ = 0.60–0.80`（灵动微过冲），Effects `ζ = 1.0`；
     - `dlp-windows-fluent2`：Spatial `ζ = 0.95–1.0`、高刚度（利落克制、零拖沓）；
     - `dlp-apple-liquid-glass`：Spatial `ζ = 0.82–0.92`（顺滑自然惯性），联动高光法线偏移参数；
     - `dlp-gnome-adwaita`：Spatial `ζ = 0.90–1.0`，强调窗口缩放平滑收敛。
4. **解剖模板与文化规则（`Anatomy & Idioms`）**：
   - 声明结构级平台文化差异：对话框按钮序（`PrimaryTrailing` vs `PrimaryLeading`）、侧边栏贴边/悬浮策略、窗口控制区避让侧（`Leading` 左上 vs `Trailing` 右上）、触控与桌面形态分叉规则（胶囊 vs 圆角矩形）、滚动越界物理（`RubberBand` vs `EdgeGlow` vs `Clamp`）、默认密度曲线与主修饰键映射（`Cmd` vs `Ctrl`）。
5. **多通道反馈与焦点外观（`Feedback & Focus`）**：
   - 定义焦点指示器绘制协议（Fluent 双描边环、Apple 强调色外晕、M3 高对比实框、Adwaita 虚/实聚焦框）及触觉/声学语义事件映射（`selection_tick`、`impact_light`、`warning_double`）。

#### 三档品牌融合策略（解决企业品牌与原生感的矛盾）

DLP 体系支持业务在应用入口声明三种主题融合策略，而无需重写任何组件：
- **`Native-First`（原生优先）**：100% 跟随宿主 OS 对应 DLP + 自动继承系统 Accent Color 与字体（适合工具软件、IDE、系统级客户端）。
- **`Brand-Adaptive`（品牌自适应，默认推荐）**：锁定宿主 OS 的 DLP 解剖顺序、导航壳层、材质规范与交互习惯，仅通过 **Brand Overlay** 覆写品牌主色（经 HCT/OKLCH 自动派生明暗与高对比色阶）、品牌字体与适度圆角性格。
- **`Unified-Brand`（跨端统一品牌）**：在全平台锁定同一视觉 DLP（如自研品牌包或 Web/M3E 视觉），但**仍强制保留 OS 壳层桥接（窗口控制、菜单栏、IME、快捷键）与八大人体工学不变量**。

### 3.4 第三支柱：OS 壳层桥接层（OS Shell Bridge — 自绘与原生的黄金分割线）

核心原则：**“像素与布局效率交给自绘引擎，系统契约与生态尊严交还 OS 壳层。”** 以下矩阵划定所有跨端能力的明确归属边界：

| 能力域 | 归属决策 | 具体桥接策略与平台映射 | 为什么不能反过来？ |
| :--- | :--- | :--- | :--- |
| **窗口框架与系统控制** | **委托 OS 壳层** | macOS 交通灯 + 27 版统一窗口圆角；Windows 标题栏命中测试（`WM_NCHITTEST`）+ **Snap Layouts**；Wayland `xdg-decoration` / CSD | 自画交通灯或假标题栏会破坏系统分屏、多桌面手势与 OS 升级后的圆角统一性（如 macOS 27 强制统一圆角） |
| **系统级合成器材质** | **OS 挂钩 + 引擎回退** | macOS 26/27 `NSGlassEffectView` / `NSVisualEffectView`；Windows 11 `DwmSetWindowAttribute` + **SDK 2.0 `SystemBackdropElement`**；无合成器支持时回退 Vello 着色器或实色 | 跨窗口采样桌面壁纸与背后其他应用窗口只有 OS 合成器能做到零拷贝低功耗；应用内自绘无法穿透其他进程窗口 |
| **全局菜单栏与托盘** | **委托 OS 壳层** | macOS 自动将 `CommandSurface` 映射至屏幕顶部 `NSMenu`；Linux/Windows 映射系统托盘（StatusNotifier / Shell_NotifyIcon） | macOS 用户肌肉记忆强依赖顶部菜单栏与 Help 搜索；自绘窗内菜单会破坏桌面体验 |
| **文件/打印/权限对话框** | **委托 OS 壳层** | macOS `NSOpenPanel`；Windows Storage Pickers（**桥接层强制保障关闭后恢复焦点**）；Linux **XDG Desktop Portal**；移动系统 Picker | 沙箱授权（Flatpak/App Sandbox/iOS）必须经系统代理才能获得安全文件句柄，且用户信任原生选择器 |
| **文本输入法（IME）与剪贴板** | **委托 OS 壳层** | Parley 上报精确光标矩形（Caret Rect）至 OS IME（TSF / NSTextInputClient / Wayland `zwp_text_input_v3` / Android InputConnection） | CJK 选词浮窗、语音听写、表情面板与系统剪贴板历史无法自绘替代 |
| **无障碍与自动化语义** | **委托 OS 壳层（AccessKit）** | 引擎语义原语树 1:1 增量推送至 AccessKit → `NSAccessibility` / `UIA` / `AT-SPI2` / `UIAccessibility` / `Web ARIA` | 读屏器（VoiceOver/NVDA/Orca/TalkBack）与语音控制仅认 OS 原生无障碍协议 |
| **系统偏好与安全区订阅** | **OS 实时事件流** | 监听明暗、Accent Color、**iOS/macOS 27 连续 `glass_opacity` 滑块**、Reduced Motion/Transparency、Forced Colors、字号倍率、Edge-to-Edge `WindowInsets`、折叠铰链、省电与失焦态 | 驱动四轴自适应引擎毫秒级响应系统环境变化 |
| **应用内画布/列表/表单/动效** | **引擎统一 GPU 自绘** | Taffy 布局 + Parley 排版 + wgpu/Vello 预编译着色器，受当前 DLP 的 Token/Motion/Anatomy 驱动 | 保证 120fps 零卡顿、单代码库高开发效率、像素级无头 CI 验证与 A2UI 运行期生成能力 |

---

## 4. 四轴自适应引擎（Four-Axis Adaptive Matrix）

传统响应式 UI 仅依赖单一维度（屏幕宽度 Media Query）或静态平台宏（`#cfg(target_os = "macos")`），在 2026 年的折叠屏、平板键鼠二合一、桌面分屏与复杂无障碍环境中彻底失效。本框架在内核建立**正交四轴响应式环境模型（`AdaptiveEnvironment`）**——任意一轴发生变更，仅通过细粒度 Signals DAG 增量重算受影响子树，无需整树重建。

### 4.1 正交四轴信号模型定义

```text
                        ┌───────────────────────────────────────┐
                        │   轴 1：空间与几何（Space & Geometry）  │
                        │   · 5 级 WindowSizeClass (Compact~XL) │
                        │   · 局部 Container Size/Style Queries │
                        │   · 安全区 Insets / 折叠铰链 / 分屏态   │
                        └───────────────────┬───────────────────┘
                                            │
┌───────────────────────────────────┐       │       ┌───────────────────────────────────┐
│ 轴 2：输入模态与密度（Input）       │───────┼───────│ 轴 3：平台文化与语言（Platform/DLP）│
│ · Fine Pointer + Hover (鼠/触控板) │       │       │ · 宿主 OS Idiom (Apple/Win/And/   │
│ · Coarse Touch (手指) / Stylus    │       │       │   GNOME/Web)                      │
│ · Keyboard-First / Gamepad / AI   │       │       │ · 激活 DLP + Brand 融合策略        │
│ · 支持运行时热插拔动态切换          │       │       │ · 主修饰键 / 按钮序 / 滚动物理     │
└───────────────────────────────────┘       │       └───────────────────────────────────┘
                                            │
                        ┌───────────────────┴───────────────────┐
                        │ 轴 4：无障碍、环境与算力（A11y & Cap）  │
                        │ · 动态字体倍率 (0.8× ~ 3.0×)           │
                        │ · 对比度 (Standard / High / Forced)    │
                        │ · Reduced Motion / Transparency        │
                        │ · 连续材质透明度 glass_opacity ∈ [0,1] │
                        │ · 窗口失焦 / 省电模式 / GPU 等级 / HDR  │
                        └───────────────────────────────────────┘
```

#### 四轴关键决策矩阵

| 自适应轴 | 运行时信号字段 | 典型动态变化场景 | 触发的自动适配行为 |
| :--- | :--- | :--- | :--- |
| **轴 1：空间与几何** | `window_width_class` (`Compact <600` / `Medium 600–839` / `Expanded 840–1199` / `Large 1200–1599` / `XLarge ≥1600`)、`container_bounds`、`safe_insets`、`fold_hinge` | 桌面窗口拖窄平铺、折叠屏展开、旋转屏幕 | `SplitNavigation` 折叠/展开；`DestinationSet` 在底栏/Rail/侧栏间切换；`ModalPresentation` 在 Dialog/BottomSheet 间切换；大屏自动启用 `ContentClamp` 钳制正文行宽 |
| **轴 2：输入模态与密度** | `primary_pointer` (`Fine` / `Coarse` / `None`)、`hover_capable`、`keyboard_attached`、`active_input_mode`（最近一次真实交互来源） | iPad 接上/拆下妙控键盘；触控屏笔记本用手指点击 vs 鼠标移动 | 切换命中热区底线（`44–48dp` vs `24–32px`）；触控态自动显现原本在鼠标悬浮才露出的次要操作按钮；调整按钮形态（macOS 桌面圆角矩形 ↔ 触控胶囊）；切显快捷键徽章 |
| **轴 3：平台文化与 DLP** | `host_platform`、`active_dlp_id`、`brand_strategy` (`NativeFirst` / `BrandAdaptive` / `UnifiedBrand`) | 同一套源码编译/运行至 macOS、Windows、Android、Linux、Web | 自动解析对应 DLP Token/材质/弹簧参数；翻转对话框确认/取消按钮序；将 `PrimaryMod` 映射至 `Cmd` 或 `Ctrl`；切换系统菜单栏委托 |
| **轴 4：无障碍、环境与算力** | `text_scale`、`contrast_mode`、`reduced_motion`、`reduced_transparency`、`glass_opacity: f32`、`screen_reader_active`、`window_focused`、`power_saver`、`gpu_tier` | 用户拖动 iOS/macOS 27 玻璃透明度滑块；调大字体至 200%；窗口失焦；开启省电模式或 Windows Forced Colors | 材质沿 `Full → Balanced → Solid → HighContrast` 实时平滑降级；Spatial 弹簧归零；水平表单自动堆叠为垂直流防截断；失焦窗口 Mica/Acrylic 自动退化为纯色 |

### 4.2 四轴冲突仲裁优先级协议（Deterministic Resolution）

当四轴信号提出相互矛盾的样式/布局诉求时，内核**禁止依赖 CSS 层叠顺序碰运气**，而执行严格确定的 **五级优先级仲裁链**：

```text
P0（绝对最高）：八大人体工学不变量（EI-01 ~ EI-08）
       ▼ 覆盖
P1：轴 4 — 无障碍与生理安全信号（Forced Colors / High Contrast / Reduced Motion / Text Scale）
       ▼ 覆盖
P2：轴 2 — 输入模态安全约束（Coarse Touch 命中热区、无 Hover 显式可达性）
       ▼ 覆盖
P3：轴 1 — 空间与容器几何约束（不溢出、不截断、避让 SafeArea 与 Hinge）
       ▼ 覆盖
P4：轴 3 — 平台文化 DLP 惯例与品牌美学（材质效果、圆角性格、装饰动效、品牌色）
```

### 4.3 典型极端场景求解推演

**极端复合场景**：用户在 macOS 27 Golden Gate 笔记本上将窗口平铺至左侧窄分屏（`480pt` 宽，`Compact`），同时在系统设置将 Liquid Glass 拖向极透明（`glass_opacity = 0.9`）、开启了 **200% 动态字体缩放**，并偶尔使用外接触控板或辅助触控。

1. **P4（轴 3 Apple DLP）初步提案**：采用 Liquid Glass 透明悬浮工具栏 + 紧凑桌面圆角矩形 + 侧边栏分栏布局 + 右侧主操作按钮。
2. **P3（轴 1 空间 `480pt Compact`）介入**：`SplitNavigation` 立即折叠侧边栏为抽屉/推送栈；多列检视器切换单列流；确认/取消按钮若在 200% 字号下横向超出容器，触发自动纵向堆叠（仍保留主行动优先视觉权重）。
3. **P1（轴 4 `text_scale = 2.0`）介入**：所有文字与控件容器按弹性高度重排，禁止固定像素高度裁切（`EI-03`）。
4. **P0（`EI-02` 感知对比度与材质穿透护栏）终审**：渲染管线检测到 `glass_opacity = 0.9` 叠加复杂壁纸导致顶栏文字实测 APCA 对比度跌至 `Lc 48`（低于正文/控件下限），自动对顶栏局部激活 **Adaptive Scrim + 暗边缘描边（等效苹果自动滚动边缘隔离）**，将有效对比度拉回 `Lc ≥ 75`——**在不破坏 Apple 视觉语言的前提下，守住可读性红线。**

---

## 5. 八大人体工学不变量规范（Ergonomic Invariants）

**人体工学不变量（Ergonomic Invariants, EI）** 是凌驾于一切 DLP 皮肤与品牌覆写之上的**内核级硬契约**。任何自定义组件、第三方 DLP 或 AI 通过 GenUI（A2UI）动态生成的界面，在布局期、渲染期与 CI 无头验收期都必须通过这八条红线检查。

### 5.1 不变量清单与量化红线总表（EI-01 至 EI-08）

| 编号 | 不变量名称 | 生理/认知依据 | 量化红线阈值（不可妥协） | 违例自动守卫 / 修复机制 |
| :--- | :--- | :--- | :--- | :--- |
| **EI-01** | **命中热区与菲茨定律不变量** | Fitts's Law、手指指腹接触面积、WCAG 2.2 `2.5.8` | 触控模态（`Coarse`）：热区 **`≥ 44×44 pt / 48×48 dp`**，相邻热区间距 **`≥ 8 dp`**；精密指针（`Fine`）：热区 **`≥ 24×24 CSS px`** | 内核布局引擎自动为视觉小于阈值的交互节点注入不可见 **`HitSlop` 热区扩展**；若相邻热区发生碰撞则触发 Layout Lint 告警并自动补足间距 |
| **EI-02** | **感知对比度与材质穿透护栏** | WCAG 2.2 AA + APCA 感知亮度模型、2025–2026 Liquid Glass 实证教训 | 普通文本 **WCAG `≥ 4.5:1` 且 APCA `Lc ≥ 75`**；大标题/粗体 **`≥ 3:1` 且 `Lc ≥ 60`**；非文本控件边框/图标 **`≥ 3:1` 且 `Lc ≥ 45`** | 编译期校验静态 Token 对；运行期对半透明材质（Liquid Glass/Acrylic）采样底层局部亮度方差，跌破阈值自动抬升**自适应背板雾度 / Scrim** |
| **EI-03** | **排版行宽与动态缩放弹性不变量** | 扫视眼动疲劳曲线、WCAG 2.2 `1.4.4` / `1.4.10` Reflow | 正文单行宽钳制在 **45–75 拉丁字符（CJK 25–40 字）**；行高 `≥ 1.4×`（CJK `≥ 1.55×`）；字体缩放至 **200%（移动端 300%）** 时零文本截断、零重叠、零非预期水平滚动 | 大屏自动启用 `ContentClamp`；交互容器默认禁止 `overflow: hidden` 硬裁文字，超宽横向组在 `text_scale ≥ 1.5` 时自动降级为纵向堆叠 |
| **EI-04** | **焦点可见性与键盘闭环不变量** | 键盘残障/重度效率用户、WCAG 2.2 `2.4.11` / `2.4.13` | 所有非禁用交互控件 100% 键盘可达；焦点环双对比描边 **`≥ 2px` 且对比度 `≥ 3:1`**；焦点元素**不可被粘性顶栏/浮层遮挡**；模态关闭后 **100% 恢复原触发源焦点** | 内核焦点管理器统一接管 Roving Tabindex、Focus Trap 与 Focus Restoration；聚焦时自动计算滚动避让偏移（避开 Sticky Chrome） |
| **EI-05** | **动效生理安全与响应预算不变量** | 前庭视觉平衡、WCAG `2.3.1` 防癫痫闪烁、Doherty/Nielsen 感知延迟 | 严禁 **`> 3 Hz`** 大面积高对比闪烁；所有空间过渡必须**速度守恒可中断**；直接操控视觉反馈 **`< 16 ms`**，离散响应 **`< 100 ms`**，`> 400 ms` 必显进度态；`Reduced Motion` 下空间位移归零 | 动画引擎强制由统一弹簧物理求解器托管（保留当前速度矢量随时转向）；Effects 弹簧锁定 $\zeta = 1.0$ 零过冲；系统偏好一键切断位移 |
| **EI-06** | **几何同心度与安全区避让不变量** | 格式塔完形视觉连续性、现代异形屏/折叠屏物理边界 | 嵌套圆角满足同心方程 $R_{\text{inner}} = \max(R_{\min}, R_{\text{outer}} - \text{padding})$；任何交互节点不得侵入 OS 安全区（刘海/灵动岛/手势条/交通灯/Snap区/折叠铰链） | 渲染容器支持自动继承父圆角并推导子圆角；`AppScaffold` 强制消费 OS Shell Bridge 推送的 `SafeInsets` 与 `HingeRect` |
| **EI-07** | **危险操作隔离与 AI HITL 护栏** | 防误触容错（Norman 防呆原则）、Agent 安全治理 | `destructive` 动作禁止绑定默认 Enter 提交键；必须提供 **可撤销窗口（Undo ≥ 5s）** 或 **明确二次确认**；触控下与安全主操作保持间距隔离；AI Agent 触发变更/破坏性 Action 强制经过 **HITL 视觉审批** | `ActionTrigger(intent: Destructive)` 内核级拦截默认提交；L6 MCP Server 依据 Action 权限分级强制拉起审批浮层 |
| **EI-08** | **语义同源与零“仅悬浮”不变量** | 多模态平等可达性、AX-First 架构底线 | 禁止任何核心功能仅在 `Hover` 态可发现/触发；禁止仅用色彩单一通道编码状态（必叠加图标/文案/形状）；渲染树、AccessKit 无障碍树与 MCP 语义树 **1:1 稳定同源** | 静态编译器/Lint 禁止在无替代入口时挂载 Hover-only Action；所有交互原语编译期强制要求非空 `AccessibleName` 与语义 `Role` |

### 5.2 核心不变量数学与运行时守卫细节

1. **EI-01 不可见热区补偿（HitSlop 自动求解）**：
   对于任意处于布局树中的交互原语，给定其视觉边界盒 $(w_v, h_v)$ 与当前输入模态要求的最小热区下限 $T_{\min}$（`Coarse = 44pt/48dp`，`Fine = 24px`），内核自动计算对称热区扩展：
   $$\Delta x = \max\left(0,\ \frac{T_{\min} - w_v}{2}\right), \quad \Delta y = \max\left(0,\ \frac{T_{\min} - h_v}{2}\right)$$
   命中测试阶段若相邻两个兄弟元素的扩展热区重叠，按两元素中心连线的 **Voronoi 中垂线** 裁剪归属，绝不出现“点到 A 却误触 B”或死区。

2. **EI-02 半透明玻璃动态对比度护栏（Adaptive Glass Legibility Guard）**：
   借鉴 Apple Liquid Glass 2025 → 2026 的真实工业教训，引擎在合成 `SurfaceRole::Chrome` 或 `SurfaceRole::Transient` 材质时执行闭环保护：
   - 对底层离屏纹理做低分辨率降采样（Mipmap Level 4，开销 <0.1ms），计算文字区域背景的平均亮度 $Y_{\text{bg}}$ 与亮度方差 $\sigma_Y^2$；
   - 结合当前文字前景色 $Y_{\text{fg}}$ 实时评估感知对比度 $L_c$；
   - 当 $L_c < L_{c,\text{target}}$ 或背景高频杂乱（$\sigma_Y^2 > \theta$）时，在保留镜面高光与折射边的前提下，自动按差额注入动态磨砂雾度增益 $\Delta \text{blur}$ 与自适应背板提亮/压暗遮罩 $\alpha_{\text{scrim}}$，直至实测 $L_c \ge L_{c,\text{target}}$。

3. **EI-06 嵌套同心圆角推导**：
   $$R_{\text{inner}} = \begin{cases} 0, & \text{if } R_{\text{outer}} = 0 \\ \max(R_{\min},\ R_{\text{outer}} - p), & \text{otherwise} \end{cases}$$
   其中 $p$ 为父容器内边距（padding），$R_{\min}$ 由当前 DLP 指定（例如 `2dp/4pt`），避免外圆内方或外圆角小于内圆角的“鼓包畸变”。

---

## 6. 工程契约定义、与六层框架集成及自动化校验门禁

### 6.1 内核核心接口 Schema（Rust 契约示例）

以下强类型契约可直接落地于新一代框架的 Rust 内核（对应 `L1 平台桥接`、`L4 响应式 Signals` 与 `L5 设计系统`）：

```rust
/// 四轴自适应运行时环境（全部由细粒度 Signals 驱动，单轴变更增量传播）
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveEnvironment {
    // 轴 1：空间与几何
    pub window_size_class: WindowSizeClass, // Compact | Medium | Expanded | Large | XLarge
    pub safe_insets: EdgeInsets,
    pub fold_hinge: Option<Rect>,
    pub window_tiled: bool,

    // 轴 2：输入模态与密度
    pub primary_pointer: PointerPrecision,  // Fine | Coarse | None
    pub hover_capable: bool,
    pub active_input: InputSource,          // Mouse | Touch | Stylus | Keyboard | Gamepad | Agent
    pub density_preference: DensityLevel,   // Compact | Standard | Comfortable

    // 轴 3：平台文化与设计语言
    pub host_platform: HostPlatform,        // AppleMacOS | AppleIOS | Windows | Android | GnomeLinux | Web
    pub active_dlp: DlpId,
    pub brand_strategy: BrandStrategy,      // NativeFirst | BrandAdaptive | UnifiedBrand

    // 轴 4：无障碍、环境与算力预算
    pub color_scheme: ColorScheme,          // Light | Dark
    pub contrast_mode: ContrastMode,        // Standard | High | ForcedColors
    pub text_scale: f32,                    // 0.8 ..= 3.0
    pub reduced_motion: bool,
    pub reduced_transparency: bool,
    pub glass_opacity: f32,                 // 0.0 (ultraclear) ..= 1.0 (fully tinted)，原生对齐 iOS/macOS 27
    pub screen_reader_active: bool,
    pub window_focused: bool,
    pub power_saver: bool,
    pub gpu_tier: GpuTier,                  // High | Standard | Constrained | Headless
}

/// 平台无关的五类语义表面角色（业务层严禁硬编码 blur/mica/glass）
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SurfaceRole {
    Canvas,     // 主内容底层画布（滚动内容区）
    Elevated,   // 抬升内容容器（卡片、分组列表）
    Chrome,     // 持久化导航/工具壳层（侧边栏、顶栏、底栏）
    Transient,  // 瞬态浮层（右键菜单、Popover、Tooltip）
    Scrim,      // 模态遮罩隔离层
}

/// 统一物理弹簧契约（Spatial 允许过冲，Effects 强制临界阻尼 ζ = 1.0）
#[derive(Copy, Clone, Debug)]
pub struct MotionPhysicsTable {
    pub spatial_fast: SpringSpec,
    pub spatial_default: SpringSpec,
    pub spatial_slow: SpringSpec,
    pub effects_fast: SpringSpec,    // 内核断言 damping_ratio >= 1.0
    pub effects_default: SpringSpec, // 内核断言 damping_ratio >= 1.0
    pub effects_slow: SpringSpec,    // 内核断言 damping_ratio >= 1.0
}

/// OS 壳层桥接统一 Trait（L1 平台抽象层实现）
pub trait OsShellBridge: Send + Sync {
    fn sync_window_chrome(&self, spec: &WindowChromeSpec);
    fn attach_compositor_backdrop(&self, region: Rect, radius: f32, material: NativeBackdrop) -> bool;
    fn sync_global_menu_bar(&self, commands: &CommandTree);       // macOS 生效，其他端 no-op
    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture; // 内置焦点恢复守卫
    fn update_ime_caret_rect(&self, rect: Rect);
    fn push_accesskit_update(&self, update: AccessKitTreeUpdate);
    fn subscribe_environment_signals(&self, sink: EnvSignalSink);
}
```

### 6.2 W3C DTCG 2025.10 兼容的 DLP 清单与表面材质映射表

每套平台 DLP 通过标准 **W3C DTCG `2025.10`** JSON 清单分发（与 Figma、Style Dictionary 4 及 AI Package Skills 无缝互通）：

```json
{
  "$schema": "https://tr.designtokens.org/format/2025.10/schema.json",
  "$extensions": {
    "ui.dlp": {
      "id": "dlp-apple-liquid-glass",
      "version": "2.0.0",
      "target_os": ["macos-27", "ios-27", "ipados-27"],
      "idioms": {
        "dialog_primary_position": "trailing",
        "window_controls_side": "leading",
        "primary_modifier": "meta",
        "scroll_overshoot": "rubber_band",
        "sidebar_style": "edge_to_edge",
        "desktop_compact_shape": "rounded_rect",
        "touch_shape": "capsule"
      }
    }
  },
  "surface": {
    "chrome": {
      "$type": "color",
      "$value": "oklch(0.96 0.005 250 / 0.68)",
      "$extensions": {
        "ui.material": {
          "preferred": "os_liquid_glass",
          "opacity_slider_binding": "env.glass_opacity",
          "fallback_chain": ["vello_frosted_refraction", "solid_tinted", "high_contrast_bordered"],
          "legibility_guard": { "min_apca_lc": 75, "adaptive_scrim": true }
        }
      }
    }
  },
  "motion": {
    "spatial": {
      "fast": { "$type": "cubicBezier", "$extensions": { "ui.spring": { "damping": 0.84, "stiffness": 520 } } }
    },
    "effects": {
      "fast": { "$type": "cubicBezier", "$extensions": { "ui.spring": { "damping": 1.0, "stiffness": 600 } } }
    }
  }
}
```

#### 五大平台 `SurfaceRole` 材质解析与降级映射总表

| `SurfaceRole` | Apple Liquid Glass 2.0 | Windows Fluent 2 (SDK 2.0) | Android M3 Expressive | GNOME Libadwaita 1.10 | Web Standard (2026) | 轴 4 降级底线（省电/失焦/高对比） |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`Canvas`** | 语义纯色系统底板 | Solid / 局部透明窗底 | `surface`（HCT 色阶） | `--window-bg-color` / `--view-bg-color` | `Canvas` / 语义纯色 | 高对比纯色（Forced Colors 遵循 `Canvas`） |
| **`Elevated`** | 微高光层 / 同心卡片 | Card 浅浮层 + 1px 细腻描边 | `surfaceContainerHigh` | `--card-bg-color` + `currentColor` 边 | 轻阴影 + 语义色边 | 纯色 + 2px 高对比实边框 |
| **`Chrome`** | **OS Liquid Glass**（随滑块 + 27 版贴边侧栏 + 自动滚边） | **OS Mica / Mica Alt**（`SystemBackdropElement`） | `surfaceContainer`（无模糊，强调形变指示器） | HeaderBar + `AdwSidebar` 语义分层底 | 轻量 `backdrop-filter` 或实色顶栏 | 失焦/节能→中性纯色；高对比→实色+分割线 |
| **`Transient`** | **OS Liquid Glass** 胶囊/圆角浮层 + 强边缘对比 | **OS Acrylic**（毛玻璃+微噪点+清晰阴影） | `surfaceContainerHighest` + 弹性展开 | Popover 实色卡片 + 柔和阴影 | Top Layer Popover（Anchor Positioning） | 降级为不透明高对比浮层 + 明显外描边 |
| **`Scrim`** | 轻柔暗化渐变遮罩 | **Smoke** 暗色遮罩 | `scrim` 32% 不透明黑 | 柔和暗色模态遮罩 | `::backdrop` 半透明遮罩 | 保持视觉隔离，不遮挡焦点轮廓 |

### 6.3 与既有六层 UI 框架蓝图的集成映射与验证闭环

本规范并非独立于前序报告的另起炉灶，而是对《[2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md#L427-L456)》所提六层架构的**精确纵向填充**：

- **落入 L1（平台抽象与无障碍层）**：实现 `OsShellBridge` 各端适配（macOS AppKit/Metal、Windows Win32/DirectComposition/WinAppSDK 2.0、Linux Wayland/XDG Portal、Android NDK/Insets、Web DOM/Canvas）与系统偏好实时信号流。
- **落入 L2（图形渲染与无头后端层）**：在 `wgpu/Vello` 中预编译轻量级高斯模糊、微噪点 Acrylic 与 Adaptive Scrim 降级着色器，并在 **Headless 无头离屏后端** 支持像素级对比度采样验证。
- **落入 L3（布局与排版引擎层）**：在 `Taffy` 中集成 `HitSlop` 自动热区补偿与 `ContentClamp` 最大行宽约束；在 `Parley` 中集成动态字体倍率缩放、行高底线与 IME 光标矩形回传。
- **落入 L4（响应式与保留树层）**：将 `AdaptiveEnvironment` 四轴注册为根级 Signals，确保单轴变化（如窗口跨越 `600dp` 或拖动玻璃透明度滑块）实现 $O(\Delta \text{Node})$ 增量重算。
- **落入 L5（组件与设计系统层）**：沉淀 24 个语义原语、W3C DTCG 2025.10 解析器、五大内置 DLP 与 Brand Overlay 引擎，每套 DLP 附带官方 `SKILL.md`（借鉴 Flutter Package Skills，防止 AI 误用平台样式）。
- **落入 L6（AI-Native / AX 协议层）**：内嵌 MCP Server 新增 **`audit_ergonomics`** 自动化体检工具与矩阵仿真器——AI Agent 可在无头 CI 沙箱中一键遍历 **`5 套 DLP × 3 档窗口宽度 × 2 种输入模态 × (默认 + 200% 字号 + 高对比 + 极透明)`** 组合矩阵，自动运行 EI-01 至 EI-08 像素/布局/焦点/语义断言，任何不变量违例直接阻断合并并输出精确定位到 `NodeId` 的修复建议。

#### 分阶段落地节奏建议

1. **MVP-1（核心骨架与两套桌面 DLP）**：打通 `AdaptiveEnvironment` 四轴 Signals + 12 个核心语义原语 + `OsShellBridge`（macOS / Windows）+ `dlp-apple-liquid-glass` / `dlp-windows-fluent2` + 编译期/无头 CI 校验 `EI-01 ~ EI-04`。
2. **MVP-2（Linux/Web 扩展与完整不变量护栏）**：补齐 `dlp-gnome-adwaita`（Wayland/XDG Portal）与 `dlp-web-standard`（Anchor Positioning / DTCG 导出），落地动态玻璃对比度守卫（`EI-02` 运行时采样）、同心圆角推导（`EI-06`）与 MCP `audit_ergonomics` 闭环。
3. **MVP-3（移动收敛与 M3E 物理动效）**：扩展 `dlp-android-m3e`（完整 6 档弹簧物理 + 按压形变 + 5 级 `WindowSizeClass` + Edge-to-Edge/Hinge Insets），开放第三方 DLP 与 Brand Overlay 插件生态。

---

## 7. 可溯源官方参考资料索引

- **Apple HIG & Liquid Glass（2025–2026）**：
  - [WWDC25 Session 356: Get to know the new design system](https://developer.apple.com/videos/play/wwdc2025/356/)
  - [WWDC25 Session 219: Meet Liquid Glass](https://developer.apple.com/videos/play/wwdc2025/219/)
  - [Apple Newsroom: Apple introduces a delightful and elegant new software design (2025-06)](https://www.apple.com/newsroom/2025/06/apple-introduces-a-delightful-and-elegant-new-software-design/)
  - [The Verge: Apple announces macOS 27 Golden Gate with Liquid Glass updates (2026-06)](https://www.theverge.com/tech/943695/apple-wwdc-2026-macos-27-macbook-mac-announcement-features)
  - [iOS 27 & macOS 27 Liquid Glass Changes Summary (2026)](https://liquidglassdesign.com/blog/ios-27-liquid-glass-changes)
- **Windows Fluent 2 & Windows App SDK 2.0（2025–2026）**：
  - [Fluent 2 Design System — Material Guidelines](https://fluent2.microsoft.design/material)
  - [Windows App SDK 2.0 Release Notes (`SystemBackdropElement`)](https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/release-notes/windows-app-sdk-2-0)
  - [Windows App SDK 1.8 Release Notes (Storage Picker Focus Fix)](https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/release-notes/windows-app-sdk-1-8)
  - [Microsoft #ifdef Windows: Announcing WinUI 3 Gallery 2.9](https://devblogs.microsoft.com/ifdef-windows/announcing-winui-3-gallery-2-9/)
- **Android Material 3 Expressive（2025–2026）**：
  - [Material Design 3 Official Portal](https://m3.material.io/)
  - [M3 Expressive: New Motion Physics System](https://m3.material.io/blog/m3-expressive-motion-theming)
  - [Material 3 Motion — How It Works & Spring Specs](https://m3.material.io/styles/motion/overview/how-it-works)
  - [Jetpack Compose Material 3 Release Notes (`SplitButton`, `LoadingIndicator`)](https://developer.android.com/jetpack/androidx/releases/compose-material3)
- **GNOME HIG & Libadwaita 1.8–1.10（2025–2026）**：
  - [GNOME Human Interface Guidelines — Scaling & Adaptiveness](https://developer.gnome.org/hig/guidelines/adaptive.html)
  - [GNOME HIG — UI Styling](https://developer.gnome.org/hig/guidelines/ui-styling.html)
  - [Libadwaita CSS Variables Reference](https://gnome.pages.gitlab.gnome.org/libadwaita/doc/1-latest/css-variables.html)
  - [GNOME 50 Developer Release Notes (Libadwaita 1.9 & `AdwSidebar`)](https://release.gnome.org/50/developers/index.html)
  - [GNOME 51 Developer Release Notes (Libadwaita 1.10 & GTK 4.23)](https://release.gnome.org/51/developers/)
  - [GNOME Libadwaita GitLab Releases (`1.10.0`)](https://gitlab.gnome.org/GNOME/libadwaita/-/releases)
- **Web 平台标准（W3C DTCG 2025.10 / Interop 2026 / WCAG 2.2）**：
  - [W3C Design Tokens Community Group — First Stable Version `2025.10`](https://www.w3.org/community/design-tokens/2025/10/28/design-tokens-specification-reaches-first-stable-version/)
  - [W3C DTCG Official GitHub Repository](https://github.com/design-tokens/community-group)
  - [web.dev: Interop 2026 — Anchor Positioning, Popover `hint`, View Transitions](https://web.dev/blog/interop-2026?hl=en)
  - [Web Platform Tests Interop 2026 Specification README](https://github.com/web-platform-tests/interop/blob/main/2026/README.md)
