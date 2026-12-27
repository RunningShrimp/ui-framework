# FormaUI SDD v2 — 开发者人体工学与高自由度架构规格总览

> **状态**：Approved（已随 ADR-024 签核） · **日期**：2026-12-27  
> **设计分支**：`design/dx-v2-ergonomic-architecture`（Worktree：`.forma/worktrees/dx-v2-redesign`）  
> **上游决策**：[ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-023](../../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md)

本目录定义 FormaUI v2 激进式重构的完整可执行规格集合。设计核心原则为：**渐进式披露（Progressive Disclosure）× 分层逃生舱（Gradual Lowering）× 零孤岛闭环（No Engine Without a Car）**——让 70% 常规业务一站式 10–15 行写出跨端原生界面，同时让 30% 深度定制需求在 L2–L5 平滑接管而不撞墙、不改内核。

---

## 1. 规格矩阵

| 规格文档 | 核心职责 | 归属 Crate | 净 LOC 估算（局部） |
| --- | --- | --- | ---: |
| [SPEC-V2-01](./SPEC-V2-01-KERNEL-ENVIRONMENT-AND-UNIFIED-HOST.md) | `UnifiedHostLoop`、Scoped `Environment`、`CommandRegistry`、`Resource<T>`、`NodeTable<T>` / `NodeStateStore` | `forma-kernel` (L0)、`forma-runtime` (L3) | ≈ −1,450 |
| [SPEC-V2-02](./SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md) | 零 `<'a>` DSL v2、正交 `Modifier` 管线、`ir_schema.rs` / `FUIC` v2 / Web 原生 TS / 增量 UniFFI | `forma-runtime`、`forma-rust-dsl`、`forma-runtime-ts`、`forma-platform`、`forma-uniffi` | ≈ −6,326 |
| [SPEC-V2-03](./SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md) | 消除 `DefaultPack.tokens()`、`Controllable<T>`、复合组件/插槽/`PartId`、四大孤岛接线、DTCG 2025.10 / 7 档 `TextRole` / `IconRegistry` | `forma-design` (L2)、`forma-rust-dsl/src/widgets` (L3) | ≈ −3,663（vs Wave 10: −4,228） |
| [SPEC-V2-04](./SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md) | `FormSchema` 一源四出、弹簧统一与声明式动效、`GestureArena` 组合手势、L1–L5 逃生舱矩阵 | `forma-kernel`、`forma-layout`、`forma-design`、`forma-runtime`、`forma-rust-dsl` | ≈ +1,354 |
| [SPEC-V2-05](./SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md) | `forma add` 可弹射配方、12 命令 CLI + `AttachProtocol`、Live Workbench + `ComponentMeta`、Live MCP + 零 iframe A2UI 1.0 | `forma-design`、`forma-ax` (L4)、`forma-cli` (L4)、`recipes/` | ≈ +2,282（核心） |
| [IMPLEMENTATION-ROADMAP.md](./IMPLEMENTATION-ROADMAP.md) | Wave 11A–11E 依赖 DAG、先删后增原子任务、退出门禁与回退点 | 全仓统筹 | — |

