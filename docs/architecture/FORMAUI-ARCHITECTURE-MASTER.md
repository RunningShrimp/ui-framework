# FormaUI：新一代 AI 友好、平台原生美学与人体工学跨端 UI 框架总体架构蓝图

> **框架代号**：**FormaUI**（CLI：`forma`）  
> **设计基线日期**：2026 年 12 月 9 日  
> **核心理念**：*“Write Semantic Intent Once, Feel Native Everywhere, Verify Deterministically for Humans & Agents.”*（写一次语义意图，全端呈现宿主原生设计语言，为人类与 AI Agent 提供确定性闭环验证底座。）  
> **设计输入依据**：
> - 前序竞品全景调研：[2026 主流跨平台 UI 框架体系深度调研与 AI 友好度评估报告](../research/ui-frameworks-survey-report.md)
> - AI 友好理论基准：`AI 友好型开发框架特征`（外部理论基准文档，非入库文件）

> **现行 SSOT 对账说明（ADR-018 / ADR-024 / Wave R0–R4，2026-12-28）**：下文保留原始六层概念设计（L1–L6）与早期路线图供历史溯源。**当前唯一有效的工程分层、Crate 收敛拓扑（23 → 11 核心 crate，统一 L0–L4 向内单向依赖：L0 `forma-kernel` / L1 `layout`+`text`+`render` / L2 `design`（单一可组合 `Theme` + `ControlSkinSpec`，4 个遗留 trait 已全部折叠移除）/ L3 无环子层 `L3a: forma-runtime → L3b: forma-platform | forma-rust-dsl | forma-runtime-ts`（切断 `forma-platform -> forma-layout`）/ L4 `ax`+`cli`；仅保留 3 个核心扩展 trait：`RenderBackend`、`OsShellBridge`、L4 `AgentToolProvider`；`packages/{forma-syntax, forma-render-embedded, forma-ts}`、`examples/`、`tests/`、`recipes/` 与 `bindings/` 置于 `crates/` 外）以及 8 端 OS 最低版本矩阵，均以 [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)、[ADR-024](../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) 与 [docs/sdd/v2/](../sdd/v2/README.md) 为准。**

---

## 0. 文档体系导航（Single Source of Truth）

本总体蓝图作为全仓架构总纲，与四份专题架构规范、四份核心 ADR 组成完整的预编码设计文档体系：

| 文档类别 | 文档路径 | 核心职责 |
| :--- | :--- | :--- |
| **总纲蓝图** | [`FORMAUI-ARCHITECTURE-MASTER.md`](./FORMAUI-ARCHITECTURE-MASTER.md)（本文） | 九大设计目标总映射、六层解耦全景、双前端速览、目录规范与路线图 |
| **专题规范 1** | [`core-engine-and-ergonomic-api.md`](./core-engine-and-ergonomic-api.md) | `<15k LOC` Rust 微内核、无 WebView 同构双前端、8 阶段 120Hz 管线、6 大扩展 Trait、鲁棒性熔断与人体工学 API |
| **专题规范 2** | [`platform-design-languages-and-adaptive-architecture.md`](./platform-design-languages-and-adaptive-architecture.md) | 2026 五大基础平台设计语言规范、语义原语/DLP/OS 壳层三层解耦、四轴自适应引擎与八大人体工学不变量（`EI-01~08`） |
| **专题规范 3** | [`mobile-and-harmonyos-architecture.md`](./mobile-and-harmonyos-architecture.md) | **iOS 27 / Android 16-17 移动端 × 鸿蒙移动端（HarmonyOS 5/6）× 鸿蒙 PC（`2in1`）全场景架构**、7 套官方 DLP、无 JIT/16KB 合规、分布式 `onContinue`、UDMF 键鼠穿越与 MCP × HMAF 双协议投影 |
| **专题规范 4** | [`ai-native-harness-and-governance.md`](./ai-native-harness-and-governance.md) | AI-Native Harness、ACI/MCP + 无头 CLI 同源双接口、垂直切片棘轮门禁、行为优先无头测试、沙箱回滚与六大 AX 指标 |
| **核心 ADR** | [`ADR-001`](../adr/ADR-001-microkernel-and-dual-isomorphic-languages.md) / [`ADR-002`](../adr/ADR-002-semantic-primitives-and-platform-dlp.md) / [`ADR-003`](../adr/ADR-003-ai-native-harness-and-behavior-first-verification.md) / [`ADR-004`](../adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md) | 语言与微内核、跨端设计语言与人体工学、AI Harness 与门禁、移动端与鸿蒙全场景架构的决策依据与权衡 |

---

## 1. 九大核心设计目标与架构落点总映射

**每一行代码都是负担。** 先查已有能力，能删则删，能复用则复用。新增代码须说明它保护的行为和维护成本。用可观察行为、性能预算和依赖边界检验简化效果，保留测试、诊断和安全检查。详见 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md)。

