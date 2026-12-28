# FormaUI 双旗舰自举应用：产品与技术设计总览

> **日期**：2026-12-28 · **状态**：Draft for Review  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **上游依据**：[SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [TASK-CHARTER.md](../../sdd/v3/TASK-CHARTER.md) · [FUTURE-DIRECTION-AND-ROADMAP.md](../../research/FUTURE-DIRECTION-AND-ROADMAP.md) §7  
> **架构护栏**：[ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-022](../../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md)

本目录给出 `SPEC-V3-05` 两款旗舰自举应用（Dogfooding Apps）的**功能域/非功能域拆分、产品设计与技术设计**。两款应用均位于 `crates/` 之外的 `apps/` 目录，严格维持 `ADR-018` 的 11 核心 crate 上限，用真实产品验证 Waves 12–15 全部引擎、平台、AI 治理与嵌入式能力。

---

## 1. 双旗舰战略定位对照

| 维度 | `Forma-Inspect`（`apps/forma-inspect/`） | `Forma-HMI-Twin`（`apps/forma-hmi-twin/`） |
| --- | --- | --- |
| 战略锚点 | 锚点 A（AI 可操作桌面与开发者工具）+ 锚点 C（HarmonyOS PC `2in1`） | 锚点 B（宽松开源 Rust 嵌入式/边缘 HMI）+ 锚点 C（HarmonyOS 移动/PC `2in1`） |
| 一句话定位 | 零 WebView、可自我审查的轻量级 MCP Server & Agent 桌面调试器 | 单仓双目标的工业边缘设备屏（DRM/KMS + 旋钮/触控）与伴侣诊断数字孪生台 |
| 目标受众 | AI Agent 工程师、MCP 服务开发者、FormaUI 应用开发者 | 工业自动化/机器人/能源/医疗设备厂商、现场操作员与远程工艺工程师 |
| 覆盖上游波次 | Wave 12 (`GlyphRun`/GPU/VSync)、Wave 13 (IME/剪贴板/A11y/Wayland)、Wave 14 (OHOS PC `2in1`) | Wave 12 (DPR/渲染)、Wave 13 (A11y/输入)、Wave 14 (`FHMC` 接续 / Python `HilHarness`)、Wave 15 (DRM/KMS/`evdev`/`HMI_CJK_16`/MCU) |
| 硬性门槛 | stripped 二进制 `< 8 MiB`、稳态 RSS `< 30 MB`、自举 `LiveAxBridge` | RPi 冷启动 `< 100 ms`、`embedded_hmi_pack` `\|Lc\| >= 75`、HITL 不可绕过、Python HIL 全绿 |
| 设计文档 | [FORMA-INSPECT-PRODUCT-AND-TECH-DESIGN.md](./FORMA-INSPECT-PRODUCT-AND-TECH-DESIGN.md) | [FORMA-HMI-TWIN-PRODUCT-AND-TECH-DESIGN.md](./FORMA-HMI-TWIN-PRODUCT-AND-TECH-DESIGN.md) |

---

## 2. 功能域与非功能域总索引矩阵

| 应用 | 功能域（Functional Domains） | 非功能域（Non-Functional Domains） | 核心依赖规格 |
| --- | --- | --- | --- |
| **`Forma-Inspect`** | `FI-FD1` 连接与目标会话<br>`FI-FD2` 语义树与视觉叠层检视<br>`FI-FD3` 协议流量与增量日志观测<br>`FI-FD4` 交互操控与人因体检<br>`FI-FD5` HITL 安全治理与审计溯源<br>`FI-FD6` 诊断导出与自举验证 | `FI-NFD1` 性能与资源占用（`<8 MiB` / `<30 MB`）<br>`FI-NFD2` 安全与信任边界（`0600` / `EI-07`）<br>`FI-NFD3` 容错与稳定性（零 panic / 断线保态）<br>`FI-NFD4` 跨平台与无障碍（4 端 / `\|Lc\|>=75`）<br>`FI-NFD5` 架构边界与可维护性（外置 `apps/`）<br>`FI-NFD6` 可测性与自证闭环（`VirtualClock`/Self-Attach） | `SPEC-V3-01`<br>`SPEC-V3-02`<br>`SPEC-V3-03`<br>`SPEC-V3-05-R1` |
| **`Forma-HMI-Twin`** | `HT-FD1` 实时遥测采集与多维可视化<br>`HT-FD2` 分级报警与安全联锁<br>`HT-FD3` 边缘设备现场操控与物理输入<br>`HT-FD4` 远程伴侣台与数字孪生同步<br>`HT-FD5` AI 诊断与 HITL 安全参数校准<br>`HT-FD6` 硬件在环（HIL）自动化测试 | `HT-NFD1` 实时性与极低资源占用（`<100 ms` / strip）<br>`HT-NFD2` 工业人因与功能安全（`>=48 dp` / 限幅）<br>`HT-NFD3` 离线自治与硬件容错（DRM→fbdev/热插拔）<br>`HT-NFD4` 工业网络安全与可追溯性（SHA-256 链）<br>`HT-NFD5` 单仓双目标同构性（纯 `domain/`）<br>`HT-NFD6` 开源许可与长期合规（MIT/Apache-2.0） | `SPEC-V3-01`<br>`SPEC-V3-02`<br>`SPEC-V3-03`<br>`SPEC-V3-04`<br>`SPEC-V3-05-R2` |

---

## 3. 跨应用共享资产与 `ADR-017` / `ADR-018` 防膨胀护栏

| 层级 | 允许放置的内容 | 严禁放置的内容 |
| --- | --- | --- |
| **核心 11 Crate（`crates/`）** | 通用 `no_std` 微内核、布局、文本、渲染、设计令牌、运行时、平台 PAL、`forma-ax` 协议与 `forma-cli` 工具 | 任何 MCP 调试器专属状态机、工业温控/PID 业务模型或硬编码页面组件 |
| **可复制模板（`recipes/`）** | 6 份通用垂直切片（如 `ai-chat-stream/view.rs` 的 `HitlApprovalCard`、`dashboard-kpi/view.rs` 的 `StatCard`/`AlarmBanner`/`PipelineGraph`） | 与单款旗舰强耦合的私有传输/设备驱动 |
| **旗舰应用（`apps/`）** | 各自独立的 `domain/`、`client/`/`transport/`、组合界面视图、`hil/` Python 回归脚本与发布打包配置 | 绕过 `HitlLedger` 或复制第二套响应式图/布局引擎 |

> **回流准则**：若在两款旗舰实现过程中发现确实属于全生态共性的底层缺陷（如 `LogViewer` 高频追加抖动、或 `WaveformView` 抽样缺失），应先提交最小复现与 `ADR-017` 评估，再按单 crate 原子改动回流，**绝不在 `crates/forma-rust-dsl` 中直接新增业务专用 Widget**。
