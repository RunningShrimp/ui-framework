# ADR-002：跨端原生设计语言机制（语义原语 × 平台设计语言包 DLP × OS 壳层桥接）与八大人体工学不变量

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [2026 五大平台设计语言深度调研与四轴自适应架构规范](../architecture/platform-design-languages-and-adaptive-architecture.md)
  - [FormaUI 核心引擎架构与人体工学 API 设计规范](../architecture/core-engine-and-ergonomic-api.md)

---

## 1. 背景与决策驱动（Context & Decision Drivers）

2025–2026 年五大主流操作系统在视觉材质、物理动效与窗口形态上出现显著分化：Apple HIG 进入实时光学折射与连续透明度控制的 **Liquid Glass 2.0**（iOS 27 / macOS 27），Windows App SDK 2.0 开放任意视觉区域级的 **`SystemBackdropElement`（Mica / Acrylic）**，Android **Material 3 Expressive** 全面以双家族物理弹簧取代贝塞尔曲线，GNOME 51 / Libadwaita 1.10 强化单窗收敛，Web 则以 **W3C DTCG 2025.10** 与 **Interop 2026** 收口标准。

传统跨平台框架陷入两极失效：
- **纯自绘统一皮肤派（如早期 Flutter / Avalonia 默认模式）**：跨端像素一致但在各宿主 OS 上呈现明显“异物感”（macOS 上缺少全局菜单栏与交通灯材质融合、Windows 上按钮确认序与聚焦环错位、Android 缺少动态取色与预测性返回）。
- **纯原生控件包装派（如 React Native / .NET MAUI）**：被迫维护 3–5 套底层原生控件桥接，极难覆盖 Linux 桌面与 Web，且难以提供零抖动统一自绘能力与轻量化无头 CI 视觉测试。

---

## 2. 备选方案评估（Considered Options）

| 维度 | 方案 A：全端单一自定义皮肤 | 方案 B：包装各 OS 原生控件树 | **方案 C（采纳）：语义原语 + 热插拔平台 DLP + OS 壳层桥接（GPU 自绘内容区 + 原生系统边界）** |
| :--- | :--- | :--- | :--- |
| 各端设计语言还原度 | 低（异物感强） | 高（但自定义扩展困难且跨端行为易漂移） | **高（视觉材质 + 导航结构 + 弹簧物理 + 系统菜单/弹窗/IME 全维度还原）** |
| 业务代码维护成本 | 低（一套代码） | 中高（大量 `Platform.OS` 条件分支） | **极低（业务代码零平台分支，仅写语义意图原语）** |
| 品牌定制弹性 | 高 | 低（改造原生控件成本极高） | **高（一行配置在 `Native-First` / `Brand-Adaptive` / `Unified-Brand` 三档无缝切换）** |
| 跨端覆盖与无头测试 | 全覆盖 + 可无头测试 | 难覆盖 Linux/Web，强依赖重型模拟器 | **全覆盖（Win/macOS/Linux/iOS/Android/Web）+ 毫秒级无头五端 DLP 矩阵回归** |

---

## 3. 架构决策（Decision）

1. **三层解耦模型**：
   - **语义原语层（Semantic Primitives）**：业务源码仅编写平台无关的语义原语（`AppShell`、`Navigation`、`Action`、`Sheet`、`ConfirmDialog`、`TextField`、`Switch`、`CommandPalette` 及五类 `SurfaceRole`：`Canvas`/`Elevated`/`Chrome`/`Transient`/`Scrim`）。严禁业务代码直接写死平台控件名。每个交互原语强制绑定 `Stable NodeId + AX Role + Accessible Name + State Machine`，1:1 同源投影至 AccessKit 与 MCP 语义树。
   - **平台设计语言包（DLP，兼容 W3C DTCG 2025.10）**：内置五大官方热插拔 DLP（`apple-hig-2026`、`windows-fluent2`、`android-m3-expressive`、`gnome-adwaita`、`web-adaptive`），从**视觉三层 Token、材质降级链、统一 6 档物理弹簧、解剖结构/按钮确认序/快捷键修饰键、反馈与焦点环**五个维度完整投影语义原语。
   - **OS 壳层桥接（OS Shell Bridge）**：明确黄金分割线——**内容画布统一由 `wgpu/Vello` GPU 渲染，系统边界全权委托宿主 OS**（真实窗口装饰/圆角/Snap Layouts、OS 合成器 `NSGlassEffectView`/`SystemBackdropElement` 背景材质挂钩、macOS 真实全局菜单栏、系统托盘、原生文件选择器/XDG Portal、原生 IME 候选窗、触觉反馈与系统偏好事件流）。
2. **四轴自适应引擎（Four-Axis Adaptive Matrix）**：
   - 摒弃简单的“平台 + 宽度”判断，由四条正交运行时信号实时驱动：**① 空间与几何（5 级 WindowSizeClass/SafeInsets/折叠铰链）**、**② 输入模态与密度（Fine/Coarse/Keyboard/Agent 热切换）**、**③ 平台文化与品牌融合策略**、**④ 无障碍、环境与算力（字体 0.8×–3.0×、对比度、Reduced Motion/Transparency、连续 `glass_opacity`、省电/失焦降级）**。
3. **八大人体工学不变量（EI-01 至 EI-08）作为不可突破的 P0 内核护栏**：
   - 冲突仲裁强制遵循：`P0 人体工学不变量 > P1 无障碍与生理安全 > P2 输入模态安全 > P3 空间几何防溢出 > P4 平台惯例与品牌美学`。
   - 包括：触控 `≥ 44pt/48dp` 与指针 `≥ 24px` 自动 Voronoi `HitSlop`（EI-01）、`WCAG ≥ 4.5:1 & APCA Lc ≥ 75` 及玻璃背景动态亮度方差保护（EI-02）、行宽 45–75 字符与 300% 字号零截断（EI-03）、全键盘闭环与焦点防遮挡（EI-04）、防 >3Hz 闪烁与 `<16ms/<100ms` 响应（EI-05）、同心圆角公式与安全区避让（EI-06）、危险操作隔离与 AI HITL 护栏（EI-07）、语义同源与禁止“仅悬浮”核心交互（EI-08）。

---

## 4. 演进后果与验证保障（Consequences & Verification）

- **正面收益**：开发者写一套语义清晰、可读性极高的业务界面，在 macOS/Windows/Linux/iOS/Android/Web 上均呈现符合宿主平台文化与人体工学底线的原生体验；第三方亦可基于标准 DTCG + Trait 契约发布自定义设计语言包。
- **验证保障**：无头测试引擎 `forma test --matrix-dlp` 可在单台 Linux CI 机器上，毫秒级模拟五套 DLP × 四轴极端组合，自动校验 `EI-01 ~ EI-08` 机器探针，彻底防止“改了 Windows 破坏 macOS”或“玻璃通透导致文字不可读”的跨端回归。