FormaUI 将所有设计诉求全部转化为**可机械化检验的架构原语与工程预算**，杜绝停留在口号层面的空泛承诺：

| 设计维度 | 核心架构机制 | 可量化验收基线 / 硬门禁 | 详细规范出处 |
| :--- | :--- | :--- | :--- |
| **1. 可扩展性** | `<15k LOC` 极薄微内核 + 6 大稳定单向 Trait 契约 + `forma-extension.toml`（最小权限 ACL + 随包 `SKILL.md`）+ W3C DTCG DLP 热插拔 + 白名单 `GenUiCatalog` | 第三方无需 Fork 内核即可扩展渲染后端、OS 桥接、自定义控件、设计语言包、服务插件与 Agent 工具 | [`core-engine` §5](./core-engine-and-ergonomic-api.md) / [`platform-dlp` §3.3](./platform-design-languages-and-adaptive-architecture.md) |
| **2. 可读性** | 业务层零平台 `if/else`、零 XML/CSS 文件割裂、单文件高内聚声明式组合、扁平类型拒绝体操、语义原语自解释 | 10 行写出带原生设计与无障碍的 Hello World；业务视图仅表达“意图”不夹杂底层绘制噪点 | [`core-engine` §7](./core-engine-and-ergonomic-api.md) |
| **3. 可维护性** | **垂直切片（Vertical Slice / Feature-First）** 目录拓扑（`features/<slice>/manifest.toml`）+ `forma-arch-lint` 导入边界硬阻断 + 棘轮基线（只减不增）+ Editions 与 `forma fix` 自动迁移 | `--mode diff` `<1.5 s` 阻断跨切片非法导入与新架构债；单文件行数与依赖方向全自动审计 | [`ai-harness` §3](./ai-native-harness-and-governance.md) |
| **4. 鲁棒性** | 子树 `ErrorBoundary` 故障隔离 + Signals 重入（`≤64`）与 Layout 重排（`≤4`+迟滞）熔断 + 四级 GPU 降级阶梯 + 内核 Checkpoints 毫秒回滚 + 不可绕过 HITL 审批盾 | 局部视图崩溃不拖垮整窗；失焦/低算力自动平滑降级；AI 变更/高危操作 100% 强制人工放行 | [`core-engine` §6](./core-engine-and-ergonomic-api.md) / [`ai-harness` §5](./ai-native-harness-and-governance.md) |
| **5. 高性能** | Rust 内核无 GC 停顿 + Glitch-Free Push-Pull Signals（$O(\Delta\text{State})$）+ SoA 保留树 16-bit 脏标志 + `Taffy` + `Parley` 两级排版缓存 + `wgpu/Vello Sparse Strips` 零 JIT 着色器抖动 | 桌面单文件 `<8 MB`（TS）/ `<6 MB`（Rust）；单窗空闲 `<25 MB`；冷启动 `<150 ms`；稳态 **120 FPS（`8.33 ms`）** | [`core-engine` §4](./core-engine-and-ergonomic-api.md) / [`ADR-001`](../adr/ADR-001-microkernel-and-dual-isomorphic-languages.md) |
| **6. 跨端原生设计语言** | **语义原语 × 7 套官方 DLP（Apple HIG Liquid Glass 2.0 / Windows Fluent 2 / Android M3 Expressive / GNOME Libadwaita / Adaptive Web / HarmonyOS Mobile 沉浸光感 / HarmonyOS PC `2in1`）× OS 壳层桥接** + 三档品牌策略 | 同一源码横跨 8 大目标终端自动呈现各自原生材质、导航结构、折叠态/自由多窗、弹簧物理、快捷键及真实 OS 菜单/托盘/弹窗/IME | [`platform-dlp` §2–§4](./platform-design-languages-and-adaptive-architecture.md) / [`mobile-ohos`](./mobile-and-harmonyos-architecture.md) / [`ADR-002`](../adr/ADR-002-semantic-primitives-and-platform-dlp.md) / [`ADR-004`](../adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md) |
| **7. 符合人体工学** | **人机侧**：四轴自适应引擎（含一多 15 格二维断点与铰链信号）+ **八大人体工学不变量（`EI-01~08`）** P0 内核硬守卫；**开发者侧**：Pit of Success 默认即正确、渐进式披露、`<80 ms` 状态保留热重载 | 触控 `≥44pt/48dp` 自动 Voronoi `HitSlop`；玻璃/沉浸光感实时对比度保护（`APCA Lc≥75`）；300% 字号零截断；全键盘与折叠双屏避让闭环 | [`platform-dlp` §5](./platform-design-languages-and-adaptive-architecture.md) / [`mobile-ohos` §4–§5](./mobile-and-harmonyos-architecture.md) |
| **8. 现代化与易上手** | **无 WebView 同构双前端**：默认推荐零门槛扁平 TypeScript（QuickJS-NG 零 JIT 宿主，免 CMake/Gradle/ArkTS 折腾）+ 系统级 1:1 同构 Rust SDK；零配置 `forma` 全能 CLI | 5 分钟完成建项、运行、热重载与无头验证；内置路由、状态、表单、分布式接续、i18n 与测试“开箱电池” | [`core-engine` §3 & §7](./core-engine-and-ergonomic-api.md) / [`mobile-ohos` §2.3 & §3](./mobile-and-harmonyos-architecture.md) |
| **9. 深度 AI 友好（AX-First）** | 内核践行 **`Agent = Model + Harness`**：应用内嵌 MCP + 无头 CLI 同源双接口 + **Forma `@action` 自动三路投影（MCP × 鸿蒙 Intents Kit × HMAF）**、`@eN` 紧凑增量快照、前置 Lint 拒写编辑、观察折叠、行为优先无头测试与六大 AX 指标 | 内环反馈 `<2 s`；单次快照 `≤2,500 Tokens`；无显示器 CI 跑通 7 套 DLP × `EI` 回归；`AGENTS.md ≤3,000` 字符 | [`ai-harness` 全篇](./ai-native-harness-and-governance.md) / [`mobile-ohos` §7](./mobile-and-harmonyos-architecture.md) / [`ADR-003`](../adr/ADR-003-ai-native-harness-and-behavior-first-verification.md) |