> *注：局部表格存在重叠模块（如 `widgets/`、`ir.rs`）；去重后的全仓净 LOC 口径见 [ADR-024 §4](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md#4-净代码量预算诚实去重口径)（11 核心 crate `prod-only` 约 **−4,892 LOC**）。*

---

## 2. 五级逃生舱梯度（L1 → L5）

| 层级 | 适用占比 | 开发者直接使用的原语 | 自动继承的不变量 | 详设出处 |
| :---: | :---: | --- | --- | --- |
| **L1 一站式默认** | ~70% | `AppScaffold` + 非受控 `Controllable<T>` Tier-2 控件 + `AutoForm` + `Command` + `forma add` 配方 | 7 套 DLP、四轴自适应、全键盘、AccessKit、Live MCP、`EI-01..08` 全自动 | `V2-01` / `03` / `04` / `05` |
| **L2 样式与槽位定制** | ~20% | DTCG 2025.10 `BrandOverlay` + 正交 `Modifier` 链 + 命名 `Slot` + `PartOverride` + `EnvironmentScope` | 全部行为 FSM、焦点、语义、`APCA Lc >= 75`、热区与动效降级 | `V2-01` / `02` / `03` |
| **L3 无头行为接管** | ~7% | `forma-design::state`（17 FSM）+ `FormController` + `Binding<T>` / `SignalHandle<T>` + `Resource<T>` + 自定义 `View` | 键盘语义、状态约束、防重入（`<=64`）、防竞态 `epoch`、`AxRelation` | `V2-01` / `03` / `04` |
| **L4 自绘与自定义布局** | ~2% | `CustomPaint::{Static, Dynamic}` + `SceneItem` + `SpringSpec` + `GestureArena` + `CustomLayout` | 120Hz 脏区裁剪、P3 禁写守卫、`EI-05` 减动、`EI-08` 替代交互审计、`vello_cpu` 无头截图 | `V2-04` |
| **L5 内核与平台扩展** | ~1% | 编译期 Trait：`DesignLanguagePack` / `StylePackage` / `RenderBackend` / `OsShellBridge` | 微内核帧循环、故障隔离与确定性测试管线（**不做**动态插件 VM） | `ADR-018` / `V2-04` |

---

## 3. 统一核心契约与归属图（Single Source of Truth）

```mermaid
flowchart TD
    L0["L0 forma-kernel (no_std, 0 ext)\nNodeTable · NodeStateKey · EnvKey · EnvironmentScope\nCommandId · KeyChord · CommandSpec · CommandRegistry\nSpringSpec · Springs · MotionPhysicsTable · AxRelation · pointer_id"]
    L1L["L1 forma-layout\nCustomLayout · ChildPlacement"]
    L1T["L1 forma-text\nIncrementalHighlighter · TextRole"]
    L1R["L1 forma-render\nSceneItem · CpuBackend · GPU"]
    L2["L2 forma-design (no_std, 0 ext)\nDTCG 2025.10 · ExtendedColors.info · 7-tier TextRole\nIconRegistry · PartId · PartStyle · PaintTokens\nFormSchema · FieldSchema · ComponentMeta · 17 FSMs"]
    L3RT["L3 forma-runtime\nUnifiedHostLoop · PresentFrame::SceneDirect(Arc)\nNodeStateStore · Resource · GestureArena · TransitionRuntime\nModifier · UiCommandV2 · ir_schema · CustomPaint · attach"]
    L3DSL["L3 forma-rust-dsl\nView · ViewContext · SignalHandle/Binding · MountedApp\nControllable · Slot · PartOverride · CompoundWidget\nFormController · AutoForm · 16+1-file widgets/"]
    L3TS["L3 forma-runtime-ts & forma-platform\nQuickJS (native) / WASM FUIC v2 (web)\nHot-reload SignalSnapshot"]
    L4AX["L4 forma-ax\nLiveAx · A2uiCompiler · TrustCatalog\nMCP resources/SSE · HitlLedger · EI-01..08 Audit"]
    L4CLI["L4 forma-cli (12 cmds)\nnew · dev · add · test --matrix-dlp · codegen-ir\nattach (mcp/inspect/audit/capture) · bench · arch-lint · size-report"]

    L0 --> L1L & L1T & L1R & L2
    L1L & L1T & L2 & L0 --> L3RT
    L3RT & L2 & L0 --> L3DSL & L3TS
    L3RT & L3DSL & L2 & L1R & L0 --> L4AX
    L4AX & L3DSL & L3RT & L2 --> L4CLI
```

| 核心符号 | 唯一归属 Crate | 关键设计约束 |
| --- | --- | --- |
| `NodeTable<T>`, `NodeStateKey<T>` | `forma-kernel::table` (L0) | 代际 O(1) 稠密表，卸载零泄漏 |
| `EnvKey<T>`, `EnvironmentScope` | `forma-kernel::env` (L0) | 挂于 `Owner`，零 `<'a>`，`dispose()` 自动清理 |
| `CommandId(u64)`, `KeyChord`, `CommandRegistry` | `forma-kernel::command` (L0) | 控件/菜单/Palette/快捷键/MCP 单一真源；`CommandTree` 仅作只读输出 DTO |
| `SpringSpec`, `Springs`, `MotionPhysicsTable`, `AxRelation` | `forma-kernel` (L0) | 消除 3 份分裂弹簧；`AxStates::INVALID` 关联错误节点 |
| `CustomLayout`, `ChildPlacement` | `forma-layout::custom` (L1) | 纯 P3 安全 `measure`/`arrange`，NaN 钳制 |
| `PartId`, `PartStyle`, `IconId`, `IconRegistry`, `TextRole`(7档), `FormSchema`, `ComponentMeta` | `forma-design` (L2) | `no_std + alloc`、0 外依；`ir_schema` 锁定稳定 `u16` 线编码 |
| `UnifiedHostLoop<S, W>`, `PresentFrame`, `NodeStateStore`, `Resource<T>` | `forma-runtime` (L3) | 唯一宿主循环、P0/P1 异步提交、`SceneDirect(Arc<...>)` |
| `Modifier`, `ModifierOp`, `UiCommandV2`, `ir_schema`, `GestureArena`, `TransitionRuntime`, `CustomPaint` | `forma-runtime` (L3) | 纯数据可序列化、无借用、顺序敏感折叠 |
| `View`, `ViewContext`, `SignalHandle<T>` (`pub type Binding<T>`), `Controllable<T>`, `FormController`, `AutoForm` | `forma-rust-dsl` (L3) | 零 `<'a>`，`SignalHandle`/`Binding` 为 `Clone` 非 `Copy`（`ADR-013`） |
| `AttachProtocol`, `AttachTarget`, `RecipeManifest` (`recipe.json`) | `forma-cli` / `forma-ax` (L4) | 回环鉴权、`0600` Unix socket、零新外依 |
| `A2uiCompiler`, `TrustCatalog`, `LiveAxConfig` | `forma-ax` (L4) | 默认拒绝白名单、零 iframe 编译至 `UiCommandV2`、闭环 `EI-07` |

---

## 4. 重大破坏性变更与删除总表

1. **宿主与调度**：删除 `ShellRuntime<S>` 独立泵循环、`native::FrameScheduler`、`AppRunner<H>` 独立循环、各端 `POLL_INTERVAL` + `sleep` 轮询、`PresentTarget::present(&PixelBuffer)` 单态接口。
2. **内核与运行时存储**：替换 `forma-runtime` 内 26 个 `BTreeMap<NodeId, _>` 侧表；修复 `TableCounts` 遗漏的 4 张视觉表；删除 `forma-kernel::extension::MotionPhysicsTable` 单字段桩与 `forma-runtime::motion::{Spring, EnterFade}` 重复实现；合并独立 `InputRouter.drag_state` 至 `GestureArena`。
3. **DSL 与 IR 传输**：删除 `Scope<'g>`、`MountDraft<'a>`、字符串 `action_prefix` / `ActionRef` / `bind()`、`mount_with_style` 分裂、`Element`/`Button`/`Input` 等 32 个重复字段、`FUIC` v1、`NodePropPatch`、旧 JSON JS 桥接（`createNode`/`pollActions`）、手写 `forma.js` 枚举表、UniFFI 全量卸载重挂、`wasm32` 内嵌 `rquickjs`。
4. **组件与设计系统**：删除 `widgets/` 全部 53（Wave 10: 54）处 `DefaultPack.tokens()` 硬编码、`checkmark_item`/`checkmark_polygon` 重复实现、ASCII 占位符（`"v"`/`">"`/`"×"`）、`BadgeTone::palette()` 硬编码 RGB、`resolution.rs` 的 `INFO_LIGHT`/`INFO_DARK`、`ModalDialog::open_on()` 绕过浮层栈路径。
5. **CLI、Workbench 与 AX**：删除 `SceneKind::{Demo, List}` 合成演示场景、HTTP MCP 每请求新建丢弃引擎 Bug、`inspect --diff` 伪变异、`AuditLog::records_for<'a>` 借用迭代器、`forma-ax/src/actions.rs` 重复注册表、`server.rs` 中 3,585 行内联测试迁至 `tests/`、Workbench 手写重复 `catalog.rs` 片段。

---

## 5. 架构红线核对清单

- [x] 核心 `crates/` 严格保持 **11**（0 新增）
- [x] `forma-kernel` (L0) 与 `forma-design` (L2) 保持 **0 外部依赖 + `no_std + alloc`**
- [x] 全仓 **0 新增外部依赖**（`recipe.json` 复用 `serde_json`；`forma dev` 监听采用零依赖 mtime 轮询）
- [x] 全仓 `unsafe_code = deny`（仅保留现有 FFI / GPU 单点），库代码 **0 `unwrap`/`expect`**
- [x] 公开 Rust API **0 `<'a>` 借用生命周期**；`NodeId` `Copy`；响应式句柄 `Clone` 非 `Copy`
- [x] 帧循环常量（`64` / `4` / `4.0dp`）、P3→帧末写禁令、交互节点 `Role` + 非空 `AccessibleName`、`EI-01..08` 完整保留
