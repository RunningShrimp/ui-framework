# FormaUI 微内核架构、引擎语言选型、核心渲染管线、扩展契约与人体工学 API 规范

> **SSOT 对账说明（ADR-018 / Wave R0–R4）**：本文为历史架构设计基线，现行分层拓扑、依赖边界与命名均以 [FORMAUI-ARCHITECTURE-MASTER.md](./FORMAUI-ARCHITECTURE-MASTER.md) 为准。  
> 多端壳层已收敛至统一 `crates/forma-platform`，设计语言体系收口为可组合 `Theme` + `ControlSkinSpec`（移除旧版 4 个遗留 trait）。  
> 工具面、MCP（单一 JSON-RPC 2.0 协议）与工程门禁统一由 `forma-ax` / `forma-cli` 承载。

> **基准日期**：2026 年 12 月 9 日  
> **上游关联文档**：
> - [2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)
> - [2026 五大平台设计语言深度调研与“语义原语 + DLP + OS 壳层桥接”四轴自适应架构规范](./platform-design-languages-and-adaptive-architecture.md)
> - **AI-Native 理论基线**：《AI 大模型与 Agent 时代：面向快速迭代与低/零人类介入的开发工具框架核心特征》（Agent = Model + Harness、ACI/AX、确定性棘轮门禁、多语言实证权衡、零幻觉协议与六大度量体系）
>
> **文档定位**：定义 **FormaUI** 的内核级技术架构蓝图。向下给出微内核边界、引擎/业务双层语言选型、`Signals → 保留树 → Taffy → Parley → wgpu/Vello` 全链路确定性帧管线与扩展契约；向上承接语义原语、四轴自适应引擎与八大人体工学不变量（`EI-01 ~ EI-08`），落地覆盖运行期/AI 自治期的鲁棒性边界以及**人类直觉（DX）× 智能体低熵（AX）双友好的人体工学 API**。

---

## 目录