---

## 2. 六层解耦总体架构全景

FormaUI 严格执行**自顶向下单向依赖**（L1 严禁反向引用上层），`forma-kernel` 保持零 OS、零 GPU、零网络依赖，确保整个框架既可在高端 120Hz 桌面/移动 GPU 上绽放原生玻璃与物理弹簧，也能在无显示器的 Linux Docker 容器里以 `vello_cpu` 毫秒级跑通确定性行为与视觉测试。

```text
╔══════════════════════════════════════════════════════════════════════════════╗
║  应用作者层（Zero-WebView 1:1 同构双前端，零私有模板 DSL，零跨层胶水）          ║
║  ┌─────────────────────────────────┐  ┌──────────────────────────────────┐  ║
║  │  Forma-TS（默认主推：高 Pass@1） │  │  Forma-Rust（系统级：零开销单文件） │  ║
║  │  扁平 TypeScript + QuickJS-NG   │  │  Flat Rust 宏/Builder，1:1 同构   │  ║
║  │  <80ms 状态保留热重载           │  │  <6 MB 单文件 / 热点模块平滑下沉  │  ║
║  └────────────────┬────────────────┘  └────────────────┬─────────────────┘  ║
║                   └──────── Flat Command Buffer ───────┘                    ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L4（历史图称 L6）. AI-Native MCP & CLI 层（forma-ax / forma-cli）            ║
║  · 应用内嵌 MCP Server + 无头 CLI 同源双接口（确定性退出码 0–6 + JSON 诊断）  ║
║  · @eN 紧凑语义快照（≤150节点/≤2.5k Tokens）+ 增量 Diff + 近 5 轮观察折叠     ║
║  · UI-as-API @action 注册表（ReadOnly/Mutating/Destructive + 内核 HITL 盾）  ║
║  · 白名单 GenUiCatalog（兼容 A2UI / AG-UI）+ 垂直切片棘轮门禁 + 6 大 AX 指标 ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L5. 语义原语、自适应设计系统与人体工学守卫层（forma-ui / forma-dlp）          ║
║  · 24 核心语义原语（AppShell/Navigation/Sheet/Action/SurfaceRole...）        ║
║  · 四轴自适应引擎（含一多 15 格二维断点 × 输入模态 × 平台文化 × 无障碍算力）   ║
║  · 7 大官方 W3C DTCG 2025.10 平台 DLP（HIG/Fluent2/M3/Adwaita/Web/鸿蒙移&PC） ║
║  · P0 八大人体工学不变量硬护栏（EI-01 HitSlop ~ EI-08 语义同源）              ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L4. 微内核层（forma-kernel，< 15k LOC，纯 Rust，零 OS/GPU 耦合）             ║
║  · 稳定 NodeId Arena · Push-Pull Glitch-Free Signals DAG · Owner 生命周期    ║
║  · SoA 保留节点树 + 16-bit DirtyFlags · 焦点/事件总线 · ErrorBoundary        ║
║  · 6 大扩展 Trait 注册表 · 事务 Checkpoints 毫秒回滚 · 重入/重排熔断器        ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L3. 布局与文本引擎层（forma-layout / forma-text）                           ║
║  · Taffy（原生 Block + Flexbox + CSS Grid，零中间拷贝）                       ║
║  · Parley + HarfBuzz（BiDi + 字体回退 + Cluster 光标/IME + 两级测量缓存）     ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L2. 图形渲染与一等无头后端层（forma-render）                                 ║
║  · wgpu 统一硬件抽象（Metal / Vulkan / DX12 / WebGPU / GLES）                ║
║  · Vello Sparse Strips（零 JIT 着色器抖动）+ 4 级硬件降级阶梯                 ║
║  · vello_cpu 一等公民 Headless 离屏渲染器（CI 毫秒级截屏 + APCA/SSIM 探针）   ║
╠══════════════════════════════════════════════════════════════════════════════╣
║  L1. OS 壳层桥接与跨平台无障碍层（forma-shell / forma-a11y）                  ║
║  · OS Shell Bridge：macOS/Win/Linux/Web + iOS 27(UIScene/Metal) + Android 17 ║
║    + 鸿蒙移动&PC(OH_ArkUI_SurfaceHolder/DesktopExtensionKit/UDMF/onContinue) ║
║  · 原生无障碍桥接：AccessKit(UIA/NS/AT-SPI2/Android) + OH_ArkUI_Accessibility ║
╚══════════════════════════════════════════════════════════════════════════════╝
```

