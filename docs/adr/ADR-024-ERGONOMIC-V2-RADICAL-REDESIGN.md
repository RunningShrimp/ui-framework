# ADR-024：FormaUI v2 激进式人体工学与高自由度架构重构

> **状态**：Accepted（已签核，进入 Wave 11A 实施规划） · **日期**：2026-12-27  
> **设计分支**：`design/dx-v2-ergonomic-architecture`（基于 `00dd255` + Wave 10 `ADR-023`）  
> **关联决策**：[ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](./ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-021](./ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md) · [ADR-022](./ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md) · [ADR-023](./ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md)  
> **配套规格**：[SDD v2 总览](../sdd/v2/README.md) · [Wave 11 实施路线图](../sdd/v2/IMPLEMENTATION-ROADMAP.md) · [`SPEC-V2-01`–`05`](../sdd/v2/README.md#1-规格矩阵)

---

## 1. 背景与决策驱动（Context & Problem Statement）

在完成 `ADR-018`（23 → 11 核心 crate 单向 DAG）与 Wave 8–10（组件底座、嵌入式条带渲染、响应式/Reactor/ComputePool/增量高亮）后，全仓审计暴露出两类结构性问题：

1. **「引擎无车」孤岛综合征**：多项高价值基础设施已实现却在生产主路径处于 0 调用方或失效状态——Wave 10 `Reactor` / `ComputePool` / 持久化 `IncrementalHighlighter`、`FrameEngine::push_overlay` / `DragSession` / `VirtualWindowState`、`PresentTarget` 场景直通 GPU 路径、`forma-ax` Live MCP 实时挂载均未闭环。
2. **开发者体验割裂与组件膨胀**：
   - `Forma-Rust` 计数器示例因 `Scope<'g>` + 字符串 `action_prefix` 需要 **102 LOC** 胶水代码；
   - `widgets/` 含 **53 处**（Wave 10 为 **54 处**）硬编码 `DefaultPack.tokens()`，直接绕过 Dark/HighContrast/DTCG 主题；
   - `Forma-Rust` / `Forma-TS` / `Forma-UniFFI` 存在 **4 处已证实的静默数据丢失漂移**（`ir.rs` 丢弃 `AxStates` bits `8..=13`、`NodePropPatch` 漏传圆角/边框/阴影、`forma.js` 仅覆盖 `17/27` `Role` 且颜色 `% 8` 截断、UniFFI 仅 `10/13` 颜色且每次更新全量卸载重挂）；
   - `forma-cli` 的 `mcp`/`inspect`/`audit`/`capture` 仍硬编码 `SceneKind::{Demo, List}`，无法挂载真实用户应用，也缺少 `new`/`dev`/`add`/`test --matrix-dlp`。

本决策在**不突破 `ADR-018` 硬边界**的前提下，通过一次**允许激进破坏性 API 重构**的 v2 升级，同时实现「**L1 一站式低门槛（Pit of Success）**」与「**L2–L5 渐进式自由定制（Escape Hatches）**」。

---

## 2. 备选方案评估（Considered Options）

| 维度 | 方案 A：渐进兼容增量打补丁 | 方案 B：拆分更多核心 Crate（11 → 16） | **方案 C（采纳）：11 Crate 边界内激进破坏性重构（SDD v2）** |
| :--- | :--- | :--- | :--- |
| 消除代码孤岛与重复 | 差（必须长期保留旧轮询/旧 IR v1/旧 `action_prefix` 双轨） | 中（新增跨包胶水与循环风险） | **彻底（单宿主循环、单 `CommandRegistry`、单 `ir_schema.rs`、删旧路径）** |
| `ADR-017` 净代码量 | 持续膨胀 | 增加包装层与 Cargo 维护税 | **主战场 `widgets/` −44%~46%、DSL/IR/桥接大幅瘦身、全仓净精简** |
| `ADR-018` 边界合规 | 合规 | **违反**（突破 11 核心 crate 锁定） | **严格合规（L0–L4 DAG、0 新核心 crate、0 新外依、0 新 `unsafe`）** |
| 开发者迁移成本 | 低（但双轨心智负担高） | 中高 | 一次性破坏性升级（通过 `SPEC-V2-01..05` 与 Wave 11A–11E 原子落地） |

---

## 3. 核心架构决策（Decision）

### 3.1 坚守全部 `ADR-018` / `ADR-017` 硬不变量

1. 核心 `crates/` 严格锁定 **11**，**0 新增核心 crate**。
2. **0 新增外部依赖**（`forma-kernel` 与 `forma-design` 维持 0 外依 + `no_std + alloc`；`forma-cli` 采用 `recipe.json` 复用既有 `serde_json`，`forma dev` 监听采用零外依 mtime 轮询）。
3. **0 新增 `unsafe`**，库代码 **0 `unwrap`/`expect`**，统一 `forma_kernel::FormaError`。
4. **扁平 Rust API**：公开 API **禁止 `<'a>` 借用生命周期与借用迭代器**；`NodeId` 为 `Copy` 代际句柄，响应式句柄保持 `Clone` 非 `Copy`（`ADR-013`）。
5. 帧循环常数与护栏不变：`MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、P3→帧末禁写 Signal 与禁增删节点、`EI-01..08` 不可绕过。

### 3.2 八项支柱性破坏性设计决议

1. **统一事件驱动宿主循环（`SPEC-V2-01`）**：删除 `ShellRuntime`、`native::FrameScheduler`、`AppRunner` 独立轮询与各示例 `POLL_INTERVAL`/`sleep`，收敛为单一 `UnifiedHostLoop<S, W>`，将 Wave 10 `Reactor` 与 `ComputeBridge::drain_budgeted` 正式接入 `FrameEngine` P0/P1；`PresentTarget` 切换为 `PresentFrame::{SceneDirect(Arc<RecordedSceneFrame>), CpuPixels}` 解除 GPU 直通阻塞。
2. **作用域环境 `EnvironmentScope` 与 `NodeTable<T>` / `NodeStateStore`（`SPEC-V2-01`）**：在 `forma-kernel` 新增 `EnvKey<T>`、`EnvironmentScope`（挂载 `Owner` 树、零 `<'a>` 借用、随 `Owner::dispose()` 回收）、代际稠密表 `NodeTable<T>`（替换 26 个 `BTreeMap<NodeId, _>`）与 `NodeStateKey<T>`；在 `forma-runtime` 新增 `NodeStateStore` 与五态防竞态 `Resource<T>`。
3. **统一命令真相源 `CommandRegistry`（`SPEC-V2-01`）**：在 `forma-kernel::command` 定义 `CommandId(u64)`、`KeyChord`、`CommandSpec`、`CommandRegistry`，单一来源投影至 UI 控件、OS 菜单（只读 `CommandTree` DTO）、`CommandPalette`、快捷键响应链与 `forma-ax` Live MCP；删除 `forma-ax/src/actions.rs` 重复注册表。
4. **正交 `Modifier` 管线与零生命周期 DSL v2（`SPEC-V2-02`）**：以纯数据 `ViewContext` + `Modifier` 值链 + `ViewModifier` 替换 `Scope<'g>`、字符串 `action_prefix` 与 32 个重复控件字段（计数器示例 **102 → 14 LOC，−86%**）。左到右由外向内 `LayerCursor` 折叠保证 `padding → background` 顺序语义且 `≤ 1` 绘制层零包裹节点。
5. **单源 `UiCommand` IR v2 与三端真对拍（`SPEC-V2-02`）**：以 `forma-runtime/src/ir_schema.rs` + `forma codegen-ir --check` 为唯一真源生成 `FUIC` v2、`generated_ir.js` / `.d.ts` 与 UniFFI 校验，闭环全部 27 `Role` / 13 `ColorRole` / 14 位 `AxStates` / 12 `Key` / 边框圆角阴影与 `TextRole`/`PartId`/`IconId` 稳定 `u16` 判别码；Web 端 WASM 直连 `submit_fuic_v2` 剔除 `rquickjs`；UniFFI 升级为 `sync_tree` 增量键控 diff + `FfiActionHandler`。
6. **复合组件、双模状态、命名插槽与 DTCG 2025.10（`SPEC-V2-03`）**：清除 `widgets/` 全部 53（Wave 10: 54）处 `DefaultPack.tokens()` 硬编码（主题解析统一延迟至 `mount()` / `UiCommandExecutorV2` / 绘制期）；引入 `Controllable<T>`（17 个无头 FSM 自动非受控托管 + 无缝受控切换）、`Slot`、`PartId`、`CompoundWidget`；打通 `overlay_stack` / `DragSession` / `VirtualWindowState` / `IncrementalHighlighter` 四大孤岛；升级 `forma-design` 支持 DTCG 2025.10（`oklch`/`display-p3` + 复合 token + `ExtendedColors.info`）、7 档 `TextRole` 与零外依 24×24 `IconRegistry`。
7. **Schema 驱动表单、声明式动效、手势代数与五级逃生舱（`SPEC-V2-04`）**：单一 `FormSchema`/`FieldSchema` 一源四出（`AutoForm`、同步/异步校验 + `AxRelation::ErrorMessage`、Draft 2020-12 JSON Schema、无头 `FormController`）；将 3 份分裂弹簧定义收敛至 `forma-kernel`；以 `GestureArena`（`Tap`/`DoubleTap`/`LongPress`/`Drag`/`Pinch`/`Pan`/`EdgeSwipe` + `Exclusive`/`Simultaneous`/`Sequence`）取代独立 `DragSession`；固化 L1–L5 × `EI-01..08` 执行矩阵与 `forma-runtime::CustomPaint` / `forma-layout::CustomLayout`。
8. **一站式 CLI、Open Code 配方、Live Workbench 与零 iframe A2UI 1.0（`SPEC-V2-05`）**：`forma-cli` 由 6 → **12** 命令（`mcp`、`inspect`、`audit`、`capture`、`bench`、`arch-lint`、`size-report`、`new`、`dev`、`add`、`test --matrix-dlp`、`codegen-ir`），引入 `AttachProtocol` 彻底取代 `SceneKind::{Demo, List}`；推出外置 `recipes/`（6 款可弹射 Tier-3 源码配方，`recipe.json` 零新外依）；在 `forma-design::meta` 引入 `ComponentMeta` 驱动 Workbench、文档与 `.forma/llms-cache/`；`forma-ax` 通过 `Reactor::create_async_signal` + 有界通道挂载 `UnifiedHostLoop`，并内置受默认拒绝 `TrustCatalog` 与 `HitlLedger` 保护的零 iframe `A2uiCompiler`（将 `EI-07` 从 `Exempted` 升为 `Implemented`）。

---

## 4. 净代码量预算（诚实去重口径）

各子规范对重叠模块（如 `widgets/`、`ir.rs`、`forma-ax`）分别给出了局部估算；按 **crate 维度去重汇总**后的目标范围（相对 `00dd255` + Wave 10 基线）：

| Crate / 区域 | 基线非测试/源码规模 | v2 净变化估算 | 主要驱动 |
| --- | ---: | ---: | --- |
| `forma-kernel` | 4,648 prod | +598 | `table`、`env`、`command`、规范弹簧、`AxRelation`、`pointer_id` |
| `forma-layout` | 743 prod | +90 | `CustomLayout` + `NodeTable` 切换 |
| `forma-design` | 8,493 src（+Wave 10 `responsive`） | +1,177 | `color`、`icons`、`dtcg`、`typography`、`PartId`、`schema`、`meta`（扣除重复弹簧 −88） |
| `forma-runtime` | ~16,586 prod | −1,931 | 删三套宿主循环与 26 `BTreeMap`、收编 Reactor/Compute、简 `ir.rs`，增 `resource`/`state_store`/`TransitionRuntime`/`GestureArena`/`attach` |
| `forma-rust-dsl` | ~13,988 prod | **−6,058** | `view`/`mount`/`scope`/`primitives` 精简（−2,069）+ `widgets/` 合并（−4,388~−4,953），增 `form`/`auto_form`（+440） |
| `forma-platform` | ~7,665 prod | ~0（局部重构） | `wasm32` 增 `submit_fuic_v2`/`drain_events_v2`，删轮询常量 |
| `forma-runtime-ts` | ~2,522 prod | −1,033 | 删旧 JSON 桥接/`pollActions`，瘦身 `ReactiveBridge`，增热重载快照 |
| `forma-ax` | ~7,928 prod（另含 3,585 内联测） | +1,065 prod | 增 `live`/`a2ui`/SSE/`AxRelation`/`EI-08` 审计；移出内联测试至 `tests/` 并删重复 `actions.rs` |
| `forma-cli` | 3,218（含 Wave 10 `size_report`） | +1,200 | `new`/`dev`/`add`/`test --matrix-dlp`/`attach`/`codegen-ir`，删 `SceneKind` |
| **11 核心 Crate 净变化** | — | **约 −4,892 LOC（核心显著瘦身）** | **消灭全部 6 大代码孤岛与 4 处静默端到端漂移（`prod-only` 口径）** |
| `packages/forma-ts`（外置 JS 包） | ~935 src | −265 | 生成 `generated_ir.js`/`.d.ts`，删手写枚举表与旧 JSON 路径 |
| `bindings/forma-uniffi` | 1,468（types+session） | −88 | 增量 `sync_tree` + `FfiActionHandler` |
| `examples/forma-workbench` + 轮询循环 | ~9,138 | −2,148 | 删手写 `catalog` 重复样例、轮询循环，迁移 10 `kits` → 外置 `recipes/` |
| 外置 `recipes/`（非核心 crate） | 0 | +2,400 | 6 款可弹射源码配方 + 行为测试 + `SKILL.md` |

> *注：本表为架构设计期保守估算，Wave 11A–11E 每一波次合入时须以 `wc -l` / `tokei` 实测为准，遵循只降不盲涨原则。*

---

## 5. 跨规范关键裁决（消除全部张力）

| 议题 | 最终单一真相源（SSOT）裁决 |
| :--- | :--- |
| `NodeStateKey<T>` vs `NodeStateStore` | `NodeStateKey<T>`（~20 LOC）下沉 **`forma-kernel::table`**（L0）；`NodeStateStore` 留 **`forma-runtime`**（L3），直接按 `NodeId` 索引（键控重排由 `UiCommandExecutorV2` 保留原 `NodeId`） |
| `CommandId(u64)` / `KeyChord` | 统一归 **`forma-kernel::command`**（L0），严禁在 L3/L4 重复定义 |
| `SpringSpec` / `Springs` / `MotionPhysicsTable` | 统一归 **`forma-kernel`**（L0），`forma-design::motion` 重导出 |
| `CustomPaint::{Static, Dynamic}` | 统一归 **`forma-runtime`**（L3），`forma-rust-dsl` 重导出、`forma-runtime-ts` 镜像 |
| 主题/RGBA 解析时机 | 严禁在控件 `to_element()` 传 `&ResolvedBrand`；统一在 `mount()` / `UiCommandExecutorV2` / 绘制期从 `EnvironmentScope` 解析 |
| `PresentFrame::SceneDirect` 所有权 | `PresentFrame::SceneDirect(Arc<RecordedSceneFrame>)`，兼容异步 GPU 提交队列 |
| `Modifier` × `PartStyle` 合并顺序 | `PartStyleDelegate::resolve_part` → `PartOverride::Style` → `PartOverride::Modifier` → `EI-01..08` 强制护栏 |
| `forma-ax` Live MCP 唤醒 | `Reactor::create_async_signal` + 有界命令通道，在 P0/P1 同步执行；禁止跨帧持有 `AxContext<'a>` |
| `recipe.json` 与 `forma dev` 监听 | 零新外依优先：`recipe.json`（既有 `serde_json`）+ 200ms mtime 轮询；仅在真实痛点验证后再走 `DEPENDENCY-REGISTRY.md` 评估 `toml`/`notify` |
| `EI-06` / `EI-07` 审计口径 | `EI-07` 升为 **`Implemented`**（`CommandRegistry` + `TrustCatalog` + `HitlLedger`）；`EI-06` 圆角同心钳制在 `Modifier` 实现，安全区无头检查暂保留 `Exempted` |

---

## 6. 风险、后果与迁移前提

- **破坏性影响**：变更 `forma-kernel`、`forma-runtime`、`forma-rust-dsl`、`forma-runtime-ts`、`bindings/forma-uniffi` 与 `forma-cli` 公共 API，须在独立特性分支按 Wave 11A → 11E 顺序合入，每波次独立过 `fmt + clippy -D warnings + cargo test --workspace + arch-lint + no_std` 门禁。
- **前置前提**：实施 Wave 11A 前须先拍板 `main` 工作区中尚未提交的 Wave 10（`ADR-023`）变更合入基线，避免设计分支与 `main` 分叉冲突。
- **签署后需同步更新的活规范**：`AGENTS.md`（若命令列表或红线表述调整）、`docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`、`docs/design/COMPONENT-EXPLORER.md`、`docs/sdd/README.md`。