1. [设计公理与架构出发点：为什么是“微内核 + Harness-Native”](#1-设计公理与架构出发点为什么是微内核--harness-native)
2. [FormaUI 微内核架构（Microkernel Architecture）](#2-formaui-微内核架构microkernel-architecture)
   - [2.1 微内核拓扑与六大可插拔子系统](#21-微内核拓扑与六大可插拔子系统)
   - [2.2 微内核核心职责清单（`forma-kernel`）](#22-微内核核心职责清单forma-kernel)
   - [2.3 Monorepo Crate 物理边界与强制依赖门禁](#23-monorepo-crate-物理边界与强制依赖门禁)
   - [2.4 与六层蓝图及四轴自适应规范的纵向对齐](#24-与六层蓝图及四轴自适应规范的纵向对齐)
3. [引擎实现语言与业务开发语言深度选型](#3-引擎实现语言与业务开发语言深度选型)
   - [3.1 引擎内核语言选型：Rust（Flat Rust for Agents 约束）](#31-引擎内核语言选型rustflat-rust-for-agents-约束)
   - [3.2 业务开发语言选型：直面 AI 实证证据，走向“同构双前端”](#32-业务开发语言选型直面-ai-实证证据走向同构双前端)
   - [3.3 Forma-TS（无 WebView 原生绑定）vs Forma-Rust 选型决策表](#33-forma-ts无-webview-原生绑定vs-forma-rust-选型决策表)
4. [核心执行管线：Signals → 保留树 → Taffy → Parley → wgpu / Vello](#4-核心执行管线signals--保留树--taffy--parley--wgpu--vello)
   - [4.1 确定性八阶段帧循环（8-Phase Frame Loop）与 120Hz 预算分配](#41-确定性八阶段帧循环8-phase-frame-loop与-120hz-预算分配)
   - [4.2 细粒度 Signals DAG：Glitch-Free 拓扑求值与作用域清理](#42-细粒度-signals-dagglitch-free-拓扑求值与作用域清理)
   - [4.3 保留节点树：SoA 分表、稳定 `NodeId` 与位掩码脏传播](#43-保留节点树soa-分表稳定-nodeid-与位掩码脏传播)
   - [4.4 Taffy ↔ Parley 协同布局与文本管线（攻克 80% 测量瓶颈）](#44-taffy--parley-协同布局与文本管线攻克-80-测量瓶颈)
   - [4.5 wgpu + Vello（Sparse Strips）零卡顿渲染与一等公民 Headless 后端](#45-wgpu--vellosparse-strips零卡顿渲染与一等公民-headless-后端)
5. [扩展契约体系（Extension Contracts & Boundary Governance）](#5-扩展契约体系extension-contracts--boundary-governance)
   - [5.1 统一扩展清单（`forma-extension.toml`）与包级 AI 技能绑定](#51-统一扩展清单forma-extensiontoml与包级-ai-技能绑定)
   - [5.2 六大标准扩展点 Trait / ABI 契约定义](#52-六大标准扩展点-trait--abi-契约定义)
   - [5.3 版本演进、SemVer/ABI 稳定边界与自动迁移（Editions + `forma fix`）](#53-版本演进semverabi-稳定边界与自动迁移editions--forma-fix)
6. [鲁棒性边界、故障遏制与 Harness-Native 治理体系](#6-鲁棒性边界故障遏制与-harness-native-治理体系)
   - [6.1 运行期状态与计算故障遏制（隔离、熔断与有界资源）](#61-运行期状态与计算故障遏制隔离熔断与有界资源)
   - [6.2 渲染硬件与多端四级降级阶梯](#62-渲染硬件与多端四级降级阶梯)
   - [6.3 AI 自治与人机协同安全边界（Token 预算、反注入与 HITL 审批盾）](#63-ai-自治与人机协同安全边界token-预算反注入与-hitl-审批盾)
   - [6.4 棘轮机制三层验证闭环与六大工程度量指标](#64-棘轮机制三层验证闭环与六大工程度量指标)
7. [人体工学 API 设计：人类直觉（DX）× 智能体低熵（AX）双友好规范](#7-人体工学-api-设计人类直觉dx-智能体低熵ax双友好规范)
   - [7.1 API 设计七大黄金法则](#71-api-设计七大黄金法则)
   - [7.2 同构双前端完整业务示例（Forma-TS 与 Forma-Rust 1:1 映射）](#72-同构双前端完整业务示例forma-ts-与-forma-rust-11-映射)
   - [7.3 同源紧凑 MCP 快照（`@eN`）与“错误即 Prompt”结构化诊断协议](#73-同源紧凑-mcp-快照en与错误即-prompt结构化诊断协议)
   - [7.4 无头优先 CLI（Headless CLI）与 3,000 字符级 `AGENTS.md` 契约](#74-无头优先-cliheadless-cli与-3000-字符级-agentsmd-契约)
8. [关键架构决策记录（ADR）、量化验收红线与演进路线图](#8-关键架构决策记录adr量化验收红线与演进路线图)
9. [参考资料与溯源索引](#9-参考资料与溯源索引)

---

## 1. 设计公理与架构出发点：为什么是“微内核 + Harness-Native”

综合《[2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)》与 AI 时代开发框架实证研究（`Agent = Model + Harness`），FormaUI 必须同时破解两组高度耦合的工程矛盾：

1. **跨平台 UI 引擎的结构性矛盾**：
   - Electron 提供极致一致性与 Web 生态，却背负 `~106 MB` 安装包与多窗口 `409 MB` 内存；Tauri 把包体压至 `~1 MB`，却受困于 Windows WebView2 `~142 MB` 内存基线与 WebKit/Chromium 渲染割裂；Slint 做到 `< 300 KiB` 至数 MB 的极致资源效率，却因私有 `.slint` DSL 面临复杂组件生态不足与 LLM 语料稀疏问题。
   - 现有自绘框架或受困于 Skia 运行时着色器编译抖动（50–200ms 首帧尖峰），或因 Yoga 缺失 CSS Grid 导致布局表达受限，或将无障碍树（如 Linux AT-SPI2）与 AI 调试工具当作“事后外挂补丁”。
2. **AI 自治高频迭代的实证约束（Harness 规律）**：
   - **底座决定成本与故障模式**：SWE-agent 不微调模型、仅将 Shell 替换为面向 LLM 认知设计的 ACI，就使 SWE-bench Lite 解决率相对提升 **64%**；Terminal-Bench Pro 证明不同 Harness 下同一模型的 Token 成本差距最高可达 **40 倍**。
   - **概率衰减律倒逼确定性门禁**：在多步自治链路中，即便单步操作成功率高达 95%，连续 20 步无差错的联合概率也仅约 **36%**（$0.95^{20} \approx 0.358$）。因此，低人工介入不依赖模型单次零失误，而依赖框架把人类下游高昂的“验证税（Verification Tax）”前置为每一步可自动执行的确定性检查与自愈闭环。
   - **静态类型与构建系统的实证警示**：Evil Martians（2026-11）与 Multi-SWE-bench 实测表明，处理类型错误耗时占编码 Agent 总时间 **< 1%**，繁琐的静态类型体操与缓慢的跨语言构建反而使 Agent 慢 **1.4–2.6 倍**，且真实失败几乎全部源自**行为逻辑、契约破坏、布局/渲染异常与隐式状态副作用**。真正决定 AI 交付率的是：**零配置可复现构建、显式模块边界、秒级无头行为/视觉自检闭环，以及“错误文案本身就是高质量修复 Prompt”的诊断设计**。

由此确立 **FormaUI 五大设计公理**：

| 公理编号 | 核心公理 | 工程落地映射 |
| :--- | :--- | :--- |
| **A1** | **极薄确定性微内核** | `forma-kernel` 仅持有节点身份、Signals 图、保留树、帧调度器、事件/焦点总线与检查点事务日志；布局、文本、渲染、OS 壳层、设计语言与 MCP 全部以显式 Trait/ABI 契约插拔 |
| **A2** | **引擎性能与业务认知解耦** | 底层引擎铁定纯 Rust（零 GC、原生直连 Linebender 图形栈）；应用层提供**无 WebView 的同构双前端（Forma-TS + Forma-Rust）**，规避私有 DSL 语料冷启动与复杂类型体操 |
| **A3** | **零 JIT 卡顿、$O(\Delta\text{State})$ 增量管线** | `Signals → 保留树 → Taffy → Parley → wgpu/Vello Sparse Strips` 单向确定性管线，全部着色器编译期预校验，Headless 离屏渲染为一等公民 |
| **A4** | **契约即边界，错误即 Prompt** | 严格 Monorepo 模块依赖门禁、最小权限 Capability 沙箱、W3C DTCG + Package `SKILL.md` 防版本幻觉，所有编译/运行/不变量违例输出带精确 `NodeId` 与修复补丁的结构化 JSON |
| **A5** | **DX × AX 同构人体工学** | 单一正交语法（One Obvious Way）、30–80 行高内聚局部上下文、默认即正确（内置无障碍/四轴自适应/EI 守卫）、3 行声明式暴露 UI-as-API（含 HITL 安全护栏） |

---

## 2. FormaUI 微内核架构（Microkernel Architecture）

### 2.1 微内核拓扑与六大可插拔子系统

FormaUI 拒绝传统 GUI 框架“渲染器、样式表、平台窗口、业务控件互相渗透”的大单体形态，采用**星型微内核拓扑**：所有子系统仅与 `forma-kernel` 签订单向 Trait/IR 契约，子系统之间禁止越权直连，任何跨层协作均通过内核调度总线与确定性数据表流转。

```text
                       ┌───────────────────────────────────────────────┐
                       │   应用开发层（同构双前端，零私有模板 DSL）       │
                       │   [Forma-TS (QuickJS-NG/Wasm)] [Forma-Rust]   │
                       └───────────────────────┬───────────────────────┘
                                               │ 统一节点指令 IR / Signals 句柄
                                               ▼
┌──────────────────────────────┐  ┌────────────────────────────────────────────┐  ┌──────────────────────────────┐
│  子系统 S5：设计系统与原语层    │  │        FormaUI 微内核 (forma-kernel)       │  │  子系统 S6：AX-Native 协议层  │
│  forma-design                │◄─┤  < 15k LOC · 纯确定性 · 零 OS/GPU 强耦合     ├─►│  forma-ax                    │
│  · 24 语义原语 + 状态机        │  │  1. Entity & Stable NodeId (SlotMap/SoA)  │  │  · 应用内嵌 MCP Server        │
│  · 四轴自适应求解器            │  │  2. Glitch-Free Signals DAG + Owner 树    │  │  · 紧凑快照 (@e1) + Diff      │
│  · W3C DTCG 2025.10 + 5 DLP  │  │  3. Retained Tree & Dirty Bitset 调度器    │  │  · UI-as-API (WebMCP 范式)    │
│  · EI-01~08 规则引擎          │  │  4. Event / Focus / Gesture 仲裁总线       │  │  · GenUI (A2UI/AG-UI 沙箱)   │
└──────────────────────────────┘  │  5. Extension Registry & Capability 沙箱   │  │  · audit_ergonomics 体检仪    │
                                  │  6. Checkpoint / TransactionLog / 时钟控制  │  └──────────────────────────────┘
┌──────────────────────────────┐  └──────┬──────────────────┬──────────────────┘  ┌──────────────────────────────┐
│  子系统 S1：平台与无障碍壳层    │◄───────┘                  │                     │  子系统 S2：布局与文本引擎层  │
│  forma-shell                 │                           │                     │  forma-layout + forma-text   │
│  · winit 窗口与输入事件        │                           ▼                     │  · Taffy (Block/Flex/Grid)   │
│  · OsShellBridge (Glass/Mica │  ┌────────────────────────────────────────────┐  │  · Parley + HarfBuzz + BiDi  │
│    /Menu/Picker/IME/Portal)  │  │  子系统 S3/S4：图形渲染与无头后端层          │  │  · 两级文本缓存 + IME Caret  │
│  · AccessKit 增量无障碍桥接   │  │  forma-render                              │  └──────────────────────────────┘
└──────────────────────────────┘  │  · wgpu (Vulkan/Metal/DX12/WebGPU/GLES)    │
                                  │  · Vello Sparse Strips (vello_gpu/cpu)     │
                                  │  · Headless 离屏光栅化 + APCA 采样守卫       │
                                  └────────────────────────────────────────────┘
```

### 2.2 微内核核心职责清单（`forma-kernel`）

为保证内核代码极易被人类与 AI Agent 完整理解、单包秒级编译与无头确定性测试，`forma-kernel` 严格收敛在 **6 个核心模块、目标总量 < 15,000 LOC**，且默认 `no_std`-friendly 逻辑核心（仅依赖 `alloc` 与极简基础 crate，**零 `wgpu`、零 `winit`、零网络/文件系统 I/O**）：

1. **稳定身份与分表存储（`Identity & Arena Store`）**：
   - 使用代际索引 `NodeId(u32 index, u32 generation)`（64-bit Copy 句柄）标识树中每个保留节点，彻底根除悬垂指针与生命周期 `'a` 传染。
   - 节点数据按职责拆分为 SoA（Structure of Arrays）并行表：拓扑表（parent/first_child/next_sibling）、样式输入表、布局结果表、语义元数据表、绘制层边界表与脏标记位表。
2. **细粒度响应式内核（`Reactive Graph Kernel`）**：
   - 提供 `Signal<T>`、`Memo<T>`、`Effect`、`Resource<T>` 与词法作用域 `Owner`。
   - 所有状态读写均绑定至当前 `Owner`，节点销毁时自动级联清理全部依赖边与副作用。
3. **脏标记与帧阶段调度器（`Dirty Scheduler & Frame State Machine`）**：
   - 以 16-bit `DirtyFlags` 精准记录每个节点变更维度，维护单向 8 阶段帧状态机，并内置**状态重入守卫**（渲染期严禁修改 Signal，布局期严禁越界增删节点）。
4. **事件、焦点与手势仲裁总线（`Event, Focus & Gesture Bus`）**：
   - 实现 W3C `Capture → Target → Bubble` 事件流；内置全局焦点管理器（Roving Tabindex、Focus Trap、Focus Restoration 栈、`EI-04` 滚出避让）与多点手势竞争竞技场（Gesture Arena）。
5. **扩展注册表与能力沙箱（`Extension Registry & Capability Sandbox`）**：
   - 管理所有子系统与第三方插件的注册、版本兼容检查与 `CapabilityToken` 校验，内核仅通过 Trait 对象分发调用。
6. **确定性事务与时间控制（`Deterministic Harness & Checkpoints`）**：
   - 内置虚拟帧时钟（`VirtualClock`）、状态检查点快照（`CheckpointId`）与操作事务日志（`TransactionLog`），使撤销/重做（Undo/Redo）、AI 探索失败毫秒级回滚与 CI 无头确定性重放共用同一套底层机制。

### 2.3 Monorepo Crate 物理边界与强制依赖门禁

呼应 AI 友好仓库实践（“显式目录边界 + 机器规则卡死跨模块导入”），FormaUI 采用单一 Cargo + pnpm 协同 Monorepo，**按职责与稳定度垂直分包**，并通过 `cargo-deny` + 自定义 `forma-arch-lint` 在内环强制阻断任何跨层违规引用：

```text
forma-ui/
├── AGENTS.md                         # 严格 < 3,000 字符（~750 Tokens）仓库过程引导契约
├── llms.txt                          # 自动从源码与锁文件生成的机器可读顶层导航
├── crates/
│   ├── forma-kernel/                 # [L0] 极薄微内核（零平台/GPU 依赖，纯确定性）
│   ├── forma-layout/                 # [L3] Taffy 布局适配器 + HitSlop/ContentClamp 求解
│   ├── forma-text/                   # [L3] Parley + HarfBuzz + Fontique 异步字体与两级缓存
│   ├── forma-render/                 # [L2] wgpu + Vello Sparse Strips + vello_cpu Headless + APCA 守卫
│   ├── forma-shell/                  # [L1] winit + OsShellBridge + AccessKit 各端平台桥接
│   ├── forma-design/                 # [L5] 24 语义原语 + 四轴自适应 + DTCG 2025.10 + 5 DLP
│   ├── forma-ax/                     # [L6] 内嵌 MCP Server + @eN 快照 + A2UI/AG-UI + audit_ergonomics
│   ├── forma-runtime-ts/             # [Bridge] 无 WebView QuickJS-NG/Wasm 宿主运行时 + 零拷贝句柄桥
│   ├── forma-rust-dsl/               # [API] Forma-Rust 人体工学无生命周期 Builder/宏前端
│   └── forma-cli/                    # [CLI] 无头优先命令行（dev/inspect/audit/bench/fix/docs）
├── packages/
│   ├── @formaui/core/                # [API] Forma-TS 同构核心 API（由 Rust Schema 单源生成 .d.ts）
│   ├── @formaui/lint/                # [Gate] 基于 Oxlint 的静态语义/Token/EI 规则插件
│   └── dlp-packs/                    # 5 套内置 W3C DTCG 2025.10 DLP + 各包专属 SKILL.md
└── tests/
    ├── headless-matrix/              # 5 DLP × 3 宽度 × 2 输入 × 极端无障碍 CI 回归矩阵
    └── benchmarks/                   # 包体/内存/冷启动/P99 帧时自动化性能门禁
```

**强制有向无环依赖红线（由 CI 与保存期 Lint 自动拦截）**：
- `forma-kernel` **禁止依赖**任何同级 `forma-*` crate、任何 `wgpu`/`winit`/`windows`/`objc2` crate。
- `forma-layout`、`forma-text`、`forma-design` 仅允许依赖 `forma-kernel`，彼此之间**零直接耦合**。
- `forma-render` 仅依赖 `forma-kernel`（消费绘制原语 IR 与字体 Atlas 句柄），不感知具体业务原语或 OS 窗口装饰。
- `forma-ax` 仅通过 `forma-kernel` 暴露的只读视图接口与受限 `ActionDispatcher` 访问应用状态，严禁绕过 `Capability` 与 `HITL` 守卫直接修改内部表。

### 2.4 与六层蓝图及四轴自适应规范的纵向对齐

| 既有六层架构层级 | 对应 FormaUI Crate | 核心承载职责 | 关联上游规范章节 |
| :--- | :--- | :--- | :--- |
| **L0 微内核底座** | `forma-kernel` | `NodeId`、Signals DAG、保留树、8 阶段调度、焦点/手势总线、Checkpoints | 本文第 2、4 节 |
| **L1 平台抽象与无障碍层** | `forma-shell` | `OsShellBridge`、窗口/原生菜单/Picker/IME/Portal、AccessKit 增量同步、系统偏好流 | [自适应规范 §3.4 / §6.1](./platform-design-languages-and-adaptive-architecture.md#L239-L253) |
| **L2 图形渲染与无头后端层** | `forma-render` | `wgpu`、Vello Sparse Strips、`vello_cpu` Headless、预编译降级 Shader、APCA 亮度采样 | 本文 §4.5、[自适应规范 §5.2](./platform-design-languages-and-adaptive-architecture.md#L348-L353) |
| **L3 布局与排版引擎层** | `forma-layout` + `forma-text` | Taffy（Block/Flex/Grid）、HitSlop Voronoi、ContentClamp、Parley/HarfBuzz 两级缓存 | 本文 §4.4 |
| **L4 响应式与保留树层** | `forma-kernel` | Glitch-Free Signals、`AdaptiveEnvironment` 根级信号、SoA 保留树、`RepaintBoundary` | 本文 §4.2–§4.3 |
| **L5 组件与设计系统层** | `forma-design` + `dlp-packs` | 24 语义原语、四轴仲裁器、W3C DTCG 2025.10 解析、5 套官方 DLP、Brand Overlay | [自适应规范 §3–§5](./platform-design-languages-and-adaptive-architecture.md#L147-L357) |
| **L6 AI-Native / AX 协议层** | `forma-ax` + `forma-cli` | 应用内嵌 MCP、`@eN` 紧凑快照、UI-as-API 动作注册、A2UI/AG-UI GenUI、`audit_ergonomics` | 本文 §5.2、§6.3、§7.3 |

---

## 3. 引擎实现语言与业务开发语言深度选型

调研报告第 7 节警示了“多语言胶水膨胀”的痛点，而 AI 开发框架实证报告（Evil Martians 2026-11、Multi-SWE-bench、Yusuke Endoh 600 次构建实验）同样给出了不容忽视的硬数据：**没有任何单一语言能在“零 GC GPU 引擎性能”与“LLM 零样本高频业务迭代速度”两极同时做到无短板**。FormaUI 因此在**引擎内核层**与**业务开发层**做出清晰且基于实证的选型决策。

### 3.1 引擎内核语言选型：Rust（Flat Rust for Agents 约束）

#### 四大候选引擎语言横向评估

| 评估维度 | **Rust（Edition 2024, MSRV 1.96+）** | C++20 / C++23 | Go 1.26+ | Zig 0.14+ |
| :--- | :--- | :--- | :--- | :--- |
| **核心渲染/布局生态匹配度** | **10/10（零胶水）**：Taffy、Parley、wgpu、Vello、AccessKit、winit 全部为纯 Rust 一等公民 | 6/10：需封装 Skia/Yoga/HarfBuzz，多仓 CMake 构建沉重 | 4/10：缺乏成熟纯 Go 排版/Grid/无障碍生态，跨 CGo 损耗大 | 4/10：图形与复杂文本/无障碍生态尚处早期 |
| **体积、内存与 120Hz 确定性** | **9.8/10**：无 GC 停顿，桌面单文件易达 `< 8 MB`，内存 `< 25 MB` | 9.5/10：性能顶尖，但内存安全与 UB 防护成本极高 | 7.2/10：并发 GC 在高频 120Hz 动画/大纹理下仍需额外调优 | 9.5/10：零运行时，控制力极强 |
| **WebAssembly / 移动端编译** | **9.5/10**：`wasm32-unknown-unknown` 与 Android/iOS 交叉工具链成熟 | 7.5/10：Emscripten 体积偏大、配置复杂 | 6.5/10：标准 Go Wasm 包体偏大（TinyGo 特性受限） | 8.0/10：交叉编译优雅，但移动生态整合薄弱 |
| **AI 维护内核的工程摩擦** | **中等偏高（需约束治理）**：复杂生命周期与全量链接耗时拉低 Agent 效率 | **极高**：UB、头文件宏与 CMake 使 Multi-SWE-bench 表现偏低 | **低**：语法极简编译极快，AI 单次通过率高 | **中高**：LLM 训练语料少且语言本身仍在演进 |

**内核层结论：铁定采用 Rust**。选 Rust 并非盲从语言热度，而是因为 FormaUI 的核心底座（`Taffy + Parley + wgpu + Vello + AccessKit + winit`）本身就是纯 Rust 原生同构生态，任何其他内核语言都会被迫引入繁重的 FFI 边界、双内存管理或重复造轮子。

#### 针对 AI 维护 Rust 内核的专项减摩约束（“Flat Rust for Agents” 规范）

正视 Multi-SWE-bench 中 Rust 跨文件补丁难度与长编译耗时的实证教训，`forma-kernel` 及底层子系统强制执行五条编码纪律，确保 AI Agent 也能高效维护内核：

1. **Arena 句柄取代生命周期标注**：节点、字体、纹理、信号全部使用 `Copy` 句柄（`NodeId`、`SignalId`、`LayerId`），内核公共 API **禁止裸露生命周期参数 `<'a>`** 与自引用结构。
2. **禁止高阶 Trait 体操**：限制泛型参数嵌套不超过 2 层，子系统边界优先使用对象安全 Trait（`dyn RenderBackend` / `dyn OsShellBridge`）而非庞大关联类型组合，显著缩短编译期单态化耗时与报错堆栈长度。
3. **细粒度 Crate 切分 + 快速内环构建**：启用 `mold`/`lld` 链接器、`sccache` 与 `cargo-nextest`，单个子 crate 修改后的增量校验与无头单测严格控制在 **`< 3 秒`** 内。
4. **全面禁止无注释 `unsafe`**：仅允许在 `forma-shell` OS FFI 边界与明确封装的 RingBuffer 中出现，且每一块 `unsafe` 必须附带 `// SAFETY:` 不变量证明并通过 Miri 校验。
5. **自动生成机器可读符号地图**：每次构建同步产出精简 `rustdoc` Markdown / `llms.txt` 符号索引，避免 Agent 靠全仓 grep 猜测内部 Trait 签名。

### 3.2 业务开发语言选型：直面 AI 实证证据，走向“同构双前端”

业务开发层面临一个极具深度的权衡：
- 如果强迫所有业务开发者和编码 Agent **只用 Rust 写业务界面**，尽管能做到单语言零桥接，但会直接撞上三大现实天花板：① UI 业务高频调样式/改交互时，Rust 编译链接周期远不如秒级脚本热重载；② 实证数据（Evil Martians、Yusuke Endoh）表明 Rust 在高频业务迭代中比动态/轻静态脚本慢 **1.4–2.6 倍**；③ 全球前端/全栈工程师与大模型预训练语料中，**TypeScript 的语料密度稳居第一**（调研报告中 RN/Electron 代码生成适配性达 **9.7–9.8 分**，Slint 仅 7.4 分）。
- 反过来，如果沿用 **WebView（Electron/Tauri）**，就会重新掉进 `100 MB+` 体积、`140–400 MB` 内存与异构 WebView 碎片化的泥潭；如果发明**私有模板 DSL（如 `.slint` / `.qml` / XAML）**，又会背上 LLM 语料冷启动与整套 IDE/LSP 工具链维护的黑洞。

**FormaUI 的架构破局点：抛弃 WebView、拒绝私有 DSL，构建“单一内核 IR + 无 WebView 同构双前端”**：

```text
   ┌──────────────────────────────────────────┐    ┌──────────────────────────────────────────┐
   │  主力快速迭代前端：Forma-TS（推荐默认）     │    │  原生极致单文件前端：Forma-Rust            │
   │  · 标准 TypeScript（扁平严格子集，禁体操）  │    │  · 纯 Rust 函数式声明（零生命周期裸露）     │
   │  · 内嵌轻量无 DOM 引擎 (QuickJS-NG / Wasm) │    │  · 零脚本引擎、零运行时桥接开销           │
   │  · < 80 ms 状态保留热重载 + Oxlint/Vitest  │    │  · 单文件 < 6 MB、空闲内存 < 15 MB         │
   │  · 享受全网第一 TS LLM 语料与生态工具链     │    │  · 适合系统工具/重计算/嵌入式极限资源场景   │
   └────────────────────┬─────────────────────┘    └────────────────────┬─────────────────────┘
                        │  零拷贝共享命令缓冲 / JSI-like HostHandle       │  零成本静态内联调用
                        │  （.d.ts 与校验 Schema 由 Rust 内核单源生成）    │
                        └───────────────────────┬───────────────────────┘
                                                ▼
                     ┌────────────────────────────────────────────────────┐
                     │  FormaUI 统一微内核 IR（语义原语 / Signals / NodeId） │
                     │  Taffy → Parley → wgpu/Vello → AccessKit → MCP     │
                     └────────────────────────────────────────────────────┘
```

#### 为什么 Forma-TS 绝不是“又一个 Electron/Tauri”？
1. **彻底没有浏览器内核**：不嵌入 Chromium，也不依赖系统 WebView2/WKWebView/WebKitGTK；TS 层仅执行轻量声明式业务逻辑与 Signals 绑定，内嵌的 **QuickJS-NG（~600 KB 静态体积）** 或 **Wasm Component 运行时**把整包增量控制在 `< 1.2 MB`，桌面发布依然稳稳低于 **`8 MB`**、空闲内存 **`< 25 MB`**。
2. **彻底没有跨语言胶水失步**：TS 侧所有组件 Prop、Design Token 键名与 Agent Action Schema **100% 由 `forma-design` 的 Rust 权威定义在构建期单源生成**（类似 `specta` 但原生内置），且采用**扁平无嵌套泛型签名**（规避 Evil Martians 指出的“类型系统过度复杂拖慢 Agent”陷阱）。
3. **1:1 语义同构**：`Forma-TS` 与 `Forma-Rust` 使用完全一致的语义原语名、属性名、Signals 命名与四轴环境变量，Agent 或人类开发者可在两种前端之间近乎零学习成本切换，甚至在同一应用中把 95% 高频迭代界面写在 `Forma-TS`，将 5% 高吞吐数据面板/自定义绘制插件写在 `Forma-Rust`。

### 3.3 Forma-TS（无 WebView 原生绑定）vs Forma-Rust 选型决策表

| 维度 | **Forma-TS（默认推荐：AI 协同与高频业务迭代）** | **Forma-Rust（系统级、重计算与极限资源场景）** |
| :--- | :--- | :--- |
| **适用产品类型** | AI 工作台、SaaS 桌面客户端、跨平台消费级应用、多团队快速迭代产品 | 系统监控/托盘工具、音视频/CAD/IDE 核心引擎、无脚本安全敏感软件、嵌入式 Linux |
| **桌面单文件体积** | **5–8 MB**（Rust 内核 + Vello + QuickJS-NG） | **3–6 MB**（纯 Rust 静态二进制） |
| **单窗口空闲内存** | **18–25 MB** | **12–18 MB** |
| **状态保留热重载耗时** | **< 80 ms**（模块级热替换 + 保留 `NodeId`/Signal 状态） | **0.8–2.5 s**（通过 `forma-dev` 局部动态库热载或快照重载） |
| **内环静态检查速度** | **< 150 ms**（`oxlint` + `@formaui/lint` + `vitest`） | **1–3 s**（`cargo check` + `forma-arch-lint` + `cargo-nextest`） |
| **AI 首次通过率（Pass@1）** | **最高**（吃透全球最大 TS 语料库 + 扁平零体操类型） | **高**（Flat Rust 约束显著降低借用检查错误，但仍略低于 TS） |
| **跨平台 Wasm 产物** | 可直接复用浏览器原生 JS 引擎（免打包 QuickJS，体积极小） | 编译为纯 Rust Wasm 模块（极致吞吐） |

---

## 4. 核心执行管线：Signals → 保留树 → Taffy → Parley → wgpu / Vello

### 4.1 确定性八阶段帧循环（8-Phase Frame Loop）与 120Hz 预算分配

为稳定达成 **120 FPS（每帧严格总预算 `8.33 ms`）** 且保证 AI 无头仿真时行为 100% 确定可重放，FormaUI 的每一帧必须严格按单向拓扑顺序流经 **8 个不可逆阶段**（禁止逆向跨阶段突变）：

```text
[P0 输入与环境摄入] ──► [P1 Signals 拓扑冲刷] ──► [P2 树协调与四轴求解] ──► [P3 Taffy↔Parley 协同布局]
      0.3 ms                  0.6 ms                    0.5 ms                      1.8 ms (含缓存命中)
                                                                                           │
[P7 语义同步与遥测] ◄── [P6 GPU提交/无头光栅] ◄── [P5 增量 Scene 录制]  ◄── [P4 人体工学几何守卫]
      0.4 ms                  2.4 ms                    1.2 ms                      0.3 ms
                                    ▲ 总 CPU+GPU 关键路径目标 ≤ 7.5 ms（留 0.8 ms 安全余量）
```

| 阶段 | 名称 | 核心输入与输出 | 严格不变量（违规即熔断/报错） |
| :--- | :--- | :--- | :--- |
| **P0** | `Input & Env Ingestion` | 合并 `winit` 输入、OS 偏好流（四轴信号）、IME、MCP 注入指令 → 有序事件帧队列 | 同一帧内系统环境快照冻结（Frozen Snapshot），避免半帧状态撕裂 |
| **P1** | `Reactive Flush` | 拓扑批量执行脏 `Memo`/`Effect` → 更新节点属性并置位 `DirtyFlags` | **Glitch-Free**（菱形依赖仅算 1 次）；单帧重入深度 `≤ 64` |
| **P2** | `Tree & Adaptive Resolve` | 应用局部节点增删；运行四轴冲突仲裁（P0–P4）与 DLP Token/材质解析 | 所有新建交互节点必须在此时通过 `Role` + 非空 `AccessibleName` 校验 |
| **P3** | `Layout & Text Co-Pass` | 仅沿 `DIRTY_LAYOUT \| DIRTY_TEXT` 子树驱动 Taffy 布局与 Parley 排版 | 单帧多轮容器查询重排上限 `≤ 4` 轮；严禁在布局期回写业务 Signal |
| **P4** | `Ergonomic Geometry Guard` | 求解 `EI-01` HitSlop/Voronoi 热区、`EI-06` 同心圆角与 SafeArea 避让、`EI-04` 焦点滚动偏移 | 所有交互节点最终命中框满足当前输入模态物理下限 |
| **P5** | `Incremental Paint & Scene` | 仅重录标有 `DIRTY_PAINT` 的 `RepaintBoundary` Vello `Scene` Fragment，拼装合成图 | 未脏层直接零拷贝复用上一帧 `Scene` 片段或离屏缓存纹理 |
| **P6** | `GPU Submit / Headless` | 提交至 `wgpu` + `Vello Sparse Strips`（含 `EI-02` Mipmap 对比度采样）；或 `vello_cpu` 离屏光栅 | 零运行时着色器编译；失焦/省电自动降级系统合成器材质 |
| **P7** | `Semantic Sync & Telemetry` | 仅当 `DIRTY_SEMANTICS` 置位时生成增量 `AccessKit::TreeUpdate` 与 MCP `@eN` Diff；记录帧耗时直方图 | 不阻塞下一帧 VSync；遥测指标可供 `forma-ax` 性能剖析工具查询 |

### 4.2 细粒度 Signals DAG：Glitch-Free 拓扑求值与作用域清理

摒弃 Virtual DOM 随组件树规模 $O(N)$ 膨胀的 Diff 成本，FormaUI 微内核实现类似 Alien-Signals / Reactively 的 **Push-Pull 混合三态依赖图**，使状态更新复杂度严格收敛为 **$O(\Delta\text{State})$**：

- **三态传播模型**：
  1. **Push 标记阶段（零计算）**：当源 `Signal<T>` 写入新值（经 `PartialEq` 判定确实变化）时，沿下游依赖边标记直接订阅者为 `Dirty`，间接派生节点为 `Check`，耗时微秒级且不做任何求值。
  2. **Pull 惰性求值阶段（按需验证）**：仅当帧循环进入 **P1** 或消费者实际读取时，对 `Check` 节点回溯上游版本号；若上游计算值未变，直接剪枝跳过整棵下游子树。
  3. **Glitch-Free 保障**：菱形依赖 `A → {B, C} → D` 在 P1 批量冲刷中保证 `D` 仅在 `B` 与 `C` 都稳定后求值一次，杜绝“中间半更新态闪烁”或误触发副作用。
- **确定性生命周期（`Owner` 树）**：
  - 每个保留节点在创建时隐式对应一个 `OwnerId`，其内部创建的 `Signal`、`Memo`、`Effect` 与事件监听器均注册在该 `Owner` 下。
  - 当条件分支切换或列表项移出视口时，内核调用 `dispose_owner(id)` **一次性递归断开所有入边与出边**，从架构根源消灭响应式订阅泄漏。
- **事务批处理与防死循环熔断**：
  - 提供显式 `batch(|| { ... })` 合并多次写操作为单次 Push；
  - 若 `Effect` 链形成闭环写入导致 P1 重入次数超过 `MAX_REACTIVE_DEPTH = 64`，内核立即中止当前轮次并抛出带完整依赖环节点链的 `FormaError::ReactiveCycleDetected`。

### 4.3 保留节点树：SoA 分表、稳定 `NodeId` 与位掩码脏传播

```rust
/// 64-bit 代际稳定节点句柄：渲染树、AccessKit 与 MCP @eN 的唯一真相源（SSOT）
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct NodeId {
    pub index: u32,
    pub generation: u32,
}

bitflags::bitflags! {
    /// 节点级增量脏标记位掩码（驱动 P2–P7 精准剪枝）
    #[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
    pub struct DirtyFlags: u16 {
        const STYLE           = 1 << 0; // 需重算四轴样式与 DLP Token
        const LAYOUT          = 1 << 1; // 需重跑 Taffy 布局
        const TEXT            = 1 << 2; // 文本内容/字号/缩放变化，需重跑 Parley
        const PAINT           = 1 << 3; // 需重录 Vello Scene Fragment
        const TRANSFORM_ONLY  = 1 << 4; // 仅位移/缩放/透明度变化（跳过重排与重录，纯 GPU 矩阵合成）
        const SEMANTICS       = 1 << 5; // 需推送 AccessKit TreeUpdate 与 MCP 快照 Diff
        const SUBTREE_DIRTY   = 1 << 6; // 子树存在脏节点，自顶向下遍历剪枝标记
    }
}
```

- **SoA 并行分表存储**：在 `forma-kernel` 中，拓扑（`Parent/Children`）、布局几何（`ComputedRect`）、渲染层（`LayerRecord`）与语义属性（`SemanticsRecord`）分别存储在紧密排列的 `SlotMap` 连续数组中。布局遍历与热区命中测试仅触碰热数据缓存行，不污染冷元数据。
- **`TRANSFORM_ONLY` 零重排快路径**：滚动偏移、弹簧位移动画与按压缩放直接走 `TRANSFORM_ONLY` 标记，**完全跳过 P3 布局与 P5 路径重录**，仅在合成阶段更新层变换矩阵，轻松稳住 120 FPS。
- **自动与显式 `RepaintBoundary`**：滚动视口（`CollectionView`）、浮层（`AnchoredOverlay`）、高频动效控件（进度条、加载指示器）默认创建独立绘制边界，局部重绘绝不牵连整窗 Scene。

### 4.4 Taffy ↔ Parley 协同布局与文本管线（攻克 80% 测量瓶颈）

根据前序调研报告第 2.4 节的实证结论：**文本测量在复杂界面中可占总布局耗时的 ~80%**。FormaUI 将 `Taffy`（支持完整 Block + Flexbox + CSS Grid）与 `Parley + HarfBuzz + Fontique` 深度协同而非简单黑盒拼接：

1. **零中间树拷贝接入 Taffy**：
   - `forma-layout` 直接为内核保留树实现 Taffy 的 `TraversePartialTree` / `LayoutFlexboxContainer` / `LayoutGridContainer` Trait，布局结果原地写回 `LayoutCacheTable`，消灭中间布局镜像树的内存分配。
2. **两级确定性文本缓存（`forma-text`）**：
   - **L1 `ShapeCache`（HarfBuzz 塑形缓存）**：以 `(TextHash, FontStackHash, FontSizeQ16, Weight, Script, TextScaleQ16)` 为键缓存 `Parley` 塑形后的字形串与断行机会点（Break Opportunities），LRU 上限可配置（默认 4,096 条）。窗口拖动改宽时 **100% 跳过 HarfBuzz 塑形**，仅以微秒级复杂度重跑折行算法。
   - **L2 `LineBreakCache`（定宽折行缓存）**：缓存最近 2 组 `(available_width, min_content, max_content)` 的测量结果，直接化解 Flexbox/Grid 布局中常见的多轮 Intrinsic Size 探测（Taffy 先探 `MinContent/MaxContent` 再算最终宽度的重复回调）。
3. **后台异步字体索引预热（借鉴 Slint 1.19）**：
   - 启动瞬间优先加载系统主 UI 字体（如 SF Pro / Segoe UI Variable / Roboto / Noto Sans）确保 `< 150 ms` 冷启动，完整系统字体回退表（Emoji、罕见 CJK 扩展区）在后台线程经 `fontique` 异步扫描就绪后触发增量 `DirtyFlags::TEXT` 刷新。
4. **完整 BiDi、Cluster 与原生 IME 闭环**：
   - `Parley` 保留精确的 UTF-8 字节偏移 ↔ Unicode Grapheme Cluster ↔ 字形几何矩形映射；富文本光标、选区高亮与拖拽选中原生支持混合 LTR/RTL（阿拉伯语/希伯来语 + CJK/Latin），每帧焦点文本域的精确 `CaretRect` 实时上报 `OsShellBridge::update_ime_caret_rect` 对齐系统输入法候选窗。
5. **内建人体工学布局扩展**：
   - `ContentClamp` 作为一等布局约束原语直接内置于 Taffy 节点参数（自动按当前字号与语言将正文行宽钳制在 `45–75 ch` / CJK `25–40 字`，守护 `EI-03`）。

### 4.5 wgpu + Vello（Sparse Strips）零卡顿渲染与一等公民 Headless 后端

```text
  [保留树 RepaintBoundary 脏层]
              │
              ▼  P5: 仅重录脏节点路径/圆角/文字 Glyph Run
  [Vello Scene Fragments (可复用片段树)]
              │
              ├───► [路径 A: GPU 渲染 (默认桌面/移动/WebGPU)]
              │      · wgpu 统一后端 (Metal / Vulkan / DX12 / WebGPU / GLES)
              │      · Vello Sparse Strips (vello_gpu): CPU 轻量条带预处理 + GPU 并行光栅化
              │      · 全部 WGSL 编译期 naga 预校验 + PipelineCache 二进制缓存（零首帧 JIT 卡顿）
              │      · OS Backdrop 打孔协同 (macOS Liquid Glass / Win11 SystemBackdropElement)
              │      · Mipmap L4 (<0.1ms) 背景亮度方差采样 → 触发 EI-02 Adaptive Scrim 保护
              │
              └───► [路径 B: Headless / 软光栅降级 (CI 沙箱 / 无 GPU 容器 / 老旧硬件)]
                     · Vello Sparse Strips CPU 后端 (vello_cpu, SIMD 多线程)
                     · 零显示器依赖 (无需 X11 / Wayland / WindowServer)
                     · 输出标准 RGBA8 缓冲 → PNG 截屏 / 黄金图 Diff / APCA 像素对比度自动审计
```

**关键工程设计要点**：
- **借鉴 Impeller 的“零着色器编译抖动”铁律**：Vello 的 Sparse Strips 架构天然仅需极少数固定通用管线（非 Skia 式按滤镜/混合模式组合爆炸式动态拼装着色器）。FormaUI 在构建期通过 `naga` 完成全量 WGSL 静态编译校验，首次启动加载持久化 `wgpu::PipelineCache`，彻底杜绝运行期首帧 50–200ms 编译卡顿。
- **跨硬件兼容性兜底**：传统纯 Compute Shader 方案（早期全 GPU Vello）在老旧集成显卡、WebGL/GLES 与部分低端 Android GPU 上易受 Workgroup 限制；采用 **Vello Sparse Strips（`vello_gpu` / `vello_cpu` 双栈同源）**，既获得现代 GPU 的 120 FPS 吞吐，又能无痛兼容中低端硬件与无 GPU Docker 容器。
- **一等公民 Headless 离屏渲染**：`forma-render` 将 `HeadlessBackend` 置于与 `WgpuSurfaceBackend` 完全同等的地位，确保 AI Agent 在无显示器沙箱里看到的画面与真实桌面一致。GPU/CPU 像素一致性（SSIM ≥ 0.995）属有 GPU 宿主的夜间/人工验证通道，**不进 PR 回归门禁**——PR 门禁只验 `cargo check -p forma-render --features gpu` 编译线（ADR-011 §4）。〔2026-12-13 评审 M-7 勘误：原文「每次 PR 验证像素一致性」与 ADR-011 冲突，以 ADR-011 为准。〕

---

## 5. 扩展契约体系（Extension Contracts & Boundary Governance）

在 AI 高频参与开发与集成的时代，扩展机制不能只是一堆松散的回调钩子，而必须是**机器可读、权限显式、版本可验证、零文档幻觉的强契约边界**。

### 5.1 统一扩展清单（`forma-extension.toml`）与包级 AI 技能绑定

借鉴 Flutter **Package Skills**、Tauri **最小权限 Capabilities** 与 `llms.txt` 规范，FormaUI 规定任何官方或第三方扩展包（组件库、DLP 皮肤、数据服务插件、自定义画布）必须附带标准声明清单 `forma-extension.toml`，否则拒绝被构建系统与扩展注册表装载：

```toml
[extension]
id = "com.example.datagrid"
version = "1.4.0"
edition = "2026"
kernel_abi = "^0.4"                # 严格 SemVer + 内核 ABI 兼容区间
kind = ["component", "agent_tool"] # component | dlp | render_backend | shell_bridge | service | agent_tool

[capabilities]
# 最小权限原则：默认全部拒绝，未声明即在注册期或沙箱期拦截
clipboard = "read_only"            # none | read_only | read_write
filesystem = []                    # 如 ["$APP_DATA/exports/*"]
network = []                       # 显式域名白名单
gpu_texture_interop = false        # 是否申请共享 wgpu::Texture 零拷贝嵌入

[ergonomics]
# 扩展必须声明满足哪些不变量，CI 自动挂载对应无头检查套件
guarantees = ["EI-01", "EI-02", "EI-03", "EI-04", "EI-08"]
supports_headless = true

[ai]
# 零幻觉核心：随包分发的机器可读技能与精简 API 摘要，由 `forma docs --llms-txt` 自动汇总
skill_md = "skills/SKILL.md"       # 严格 ≤ 4,000 字符，含正反例与常见陷阱
llms_api = "docs/llms-api.md"      # 精确绑定当前包版本的扁平签名文档
json_schemas = "schemas/"          # Agent Tool 输入/输出 JSON Schema 目录
```

### 5.2 六大标准扩展点 Trait / ABI 契约定义

以下 Rust Trait 构成 FormaUI 微内核的六大稳定扩展边界（跨进程或 Forma-TS 扩展通过同构 WIT / JSON-RPC Schema 映射）：

```rust
/// 1. 渲染后端契约（支持替换 GPU / CPU Headless / 自定义嵌入式光栅器）
pub trait RenderBackend: Send + Sync {
    fn backend_kind(&self) -> BackendKind; // WgpuGpu | VelloCpuHeadless | Custom
    fn capabilities(&self) -> RenderCapabilities;
    fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, RenderError>;
    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, RenderError>;
    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats>; // 支撑 EI-02 玻璃护栏
}

/// 2. 平台壳层桥接契约（与自适应架构规范 §6.1 完全同源）
pub trait OsShellBridge: Send + Sync {
    fn sync_window_chrome(&self, spec: &WindowChromeSpec);
    fn attach_compositor_backdrop(&self, region: Rect, radius: f32, material: NativeBackdrop) -> bool;
    fn sync_global_menu_bar(&self, commands: &CommandTree);
    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture; // 内置焦点恢复
    fn update_ime_caret_rect(&self, rect: Rect);
    fn push_accesskit_update(&self, update: AccessKitTreeUpdate);
    fn subscribe_environment_signals(&self, sink: EnvSignalSink);
}

/// 3. 自定义视觉/画布扩展契约（视频/3D/示波器等零拷贝 wgpu 嵌入，但强制无障碍同源）
pub trait CustomElement: Send + Sync {
    fn measure(&self, known: Size<Option<f32>>, available: Size<AvailableSpace>) -> Size<f32>;
    fn paint(&self, ctx: &mut PaintContext); // 可录制 Vello 矢量或挂载共享 wgpu::TextureView
    /// 强制实现：杜绝“黑盒画布”造成读屏器与 AI Agent 失明（守卫 EI-08）
    fn semantics(&self, builder: &mut SemanticsBuilder);
}

/// 4. 设计语言包契约（W3C DTCG 2025.10 + 五维热插拔）
pub trait DesignLanguagePack: Send + Sync {
    fn id(&self) -> &str;
    fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet;
    fn resolve_material(&self, role: SurfaceRole, env: &AdaptiveEnvironment) -> ResolvedMaterial;
    fn motion_table(&self, env: &AdaptiveEnvironment) -> MotionPhysicsTable;
    fn idioms(&self) -> PlatformIdioms;
}

/// 5. 受控能力服务插件契约（最小权限 ACL 校验）
pub trait ServicePlugin: Send + Sync {
    fn manifest(&self) -> &ExtensionManifest;
    fn on_register(&mut self, ctx: &mut PluginRegisterContext<'_>) -> Result<(), ExtensionError>;
    fn invoke(&self, cap: &CapabilityToken, op: &str, payload: Value) -> Result<Value, ExtensionError>;
}

/// 6. AI 工具与安全生成式 UI 契约（WebMCP UI-as-API + A2UI/AG-UI 沙箱）
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RiskTier {
    ReadOnly,           // 纯观测，允许 Agent 自主高频调用
    ReversibleMutation, // 可撤销变更，写入 TransactionLog 并支持 Checkpoint 回滚
    Destructive,        // 不可逆/外部副作用，强制触发内核级 HITL 人工审批盾
}

pub trait AgentToolProvider: Send + Sync {
    fn list_tools(&self) -> Vec<AgentToolSpec>; // 含 name, description, input_schema, risk_tier
    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>, // RiskTier::Destructive 缺失有效证明必返回 Err
    ) -> Result<AgentToolResult, AgentToolError>;
}
```

**运行期 GenUI 白名单契约（`GenUiCatalog`）**：
- AI Agent 通过 A2UI 1.0 / AG-UI 协议在运行期下发动态界面时，**严禁下发任意 JS/Rust 代码或原始着色器**；
- 仅允许从宿主显式注册的 `GenUiCatalog` 中实例化受控语义原语（如 `Surface`、`CollectionView`、`ActionTrigger`、`TextField`），且所有由 GenUI 生成的节点自动携带 `Provenance::AgentGenerated` 标记，强制接受全套 `EI-01 ~ EI-08` 护栏与 `RiskTier` 拦截。

### 5.3 版本演进、SemVer/ABI 稳定边界与自动迁移（Editions + `forma fix`）

借鉴 Slint 1.19 的 `Editions` 与 Flutter 的 `dart fix`，FormaUI 将平滑演进内建为框架基础设施，彻底根除“历史版本 API 混杂导致 AI 幻觉”：
1. **包级 Edition 声明**：`forma.toml` 声明 `edition = "2026"`，破坏性语义演进仅跨 Edition 生效，单主版本周期内 ABI 与语义契约严格向后兼容。
2. **废弃即附带 AST 迁移规则**：任何标为 `#[deprecated]` 的原语或属性，必须配套提供可执行的 `forma fix` 确定性 AST 重写规则与旧/新对照 `SKILL.md` 条目，AI Agent 或 CI 可一键完成零误差迁移。
3. **锁文件精确绑定文档**：运行 `forma docs --llms-txt` 时，CLI 依据当前项目 `Cargo.lock` / `pnpm-lock.yaml` 中的精确版本号提取所有已安装扩展的 `llms-api.md` 与 `SKILL.md` 生成 `.forma/llms-local.txt`，从根源消除模型因训练语料过时编造旧 API 的幻觉。

---

## 6. 鲁棒性边界、故障遏制与 Harness-Native 治理体系

> “Agent 成功得很快，失败得很慢。”——SWE-agent 实证表明，无边界的自治执行会快速演变为死循环、状态污染与预算耗尽；而缺乏可靠自检与恢复路径就盲目降低人工审查（“关灯工厂”教训），只会导致隐性缺陷持续累积。

FormaUI 在**运行期、硬件渲染期、AI 协同期、研发交付期**构建四道纵深防御边界。

### 6.1 运行期状态与计算故障遏制（隔离、熔断与有界资源）

| 故障类别 | 典型诱因（含 AI 常见失误） | FormaUI 鲁棒性边界与自愈机制 |
| :--- | :--- | :--- |
| **子树逻辑/脚本异常** | 空值解引用、格式化溢出、自定义绘制 panic | 强制支持 `ErrorBoundary` 边界节点：Rust 侧以 `catch_unwind`、TS 侧以沙箱异常捕获隔离单子树，降级展示可重试恢复态并向 MCP 上报结构化故障帧，**绝不崩溃整进程** |
| **响应式死循环（Doom Loop）** | `Effect` A 改写 Signal B，间接又触发 A | P1 阶段硬上限 `MAX_REACTIVE_DEPTH = 64`；越界即熔断本轮更新、回滚至帧前 `Checkpoint` 并输出完整依赖环路径 |
| **布局震荡（Layout Thrashing）** | 容器查询在断点临界值（如 `599px ↔ 600px`）来回跳变 | P3 阶段单次布局 pass 循环最大轮次 `MAX_LAYOUT_PASSES = 4`，并引入 `±4dp` 迟滞带（Hysteresis）防止窗口临界抖动；文本收口（P4 前置两遍测量失配）至多追加 `MAX_TEXT_SETTLE_ROUNDS = 1` 轮仅失效失配叶子及其祖先链（`invalidate_text_resettle_ancestors`，保留未受影响兄弟子树缓存）——单帧复合硬上限 `(1 + 1) × 4 = 8` 遍，由引擎帧内计数熔断（`LayoutThrash`；见 [`ADR-027`](../adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md)） |
| **长任务阻塞主线程** | 业务回调同步跑重计算或超大 JSON 解析 | Watchdog 监测单帧逻辑耗时 `> 8 ms` 自动记录火焰图告警；所有文件/网络/数据库 I/O 强制异步化，内核不暴露阻塞式主线程 I/O API |
| **内存与显存无界膨胀** | 大图列表无限缓存、超高分辨率离屏纹理泄漏 | 硬设资源预算上限：Glyph Atlas 默认 `≤ 16 MB` LRU、图像缓存池可配（默认 `≤ 64 MB`）、`CollectionView` 强制虚拟化回收；响应 OS 低内存警告一键清空非可见离屏缓存 |

### 6.2 渲染硬件与多端四级降级阶梯

```text
Level 0 (Full Native GPU)   : wgpu + Vello GPU + OS 合成器材质 (Liquid Glass / Mica / Acrylic) + 120Hz 物理弹簧
        │  [OS 不支持合成器材质 / 失焦 / 省电 / reduced_transparency]
        ▼
Level 1 (Vello GPU Fallback): wgpu + Vello GPU + 预编译轻量磨砂/纯色回退 + 完整 EI-02 APCA 护栏
        │  [GPU Device Lost 不可恢复 / 无 GPU 容器 / Headless CI / 极老旧显卡驱动]
        ▼
Level 2 (CPU Sparse Strips) : vello_cpu 多线程 SIMD 软光栅化（语义与布局 100% 一致，关闭重模糊）
        │  [OS Forced Colors / High Contrast 极限无障碍模式]
        ▼
Level 3 (High-Contrast Safe): 纯语义高对比实色 + 强制 2px 描边 + 零透明 + 零空间位移（绝对可读性底线）
```

同时，当发生 `wgpu::SurfaceError::Lost | OutOfMemory` 时，`forma-render` 自动重建设备、恢复预编译管线缓存并标记根节点 `DirtyFlags::PAINT`，业务层与用户无感知自愈。

### 6.3 AI 自治与人机协同安全边界（Token 预算、反注入与 HITL 审批盾）

结合《AI 友好型开发框架特征》与 `platform-design-languages-and-adaptive-architecture.md` 的 `EI-07`，`forma-ax` 强制执行四项硬安全边界：

1. **Token 预算感知与反强迫性探索熔断**：
   - 借鉴 SWE-agent 消融实证（无上限翻页/全量倾倒会诱发模型强迫性探索并耗尽上下文）与 Playwright MCP 基准（全量倾倒 ~114k tokens vs 按需紧凑裁剪 ~27k tokens）：
   - `forma-ax` 的语义树导出工具**默认禁止全量倾倒整棵渲染树**，强制开启紧凑模式（仅输出交互节点、语义标题与关键状态文本，节点 ID 压缩为短引用 `@e1 .. @eN`，单次默认上限 `150` 节点 / `≤ 2,500 Tokens`），超出上限时自动截断并在尾部附带**按子树 `NodeId` 钻取的精确查询提示**，后续轮次默认仅返回相对上次快照的 **增量 Diff**。
2. **数据与指令隔离（Anti-Prompt-Injection）**：
   - 任何来源于用户输入、网络响应或外部文档的文本节点自动标记为 `ContentTrust::Untrusted`。
   - 导出至 MCP 时，`Untrusted` 文本包裹在显式隔离边界字段（`untrusted_text`）中，且**绝对禁止动态文本内容注册或覆盖 `AgentToolProvider` 的 Schema 描述**，阻断界面文本诱导 Agent 越权调用工具的间接提示词注入。
3. **三档风险分级与不可绕过 HITL 审批盾**：
   - `RiskTier::ReadOnly`：允许 Agent 自主执行（受速率与 Token 预算约束）。
   - `RiskTier::ReversibleMutation`：执行前由 `forma-kernel` 自动创建 `CheckpointId` 并写入 `TransactionLog`，提供至少 5 秒可视化 Undo 横幅或一键回滚。
   - `RiskTier::Destructive`：MCP 发起调用时**内核直接挂起执行**，在顶层绘制受保护的 **HITL 审批盾（Approval Overlay）**——清晰展示目标操作、影响范围与参数摘要，且**审批盾自身的确认按钮在内核层屏蔽一切来自 `InputSource::Agent` / MCP 的合成点击事件**，仅接受人类真实硬件键鼠/触控确认后签发一次性 `HitlApprovalProof`。
4. **并发与自主度节律（Parallelize Last + 五步闭环）**：
   - 内置自动化调度严格遵循 **Constrain（约束）→ Inform（告知）→ Verify（验证）→ Correct（修正）→ Escalate（有界升级）**；同一任务连续自愈重试超过 `MAX_SELF_HEAL_RETRIES = 3` 次或触发同一类不变量违例两次时，立即停止空转并生成面向人类的最小化结构化升级简报（含失败截图、Diff 与根因假设）。

### 6.4 棘轮机制三层验证闭环与六大工程度量指标

将质量把关从“下游人工评审”彻底前置为机器自动化的**三环棘轮机制（Ratchet Pattern）**：

| 治理环 | 执行时机 | 目标延迟 | 核心确定性门禁内容 |
| :--- | :--- | :--- | :--- |
| **内环（Inner Loop）** | 编辑保存 / Agent 单次修改后立即触发 | **`< 2 s`** | `@formaui/lint` / `forma-arch-lint`（模块边界、禁用裸像素色值、防 Hover-only、强制 `AccessibleName`）+ 快速无头单元测试 + `forma check --ergonomics` 静态检查 |
| **外环（Outer Loop）** | PR 合并边界 / CI 流水线 | **`< 3 min`** | 无头矩阵仿真（`5 DLP × 3 宽度 × 2 输入模态 × 默认/200%字号/高对比/极透明`）跑完 `EI-01 ~ EI-08` 全量断言 + 像素黄金图回归 + 包体/内存/冷启动/P99 帧时性能门禁 |
| **元环（Meta Loop）** | 周度/迭代复盘 | 持续演进 | 将人类 Code Review 中发现的重复缺陷与线上逃逸 Bug **固化为新的 Lint 规则、Arch Test 或 `SKILL.md` 反例**（规则遵循“小步精准”，避免过约束误伤合理重构） |

**框架效能六大长期追踪指标**（量化验证 FormaUI 是否真正降低“验证税”）：
1. **任务解决率（Task Resolution Rate）**：Agent 修改并一次性通过外环全部无头矩阵与行为测试的 PR 比例。
2. **首次通过率（Pass@1 Rate）**：在标准 UI 任务基准集（表单、分栏列表、弹窗、跨端适配）上无人工提示单次通过比例（目标 ≥ 80%）。
3. **代码翻修率（Code Churn Rate）**：AI 生成的 UI 代码在两周内被重写或回滚的比例（目标 < 12%）。
4. **验证税（Verification Tax）**：首次提交至 PR 获批的人工审计耗时中位数（借助 `audit_ergonomics` 报告压缩 ≥ 60%）。
5. **底座约束效应（Harness Constraint Effect）**：固定底座模型不变，开启 FormaUI 语义原语 + 内环门禁 + 内嵌 MCP 相对无约束纯文本开发的净通过率增益。
6. **缺陷逃逸率（Defect Escape Rate）**：绕过三环门禁流入生产的视觉破版、无障碍失效或崩溃比例。

---

## 7. 人体工学 API 设计：人类直觉（DX）× 智能体低熵（AX）双友好规范

### 7.1 API 设计七大黄金法则

1. **单一正交写法（One Obvious Way）**：每类能力只保留一种标准表达——如布局统一采用语义原语 + `Stack` / `Grid` + Token 间距，禁止“既支持内联 CSS 字符串又支持 4 套属性简写”的语法冗余，直接压低 LLM 生成熵。
2. **显式轻量响应式（Zero Magic Reactivity）**：显式调用 `signal()` / `computed()` / `effect()`，拒绝隐藏编译器魔法或隐式双向可变代理，人类与 AI 扫一眼即可完整追踪数据流。
3. **30–80 行高内聚局部切片（Local Window Friendly）**：契合 SWE-agent 局部滑动视窗认知特征，单个视图组件的状态、语义树、交互行为与 `agentAction` 内聚于同一短函数/单文件中，杜绝跨 4 个文件（模板 + 逻辑 + ViewModel + 样式表）拼凑上下文。
4. **语义先于样式（Semantic-First Props）**：强制使用 `Surface(role)`、`ActionTrigger(intent)`、`SplitNavigation`、`ModalPresentation` 等语义原语；间距、圆角、字号仅接受 Design Token 枚举，禁止硬编码魔法数字或平台判断分支。
5. **默认即正确（Pit of Success）**：不写额外配置即默认满足键盘焦点环、HitSlop 补偿、200% 缩放弹性、AccessKit 同步与 MCP `@eN` 投影；违背红线（例如图标按钮漏写 `label`、给 `destructive` 动作绑定默认 Enter）在编译/保存期直接拦截。
6. **UI-as-API 原生声明**：视图层通过 `agentAction(...)` 3 行代码声明带 Schema 与 `risk` 分级的业务工具，微内核自动生成 MCP Tool 并强制挂接 HITL 审批盾。
7. **扁平无体操类型签名**：Forma-TS 禁用深层条件类型与 5 层以上嵌套泛型，Forma-Rust 禁用生命周期参数裸露，让人类阅读丝滑、AI 单次补全零摩擦。

### 7.2 同构双前端完整业务示例（Forma-TS 与 Forma-Rust 1:1 映射）

以下以真实跨平台业务页面——**“工作区项目设置（自适应主从分栏 + 响应式搜索筛选 + 危险归档操作 + 原生暴露 AI Agent Tool）”**——展示两套前端如何以 **100% 同构语义、零平台分支代码** 自动适配 macOS Liquid Glass 2.0、Windows Fluent 2、Android M3E、GNOME Libadwaita 与 Web。

#### 示例 A：Forma-TS（默认推荐，面向 AI 协同与 `< 80 ms` 热重载）

```ts
import {
  defineView, signal, computed, agentAction,
  AppScaffold, SplitNavigation, Surface, Stack,
  TextField, CollectionView, ActionTrigger, ModalPresentation, Text,
} from "@formaui/core";

export interface ProjectItem {
  id: string;
  name: string;
  archived: boolean;
}

export const ProjectSettingsView = defineView("ProjectSettingsView", (props: {
  initialProjects: ProjectItem[];
  onArchive: (projectId: string) => Promise<void>;
}) => {
  const query = signal("");
  const projects = signal(props.initialProjects);
  const selectedId = signal<string | null>(props.initialProjects[0]?.id ?? null);
  const confirmOpen = signal(false);

  const filtered = computed(() => {
    const q = query.get().trim().toLowerCase();
    return projects.get().filter((p) => !p.archived && p.name.toLowerCase().includes(q));
  });

  const selected = computed(() =>
    projects.get().find((p) => p.id === selectedId.get()) ?? null
  );

  // UI-as-API：直接向应用内嵌 MCP 暴露业务意图，微内核自动挂载 HITL 审批盾
  const archiveProject = agentAction({
    name: "archive_project",
    description: "将指定工作区项目标记为归档状态（不可自动撤回，需人工确认）",
    risk: "destructive", // RiskTier::Destructive → 强制弹窗人工确认，禁止 Agent 绕过
    input: { projectId: { type: "string", minLength: 1 } },
    run: async ({ projectId }) => {
      await props.onArchive(projectId);
      projects.update((list) =>
        list.map((p) => (p.id === projectId ? { ...p, archived: true } : p))
      );
      confirmOpen.set(false);
    },
  });

  return AppScaffold({
    title: "工作区项目",
    body: SplitNavigation({
      // 轴 1 自适应：Expanded+ 双栏显示，Compact(<600dp) 自动折叠为推送导航栈
      primary: Surface({
        role: "chrome", // macOS→Liquid Glass 贴边侧栏 / Win11→Mica / GNOME→AdwSidebar
        padding: "space.md",
        child: Stack({
          gap: "space.sm",
          children: [
            TextField({
              label: "搜索项目",
              placeholder: "输入名称筛选…",
              value: query,
              onChange: (v) => query.set(v),
            }),
            CollectionView({
              label: "项目列表",
              items: filtered,
              keyOf: (item) => item.id,
              selectedKey: selectedId,
              onSelect: (id) => selectedId.set(id),
              renderItem: (item) => Text({ content: item.name, style: "body" }),
            }),
          ],
        }),
      }),
      detail: Surface({
        role: "canvas",
        padding: "space.lg",
        contentClamp: "readable", // EI-03：大屏自动钳制正文行宽
        child: () => {
          const item = selected.get();
          if (!item) return Text({ content: "请选择左侧项目", style: "muted" });
          return Stack({
            gap: "space.md",
            children: [
              Text({ content: item.name, style: "title" }),
              ActionTrigger({
                label: `归档项目 ${item.name}`, // EI-08：编译期强制非空语义名称
                intent: "destructive",          // EI-07：内核禁止绑定默认 Enter 提交
                onPress: () => confirmOpen.set(true),
              }),
            ],
          });
        },
      }),
    }),
    overlay: ModalPresentation({
      open: confirmOpen,
      title: "确认归档此项目？",
      // 轴 3 自动翻转按钮顺序：macOS/Android/GNOME 取消左确认右，Windows 确认左取消右
      actions: [
        ActionTrigger({ label: "取消", intent: "secondary", onPress: () => confirmOpen.set(false) }),
        ActionTrigger({
          label: "确认归档",
          intent: "destructive",
          onPress: () => {
            const id = selectedId.get();
            if (id) void archiveProject.invokeFromUser({ projectId: id });
          },
        }),
      ],
      onDismiss: () => confirmOpen.set(false),
    }),
  });
});
```

#### 示例 B：Forma-Rust（1:1 语义同构，零生命周期裸露，单文件极简二进制）

```rust
use forma_rust_dsl::prelude::*;

pub fn project_settings_view(
    cx: &mut Scope,
    initial_projects: Vec<ProjectItem>,
    on_archive: Callback<String>,
) -> View {
    let query = cx.signal(String::new());
    let projects = cx.signal(initial_projects);
    let selected_id = cx.signal(projects.with(|p| p.first().map(|x| x.id.clone())));
    let confirm_open = cx.signal(false);

    let filtered = cx.computed(move || {
        let q = query.get().trim().to_lowercase();
        projects.with(|list| {
            list.iter()
                .filter(|p| !p.archived && p.name.to_lowercase().contains(&q))
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    let archive_action = cx.agent_action(
        AgentActionSpec::new("archive_project", RiskTier::Destructive)
            .description("将指定工作区项目标记为归档状态（不可自动撤回，需人工确认）"),
        move |project_id: String| {
            on_archive.emit(project_id.clone());
            projects.update(|list| {
                if let Some(item) = list.iter_mut().find(|p| p.id == project_id) {
                    item.archived = true;
                }
            });
            confirm_open.set(false);
        },
    );

    AppScaffold::new("工作区项目")
        .body(
            SplitNavigation::new()
                .primary(
                    Surface::new(SurfaceRole::Chrome)
                        .padding(Space::Md)
                        .child(
                            Stack::vertical(Space::Sm)
                                .push(TextField::new("搜索项目", query).placeholder("输入名称筛选…"))
                                .push(CollectionView::new("项目列表", filtered, selected_id)),
                        ),
                )
                .detail(
                    Surface::new(SurfaceRole::Canvas)
                        .padding(Space::Lg)
                        .content_clamp(ContentClamp::Readable)
                        .child_reactive(move || match selected_id.get() {
                            None => Text::muted("请选择左侧项目").into_view(),
                            Some(id) => Stack::vertical(Space::Md)
                                .push(Text::title(&id))
                                .push(
                                    ActionTrigger::new(format!("归档项目 {id}"), ActionIntent::Destructive)
                                        .on_press(move || confirm_open.set(true)),
                                )
                                .into_view(),
                        }),
                ),
        )
        .overlay(
            ModalPresentation::new("确认归档此项目？", confirm_open)
                .action(ActionTrigger::new("取消", ActionIntent::Secondary).on_press(move || confirm_open.set(false)))
                .action(ActionTrigger::new("确认归档", ActionIntent::Destructive).on_press(move || {
                    if let Some(id) = selected_id.get() {
                        archive_action.invoke_from_user(id);
                    }
                })),
        )
        .into_view()
}
```

### 7.3 同源紧凑 MCP 快照（`@eN`）与“错误即 Prompt”结构化诊断协议

当 AI Agent 连接运行中的 FormaUI 应用内嵌 MCP Server（或无头实例）调用 `inspect_tree(compact=true)` 时，获得的不是动辄数万 Token 的嵌套 JSON 树，而是**Token 密度优化 > 90% 的紧凑语义快照**（附带可直调的业务级 `agentAction` 清单）：

```yaml
# FormaUI Compact Semantic Snapshot (frame=42, dlp=dlp-apple-liquid-glass, size=Expanded 1280x800, input=Fine)
viewport: { width: 1280, height: 800, text_scale: 1.0, glass_opacity: 0.35 }
nodes: # 仅输出交互与语义锚点（共 6/38 节点；如需展开某容器请传 root="@e3"）
  - "@e1": { role: heading,    name: "工作区项目" }
  - "@e2": { role: textbox,    name: "搜索项目", value: "", focusable: true }
  - "@e3": { role: listbox,    name: "项目列表", count: 12, selected: "@e4" }
  - "@e4": { role: option,     name: "FormaUI Core", selected: true }
  - "@e5": { role: heading,    name: "FormaUI Core" }
  - "@e6": { role: button,     name: "归档项目 FormaUI Core", intent: destructive, hit_rect: [340, 128, 168, 36] }
tools:
  - archive_project: { risk: destructive, hitl_required: true, schema: { projectId: string } }
```

**“错误即 Prompt”结构化诊断输出示例**（当 Agent 漏写无障碍名或违反 `EI-02` 对比度红线时，内环门禁直接返回可驱动单轮自愈的 JSON）：

```json
{
  "code": "FORMA_EI08_MISSING_ACCESSIBLE_NAME",
  "severity": "error",
  "invariant": "EI-08",
  "location": { "file": "src/views/toolbar.ts", "line": 24, "column": 12 },
  "node_id": "NodeId(18:1)",
  "reason": "ActionTrigger 使用了纯图标渲染但未提供非空 `label`，导致 AccessKit 读屏器与 MCP 语义快照无法识别操作意图。",
  "context_snippet": "23|   ActionTrigger({\n24|     icon: \"trash\",\n25|     intent: \"destructive\",\n26|   })",
  "suggested_patch": "为 ActionTrigger 补充语义名称（即使视觉上仅显示图标，设置 `labelVisibility: \"sr_only\"`）：\n  ActionTrigger({ icon: \"trash\", label: \"删除当前条目\", labelVisibility: \"sr_only\", intent: \"destructive\" })",
  "doc_ref": ".forma/llms-local.txt#action-trigger"
}
```

### 7.4 无头优先 CLI（Headless CLI）与 3,000 字符级 `AGENTS.md` 契约

严格遵循 AI 工具链的非交互原则：**所有 `forma` 子命令在无 TTY 或显式 `--headless` 下绝不弹出交互式确认**，统一提供 `--json` 结构化输出、确定性退出码（`0` 通过、`1` 运行错、`2` 静态/架构规则违例、`3` 人体工学不变量 `EI` 违例、`4` 性能门禁回归）与 `--max-tokens` 输出截断控制：

| 命令 | 核心能力 | 典型 Agent / CI 用途 |
| :--- | :--- | :--- |
| `forma dev --headless --mcp-stdio` | 启动无显示器应用实例并挂载内嵌 MCP（stdio） | Agent 在 Docker 沙箱中秒级启动、点选交互、视觉截屏自验 |
| `forma inspect --compact --diff --max-nodes 80` | 导出紧凑 `@eN` 语义树或相对上一帧的增量 Diff | 替代高耗 Token 全量树倾倒，防止强迫性探索 |
| `forma audit --matrix ci --json` | 运行四轴矩阵（5 DLP × 3 宽度 × 2 输入 × 极端无障碍）+ `EI-01~08` | PR 外环确定性门禁，精准定位破版/对比度/热区/焦点违例 |
| `forma check --fast --json` | 执行 Oxlint / `forma-arch-lint` + 无头行为单测 | 编辑后 `< 2s` 内环即时自检与结构化自愈 |
| `forma bench --gate --json` | 校验冷启动、空闲内存、P99 帧时与产物体积红线 | 防止性能缓慢退化的棘轮门禁 |
| `forma docs --llms-txt` | 按当前锁文件版本精确汇总所有已装包 `llms-api.md` + `SKILL.md` | 零版本幻觉本地文档底座 |
| `forma fix --edition 2026` | 按官方废弃迁移规则自动重写 AST | 零人工成本升级框架与 DLP |

**项目根 `AGENTS.md` 约束规范**（基于 Probe-and-Refine 实证研究）：
- 脚手架 `forma init` 生成的默认 `AGENTS.md` 严格控制在 **≤ 3,000 字符（~750 Tokens，≤ 5% 有效工作窗口）**；
- 不堆砌冗长百科，仅保留四段高杠杆信息：① **四步过程协议**（先无头复现 → `inspect` 定位 `NodeId` → 局部最小修改 → 跑 `forma check --fast` 与 `forma audit` 验证）；② **模块依赖红线**；③ **内环精确命令**；④ **本地 `.forma/llms-local.txt` 指针**。

---

## 8. 关键架构决策记录（ADR）、量化验收红线与演进路线图

### 8.1 核心架构决策记录（ADR 摘要）

| ADR 编号 | 决策主题 | 最终选型 | 放弃方案及否决原因 |
| :--- | :--- | :--- | :--- |
| **ADR-001** | 内核组织形态 | 极薄微内核（`forma-kernel < 15k LOC`）+ 6 大可插拔子系统 | 大单体耦合架构：测试缓慢、平台与渲染互相渗透、AI 上下文难以局部隔离 |
| **ADR-002** | 语义原语与平台 DLP | **语义原语 × 平台 DLP × 八大人体工学不变量**；同构双前端（Forma-TS / Forma-Rust）承接同一语义层 | 私有模板 DSL（LLM 语料冷启动 + LSP 黑洞）；WebView 混合（包体/内存/渲染割裂）；每端各写一套语义层（双实现漂移） |
| **ADR-003** | AI Harness 与行为优先验证 | AI-Native Harness 控制面 + 行为优先无头测试引擎（先行为后像素） | 像素比对作主门禁（脆、慢、无法归因）；全量树倾倒（Token 爆炸） |
| **ADR-004** | 移动与鸿蒙全场景 | 移动端零 JIT / 16KB 页对齐合规 + 鸿蒙移动/PC 双形态全场景架构 | WebView 套壳（内存/合规不可控）；为鸿蒙另起私有内核（双内核漂移） |
| **ADR-005** | 帧循环与引擎 crate | `forma-engine`（L2）收口 kernel+layout+text，8 阶段确定性帧循环 | 渲染/布局/文本各自为政（帧序不确定）；引擎直连 L6 与前端（依赖倒挂） |
| **ADR-006** | forma-ax 工具面 | 应用内嵌 MCP Server + 紧凑 `@eN` Diff + UI-as-API + A2UI 沙箱 + 不可绕过 HITL | 外部 IDE 外挂代理（CI 无头环境断链）；全量树倾倒（Token 爆炸）；运行期 eval 生成脚本（高危安全漏洞） |
| **ADR-011** | 图形与无头后端 | `wgpu` + `Vello Sparse Strips`（`vello_gpu` / `vello_cpu` 双栈）；GPU 像素对拍不进回归门禁 | 传统 Skia GPU（JIT 着色器编译首帧卡顿）；纯 Compute-only 管线（老旧 GPU/无头容器兼容性差） |

> 勘误（2026-12-13，评审 M-7）：本表原将 ADR-002~006 的主题错排为引擎/响应式/布局/图形/治理（编号与主题错位），已按 `docs/adr/` 实际决策重排，并补入 ADR-011 行；完整决策清单以 `docs/adr/` 为准（另含 ADR-007 overflow/clip/scroll、ADR-008 原生窗口与 unsafe 边界、ADR-009/010 AccessKit、ADR-012 测试水位反作弊门、ADR-013 响应式句柄豁免等）。

### 8.2 全架构量化验收红线总表

| 验收维度 | 核心指标 | 量化红线（CI 自动门禁） |
| :--- | :--- | :--- |
| **体积与内存** | 桌面 Release 单文件体积 | Forma-Rust `< 6 MB`；Forma-TS `< 8 MB` |
| | 单窗口空闲常驻内存（RSS） | Forma-Rust `< 18 MB`；Forma-TS `< 25 MB` |
| **响应与帧率** | 桌面冷启动至首帧可见（TTFF） | `< 150 ms`（且首帧零着色器编译尖峰） |
| | 120Hz 复杂滚动/动画 P99 帧时 | `< 8.33 ms`（P95 `< 6.5 ms`） |
| | 文本布局缓存命中率（窗口缩放/微调） | L1 `ShapeCache` 命中率 `> 95%` |
| **开发与 AX 闭环** | 状态保留热重载（Forma-TS） | `< 80 ms` |
| | 内环静态+无头行为校验耗时 | `< 2 s`（Forma-TS `< 500 ms`） |
| | 紧凑 MCP 快照单次 Token 消耗 | 默认页面 `< 1,500 Tokens`（相对全量树压缩 `> 90%`） |
| **鲁棒性与人体工学** | 状态/布局熔断与故障隔离 | Signals 重入上限 `64`、Layout 重排上限 `4`、子树异常崩溃逃逸率为 `0` |
| | 人体工学不变量 CI 矩阵通过率 | `EI-01 ~ EI-08` 在 5 DLP × 四轴极端组合下 **100% 零违例** |

### 8.3 分阶段落地路线图（衔接前序调研与自适应规范）

- **Phase 1 — 微内核与确定性渲染骨架（M1–M3）**：
  - 交付 `forma-kernel`（`NodeId` / Signals DAG / 8 阶段调度 / Checkpoints）、`forma-layout`（Taffy + `ContentClamp`）、`forma-text`（Parley + 两级缓存）、`forma-render`（`wgpu` + `Vello Sparse Strips` + `vello_cpu` Headless）。
  - 验收门禁：无显示器 Docker 容器内跑通 `forma bench --gate`（10,000 项虚拟列表 120 FPS、冷启动 `< 150 ms`、内存 `< 20 MB`（bench 加载态口径：10,000 项虚拟列表加载完成时的进程 RSS；与红线表「单窗口空闲 RSS」为不同场景，两值并存不冲突））。
- **Phase 2 — 同构双前端、OS 壳层与首批 DLP（M4–M6）**：
  - 交付 `forma-shell`（macOS / Windows / Linux Wayland `OsShellBridge` + AccessKit）、`forma-design`（16+ 核心语义原语 + 四轴自适应 + `dlp-apple-liquid-glass` & `dlp-windows-fluent2`）、`forma-runtime-ts`（QuickJS-NG 无 WebView 宿主 + `< 80 ms` 热重载）与 `forma-rust-dsl`。
  - 验收门禁：同一份任务设置页在 macOS 27 与 Win11 上通过原生材质、菜单/按键顺序与 `EI-01 ~ EI-04` 自动检查。
- **Phase 3 — AX-First 协议闭环与全套鲁棒性护栏（M7–M9）**：
  - 交付 `forma-ax`（应用内嵌 MCP、`@eN` 紧凑快照/Diff、UI-as-API + 不可绕过 HITL 审批盾、A2UI/AG-UI 安全 GenUI 运行器、`audit_ergonomics`）、完整 `EI-01 ~ EI-08`（含 `EI-02` 实时玻璃亮度采样与 `EI-06` 同心圆角）、`forma-cli` 与 `forma docs --llms-txt`。
  - 验收门禁：在无头 CI 沙箱中由外部编码 Agent 零人工干预完成端到端 UI 需求开发、自测与 `forma audit --matrix ci` 全绿合并。
- **Phase 4 — 全平台延展与开放扩展生态（M10–M12）**：
  - 补齐 `dlp-gnome-adwaita`、`dlp-web-standard`（WebGPU/Wasm）与 `dlp-android-m3e`（6 档物理弹簧 + iOS/Android 移动后端）；发布 `forma-extension.toml` 规范与内置 `SKILL.md` 的开放扩展注册表。

---

## 9. 参考资料与溯源索引

- **项目上游架构与调研文档**：
  - [2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)
  - [2026 五大平台设计语言深度调研与“语义原语 + DLP + OS 壳层桥接”四轴自适应架构规范](./platform-design-languages-and-adaptive-architecture.md)
- **AI-Native / Agent Harness 核心实证基线**：
  - SWE-agent (NeurIPS 2024)：*Agent-Computer Interfaces Enable Automated Software Engineering*（ACI 相对提升 64%、局部窗口与上限截断消融、前置 Lint 门禁贡献与失败成本规律）
  - Evil Martians (2026-11)：*Type errors cost our coding agents under 1% of their time*（静态/动态类型跨基准实证与反馈环主导规律）
  - Multi-SWE-bench (arXiv:2504.02605) & Probe-and-Refine Tuning (arXiv:2606.20512v2, ≤ 3,000 字符仓库过程引导)
  - Harness Engineering & AX 协议：Agent = Model + Harness、Ratchet Pattern、W3C WebMCP、Google A2UI 1.0、CopilotKit AG-UI、`llms.txt` 与 Model Context Protocol (MCP)
- **核心引擎与底层开源技术栈**：
  - Linebender 生态：[Vello](https://github.com/linebender/vello)（Sparse Strips `vello_gpu` / `vello_cpu`）、[Parley](https://github.com/linebender/parley)、[Xilem / Masonry](https://linebender.org/blog/next-100-guis/)
  - 布局、渲染与无障碍：[DioxusLabs Taffy](https://github.com/DioxusLabs/taffy)、[wgpu](https://wgpu.rs/)、[HarfBuzz](https://harfbuzz.github.io/)、[AccessKit](https://github.com/AccessKit/accesskit)、[W3C DTCG 2025.10](https://www.w3.org/community/design-tokens/2025/10/28/design-tokens-specification-reaches-first-stable-version/)