---

## 3. 开发者体验与人体工学 API 速览（10 行上手到真实垂直切片）

FormaUI 的 API 遵循**渐进式披露（Progressive Disclosure）**与**默认即正确（Pit of Success）**：开发者无需理解图形管线、无需写平台判断，也不必手写 ARIA 属性或 MCP 胶水。

### 3.1 10 行 Hello World（Forma-TS，开箱自动原生适配 8 端 7 套 DLP）

```ts
import { app, signal, AppShell, Surface, Stack, Text, Action } from "forma/ui";

export default app({ title: "Counter", adaptive: "native-first" }, () => {
  const count = signal(0);
  return AppShell({
    title: "Counter",
    body: Surface({ role: "canvas", padding: "lg" },
      Stack({ gap: "md", align: "center" }, [
        Text(`当前计数：${count.value}`, { style: "title-lg" }),
        Action({ label: "加一", role: "primary", onTrigger: () => count.value++ }),
      ])
    ),
  });
});
```

- 在 **macOS 27 / iOS 27** 上：自动接入系统窗口圆角、贴边侧栏语义、Liquid Glass 2.0 材质、ProMotion 120Hz 与苹果弹簧物理；
- 在 **Windows 11** 上：自动挂接 WinAppSDK 2.0 `Mica` 窗口底板、Segoe UI Variable 韵律与 Fluent 2 双层焦点环；
- 在 **Android 16/17** 上：自动采用 Material 3 Expressive 动态取色、48dp 触控热区、Predictive Back 预测返回与物理弹簧按压形变；
- 在 **Linux GNOME** 上：自动遵从 Libadwaita 扁平层级、系统强调色 Portal 与 AT-SPI2 无障碍；
- 在 **鸿蒙移动端（HarmonyOS 5/6）** 上：自动采用沉浸光感材质、HarmonyOS Symbol、一多 15 格断点与三折叠悬浮 `HdsTabs`，并支持分布式 `onContinue` 接续；
- 在 **鸿蒙 PC 端（HarmonyOS PC / `2in1`）** 上：自动以自由多窗启动、沉浸标题栏五步链自动避让右上角窗口三键、支持 `hdsEffect` 点光源悬停光效、UDMF 键鼠穿越拖拽及 MateBook Fold 双屏/虚拟键盘避让；
- 对 **AI Agent**：自动暴露 `@e1` 按钮节点，无需额外埋点即可经 `forma mcp` 读取自检，并可在鸿蒙自动投影至小艺意图与 HMAF。

### 3.2 真实业务垂直切片：语义原语 + UI-as-API `@action` + HITL 安全护栏

```ts
// features/billing/BillingView.ts（所有视图、状态、契约与测试高内聚在同一垂直切片目录）
import { defineFeature, signal, action, AppShell, ConfirmDialog, Action, Text } from "forma/ui";
import { billingSchema } from "./contracts";

export const BillingFeature = defineFeature({
  id: "billing",
  render() {
    const plan = signal<"free" | "pro">("pro");
    const confirmingCancel = signal(false);

    // 显式声明 UI-as-API 业务意图：自动生成 JSON Schema 供 MCP Agent 调用，并受内核 HITL 保护
    const cancelSubscription = action({
      name: "billing.cancel_subscription",
      description: "取消当前付费订阅，当期结束后生效",
      risk: "destructive", // 内核强制拦截 AI 自动执行，必须经由人类 HITL 确认弹窗放行
      input: billingSchema.cancelInput,
      run: async ({ reason }) => {
        await api.cancel(reason);
        plan.value = "free";
      },
    });

    return AppShell({
      title: "订阅管理",
      body: [
        Text(`当前方案：${plan.value}`),
        Action({
          label: "取消订阅",
          intent: "destructive", // 自动满足 EI-07：禁默认回车、平台原生危险色与按钮确认序
          onTrigger: () => (confirmingCancel.value = true),
        }),
        ConfirmDialog({
          open: confirmingCancel,
          title: "确认取消 Pro 订阅？",
          confirmLabel: "确认取消",
          intent: "destructive",
          onConfirm: () => cancelSubscription({ reason: "user_confirmed" }),
        }),
      ],
    });
  },
});
```

> *注：同构的 `Forma-Rust` 版本拥有完全一致的原语命名（`AppShell` / `Surface` / `Action` / `ConfirmDialog`）、Token 名称与行为测试断言，详见 [`core-engine-and-ergonomic-api.md` §7.2](./core-engine-and-ergonomic-api.md)。*

---

## 4. 面向人类与 AI 协同的 Monorepo 目录规范

结合《AI 友好型开发框架特征》的实证研究（按业务特性垂直切片组织 + 硬性导入边界门禁）与用户工程偏好，FormaUI 推荐的**框架自身仓库**与**业务应用脚手架**均采用清晰边界约束：

### 4.1 业务应用脚手架（`forma new my-app` 默认生成）

```text
my-app/
├── AGENTS.md                  # 严格 ≤ 3,000 字符 (~750 Tokens)：仅含命令入口与“复现→定位→修复”过程规范
├── forma.toml                 # 声明式项目配置（目标平台、品牌策略 native-first/brand-adaptive、权限 ACL）
├── features/                  # 垂直切片（Feature-First）：切片间禁止跨内部路径导入，只允许经 contracts 通信
│   ├── onboarding/
│   │   ├── manifest.toml      # 显式声明本切片公开导出、依赖切片与风险能力
│   │   ├── OnboardingView.ts
│   │   ├── state.ts
│   │   └── onboarding.behavior.test.ts   # 同目录行为优先无头测试（自动纳入内环校验）
│   └── billing/
│       ├── manifest.toml
│       ├── contracts.ts       # 唯一允许外部引用的接口契约
│       ├── BillingView.ts
│       └── billing.behavior.test.ts
├── shared/                    # 纯无状态基础工具与自定义三层 Design Tokens（严禁反向依赖 features/）
│   └── tokens.dtcg.json       # W3C DTCG 2025.10 品牌令牌覆写
└── .forma/
    ├── ratchet-baseline.json  # 棘轮历史债基线（只减不增，受 CODEOWNERS 保护）
    └── llms-cache/            # 与锁文件严格版本同步的依赖包 SKILL.md 与精简 API 文档
```

### 4.2 框架自身核心仓结构（历史规划归档 — 现行 11 crate 以 ADR-018 / §8 为准）

> **归档说明（2026-12-28）**：下方目录树为 `ADR-018` 重构前的早期蓝图，其中 `crates/forma-harness/`、`crates/forma-arch-lint/`、`crates/forma-test/` 与拆分壳层已收敛删除；现行唯一有效拓扑为 `crates/` 严格 `11` 个核心 crate（`forma-kernel`, `forma-layout`, `forma-text`, `forma-render`, `forma-design`, `forma-runtime`, `forma-platform`, `forma-rust-dsl`, `forma-runtime-ts`, `forma-ax`, `forma-cli`）。

```text
forma-workspace/
├── crates/
│   ├── forma-kernel/          # L4 微内核（<15k LOC，零 OS/GPU 依赖）
│   ├── forma-layout/          # L3 Taffy 布局适配
│   ├── forma-text/            # L3 Parley + HarfBuzz + 两级缓存
│   ├── forma-render/          # L2 wgpu + Vello Sparse Strips + vello_cpu Headless
│   ├── forma-shell/           # L1 OS 壳层抽象与桌面桥接（macOS / Win / Linux / Web）
│   ├── forma-shell-ios/       # L1 iOS 27 壳层（UIScene / CAMetalDisplayLink / UITextInput）
│   ├── forma-shell-android/   # L1 Android 16-17 壳层（SurfaceView / ARR / Predictive Back / 16KB）
│   ├── forma-shell-ohos/      # L1 鸿蒙全场景壳层（SurfaceHolder / ohos-rs / DesktopExtensionKit / UDMF）
│   ├── forma-a11y/            # L1 无障碍统一桥接（AccessKit + OH_ArkUI_AccessibilityProvider）
│   ├── forma-ui/              # L5 24 核心语义原语 + 四轴自适应（含一多 15 格断点）+ EI-01~08 守卫
│   ├── forma-dlp/             # L5 七大官方 W3C DTCG 2025.10 设计语言包（含 harmonyos-mobile & harmonyos-pc）
│   ├── forma-ts-host/         # QuickJS-NG 零 JIT 宿主（全商店合规）与亚秒热重载
│   ├── forma-mcp/             # [已收敛 → forma-ax] 应用内嵌 MCP Server + HITL 盾
│   ├── forma-harness/         # [已删除 → forma-ax + forma-cli] 历史沙箱/治理规划
│   ├── forma-arch-lint/       # [已收敛 → forma-cli arch-lint] 依赖与 unsafe 门禁
│   ├── forma-test/            # [已收敛 → forma-cli test] 无头 DLP 矩阵测试
│   └── forma-cli/             # 统一无头优先 CLI（集成 hvigorw/hdc/SwiftPM/NDK 自动化编排）
└── docs/
    ├── research/              # 主流 UI 框架调研报告
    ├── architecture/          # 总体蓝图与四份专题规范
    └── adr/                   # 核心架构决策记录（ADR-001 ~ ADR-004）
```

---

## 5. AI-Native 闭环工作流与确定性门禁（压缩“验证税”）

FormaUI 将《AI 友好型开发框架特征》中的五大支柱与 `Constrain → Inform → Verify → Correct → Escalate` 闭环固化为日常工作流，确保编码 Agent **默认走正确路径、错在毫秒级内环、绝不把垃圾代码推给人类审查**：

1. **零幻觉发现（Discovery）**：每次 `forma install` 自动按锁文件聚合所有依赖包的 `SKILL.md` 与 `llms-api.md` 至 `.forma/llms-cache/`；官方文档站支持 `/llms.txt`、HTTP `Accept: text/markdown` 与 `/.well-known/skills/index.json`。
2. **受控编辑（ACI Inner Loop `< 2 s`）**：Agent 通过同源 `forma` CLI / MCP 编辑代码时，检索硬上限 `≤50` 条、读文件默认 `30` 行滑窗、编辑写入前自动触发前置语法与边界校验（失败即拒写并返回结构化 JSON + 修复指令）。
3. **垂直切片门禁（`forma check --mode diff --json`）**：`< 1.5 s` 仅扫描变更文件及 1 阶依赖闭包，零容忍新增跨切片违规与 `EI` 硬编码违例；存量债登记于抗行号漂移的棘轮基线。
4. **行为优先无头验证（`forma test --matrix-dlp=all --json`）**：在无显示器沙箱中基于 `VirtualClock` + `vello_cpu` 跑通三层校验——① 业务状态与交互契约行为测试、② **七套官方 DLP** × 四轴自适应（含一多 15 格断点、三折 9 态与 MateBook Fold 虚拟键盘）× `EI-01~08` 机器探针、③ 感知 SSIM 视觉与提示词注入对抗回归；失败输出 `<2,000 Tokens` 自愈包。
5. **熔断回滚与双 Agent 审查（Outer & Meta Loop）**：触发四维熔断器（25 步 / 120k Tokens / 3 次自愈 / 同错 2 次）立即按内核 `CheckpointId` / Git Worktree 回滚，并生成 1 页有界升级简报；PR 合并前由零共享上下文的 Reviewer Agent 独立复核；持续监测 **TRR、Pass@1、14 天 Churn、验证税（VT）、底座约束效应（HCE）与缺陷逃逸率（DER）** 六大指标，在元环迭代规则同时严防过约束。

---

## 6. 分阶段工程演进路线图（Phase 0 → Phase 4）

遵循 `Parallelize Last` 与“先跑通最小高置信闭环再扩张能力”的工程纪律，建议按五个里程碑稳步推进：

| 阶段 | 里程碑主题 | 核心交付物 | 退出验收门禁（Exit Gate） |
| :--- | :--- | :--- | :--- |
| **Phase 0** | **契约与脚手架奠基** | 初始化 Monorepo、`AGENTS.md`（≤3k 字符）、`forma-arch-lint`（`--mode diff`/`audit` + 棘轮基线）、CI 门禁与 `FormaBench-10` 种子任务集 | 架构分层依赖检查自动化上线，空壳单向依赖 100% 锁定 |
| **Phase 1** | **微内核与零抖动渲染闭环** | 完成 `forma-kernel`（Signals + SoA 保留树）、`Taffy`、`Parley/HarfBuzz`、`wgpu/Vello Sparse Strips` 与 `vello_cpu` Headless 后端 | 桌面冷启动 `<150 ms`、单窗空闲 `<25 MB`、120Hz 滚动零掉帧与零着色器编译抖动；Headless 毫秒截屏可用 |
| **Phase 2** | **双端设计语言、人体工学与同构 TS 宿主** | 上线 24 核心语义原语、四轴自适应引擎、首批两套桌面 DLP（`apple-hig-2026` + `windows-fluent2`）、OS Shell Bridge、`AccessKit`、`EI-01~08` 守卫与 QuickJS-NG `Forma-TS` 宿主 | 同一 10 行代码在 macOS/Windows 自动呈现真实原生菜单/材质/快捷键；热重载 `<80 ms`；`EI-01~08` 探针全绿 |
| **Phase 3** | **AI-Native 闭环（已收敛至 `forma-ax` + `forma-cli`）** | 交付应用内嵌 `forma-ax`（11 工具 MCP + `@eN` 快照 + HITL 盾 + `TransactionLog`/`AuditJournal`）、`forma-cli test --matrix-dlp` 无头矩阵引擎与 `arch-lint` 门禁（原 `forma-harness` 规划已归档） | 在无显示器 Linux 容器内，编码 Agent 端到端独立完成“建项→实现业务切片→通过 DLP+EI 行为测试→提交 PR”，对比无护栏底座验证 **HCE 正收益且验证税下降 ≥50%** |
| **Phase 4** | **移动端、鸿蒙全场景与开源生态发布** | 交付 `forma-shell-ios`（iOS 27）、`forma-shell-android`（Android 16/17 + 16KB 对齐）、`forma-shell-ohos`（`SurfaceHolder` + `ohos-rs` + `Desktop Extension Kit` + UDMF + `onContinue`）、补齐 `gnome-adwaita` / `android-m3-expressive` / `web-adaptive` / **`harmonyos-mobile`** / **`harmonyos-pc`** 全部 7 套官方 DLP，打通 MCP × HMAF 双协议投影与 `hvigorw`/`hdc` 无头 CI | 8 端 7 DLP 全覆盖，三大商店零 JIT / 16KB / `arm64-v8a` 门禁 100% 通过，第三方按 `forma-extension.toml` 可无痛发布插件与设计语言包 |

---

## 7. 下一步行动建议

当前已完成从竞品全景调研、理论基线对齐到总体架构、四份专题规范及四份核心 ADR 的完整全场景预编码设计。进入工程实现阶段建议立即执行：
1. **确认核心 ADR 拍板**：审阅 [`ADR-001`](../adr/ADR-001-microkernel-and-dual-isomorphic-languages.md)（Rust 微内核 + Forma-TS/Forma-Rust 双前端）、[`ADR-002`](../adr/ADR-002-semantic-primitives-and-platform-dlp.md)（语义原语 × DLP × 八大人体工学不变量）、[`ADR-003`](../adr/ADR-003-ai-native-harness-and-behavior-first-verification.md)（AI Harness 与行为优先门禁）与 [`ADR-004`](../adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md)（移动端零 JIT/16KB 合规与鸿蒙移动/PC 全场景架构）。
2. **启动 Phase 0 仓库初始化**：落盘项目根 `AGENTS.md`（≤3,000 字符）、Rust Cargo Workspace 分层骨架、`forma-arch-lint` 边界守卫脚本与 `forma-kernel` 最小 Signals + 保留树原型。

---

## 8. 当前实现状态对账（Wave 11A–23，2026-12-29）

截至 Waves 12–20 合入、Wave 21 P0/P1 整改、Wave 22（A1–A5，commit `0de5bcf` / `2b47a73`）与 Wave 23A/23B 收敛（commit `0fea54b` / `ceb80a3` / `dc3077d`，详见 [2026-12-29 批判性架构审查报告](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md)、[Wave 22 执行计划](../superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md) 与 [Wave 23 执行计划](../superpowers/plans/2026-12-29-wave-23-convergence-and-v1-lock.md)），核心组件的实际状态如下：

- **`UnifiedHostLoop<S, W>`**（`crates/forma-runtime/src/host.rs`）：模块与单元测试已存在，但**尚未接入生产宿主主循环**（暂不宣称已全面替代旧轮询路径）。
- **`CommandRegistry`**（`crates/forma-runtime/src/command.rs`）：作为控件、快捷键、`UiActionRegistry` 与多协议 MCP 投影的单一真相源；破坏性命令统一经 `HitlLedger::redeem` 强制人工放行。
- **`UiCommand`、`FoldedNode` 修饰符与 `FUIC` v2 / `FUEV` v2**（`crates/forma-runtime/src/ir.rs`）：收口为统一 `UiCommand`（零 `*V2`/`*V3` 公共 API），并通过 `forma codegen-ir --check` 校验 `Forma-TS` 与 Rust 常量一致性。Wave 22B 已补齐全部 **10 个** `FoldedNode` 修饰符字段（`opacity`、`z_index`、`content_clamp_ch`、`cursor`、`focusable`、`focus_order`、`ax_live`、`transitions`、`when_state`、`agent_actions`）的运行时写入、替换与卸载清理。
- **`crates/forma-ax/src/genui.rs`（A2UI 1.0 编译器）**：已在 Wave 22B 重建（`TrustCatalog`、递归 default-deny 校验、`EI-08` 交互角色/非空名检查及 `EI-07` `HitlLedger` 审批门控）；`apps/forma-inspect/src/ui/log_pane.rs` 在 `feature = "mcp"` 下直接复用该模块。
- **未落地项诚实标注**：`ErrorBoundary` 与 `Resource<T>` 当前**不在** `crates/` 实现树中，切勿视为已上线生产能力。
- **`EI-05` / `EI-07` 覆盖状态**：`crates/forma-ax/src/audit.rs::audit_with` 已落实真实运行时检查——`EI-05` 检测 `reduced_motion && motion_active`，`EI-07` 检测 `ActionIntent::Destructive` 节点缺少交互 `Role` 或非空 `AccessibleName`，并结合 `CommandRegistry::invoke_with_ledger`、`A2uiCompiler` HITL 门控、`Modifier` 快捷键守卫与 `AutoForm` 破坏性确认。
- **Linux Wayland 后端与 `bindings/forma-uniffi` 隔离**：`crates/forma-platform/src/linux/wayland.rs` 已切换为零 `unsafe` 的官方 `wayland-client 0.31` + `wayland-protocols 0.32`（移除 `linux/ffi.rs` 中手写 `wayland_ffi`），并在 Wave 23A（`0fea54b`）拆分为 `crates/forma-platform/src/linux/wayland/{mod,state,wire,tests}.rs`（`772` / `766` / `1,105` / `722` 行；`0` `unsafe`、`0` 生产 `unwrap`/`expect`）。`bindings/forma-uniffi` 已按 Wave 22 A5 隔离为独立 `[workspace]`（附 `bindings/forma-uniffi/NOTICE`，根 `Cargo.lock` 含 `0` 条 `uniffi` 依赖，共 6 个独立 manifest 由 `arch-lint` 与 CI 校验），Wave 23A 通过有界 `HistoricalNodeIds` FIFO 缓存（`MAX_HISTORICAL_NODE_IDS = 4096`）与循环安全 `RemoveSubtree` 快照修复 `resolve_event` generation-0 `CommandNodeId` 碰撞（`29/0`；留存 ABI 说明：`apply_fuic` 在 root 为 `None` 时返回 `Ok(0)`，`UiEvent` 携带 `CommandNodeId` 而非 `NodeId`）。
- **Wave 23 `v1.0` 契约锁定与 HarmonyOS AppSpawn 实测**：`forma-design` 统一 `std`/`no_std` `builtin_specs() -> Vec<PackSpec>` 与 `pack_spec(&str) -> Option<PackSpec>`（`std` 下内部 `OnceLock` 缓存，净 `-8` 生产 LOC，`--no-default-features` 构建 exit `0`；`platform.rs` 测试模块缺 `use alloc::format;`）；`ADR-025` 已锁定为 **`Accepted (v1.0 Locked — Wave 23)`**，`tests/parity/tests/v1_contract_freeze.rs` 加强至 **`8/8`**。Wave 23B（`ceb80a3`，`dc3077d` 加固）新增 `scripts/test-ohos-hap.sh`（含 `--bundle` 正则校验与 `grep -F`）与由非默认 `ohos-selftest = []` 严格门控的 `harmonyos::ffi::forma_ohos_run_ffi_selftest`（`catch_unwind(...).unwrap_or(-2)`，默认 OHOS release `cdylib` 经 `llvm-nm -D` 确认为 `0` 个符号），在 `Mate 90 Pro`（API `26`）AppSpawn `o:r:normal_hap:s0:...` 内复测 `DLSYM_SUMMARY ok=3/3` 与 `FORMA_TEST_RESULT passed=22 failed=0 exec_rc=127 sym_ok=3/3`（`normal_hap` SELinux 拦截 `execve` `errno=13`；VM/模拟器不等于真机签收）。独立审查（`7e32a878`）已 `APPROVE`，Wave 23C 最终双门禁（`bash scripts/gate.sh` + Podman Linux + Ubuntu `wayland-0` smoke）**待跑**。
- **15 命令 `forma-cli`**：命令表提供 `mcp`、`attach`、`inspect`、`audit`、`capture`、`bench`、`arch-lint`、`size-report`、`new`、`dev`、`add`、`test`、`codegen-ir`、`bake-font`、`export-ohos-intents`。
- **外置 `recipes/` 与 Live DX Workbench**：根级 `recipes/` 托管 **8 份**可弹射 Tier-3 配方（`settings-shell`、`crud-table`、`ai-chat-stream`、`auth-form`、`master-detail`、`dashboard-kpi`、`charts`、`markdown`）；`examples/forma-workbench` 基于 `CORE_WIDGET_META`（7 项）提供 `31` 个 Stories（`24` 精选 + `7` 元数据派生），详见 [COMPONENT-EXPLORER.md](../design/COMPONENT-EXPLORER.md)。
