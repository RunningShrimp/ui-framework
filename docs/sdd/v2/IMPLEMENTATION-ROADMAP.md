# FormaUI v2（Wave 11A–11E）分波实施路线图

> **状态**：Draft（设计定稿，待签核后进入 `writing-plans` / 实施） · **日期**：2026-12-27  
> **上游依据**：[ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [SDD v2 总览](./README.md)

每一波次遵循 **Red → 删除旧冗余 → 最小原子实现 → Green（全门禁）→ 独立回退点** 原则，严格按 L0 → L4 依赖顺序推进，确保任何单一波次结束时工作区始终处于可编译、全绿、可回退状态。

> **前置条件（Wave 11-0，已完成）**：Wave 10（[ADR-023](../../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md)）改动已合入 `main`（`6d089c4`），设计分支 `design/dx-v2-ergonomic-architecture` 已 rebase 至 `6d089c4`。

---

## 1. 波次依赖 DAG

```mermaid
flowchart LR
    W0["Wave 11-0\n合入 Wave 10 基线"] --> W11A["Wave 11A\nL0 内核纯化与 L2 设计底座"]
    W11A --> W11B["Wave 11B\nL3 统一宿主 / 状态库 / 手势动效 / IR v2"]
    W11B --> W11C["Wave 11C\nL3 DSL v2 / 复合组件 / 四孤岛闭环 / 表单"]
    W11B --> W11D["Wave 11D\nL3 三端真对拍 (TS Web / UniFFI)"]
    W11C --> W11E["Wave 11E\nL4 Live AX / A2UI 1.0 / CLI / Recipes / Workbench"]
    W11D --> W11E
```

---

## 2. 分波执行包与验收门禁

### Wave 11A — L0 内核底座 + L1 `CustomLayout` + L2 设计系统升级
- **对应规格**：`SPEC-V2-01`（部分）、`SPEC-V2-03`（`forma-design`）、`SPEC-V2-04`（`forma-kernel` / `forma-layout` / `forma-design`）、`SPEC-V2-05`（`meta.rs`）
- **核心任务（先删后增）**：
  1. `forma-kernel`：删除单字段 `MotionPhysicsTable` 桩；新增 `table.rs`（`NodeTable<T>`、`NodeStateKey<T>`）、`env.rs`（`EnvKey<T>`、`EnvironmentScope`、标准内置键）、`command.rs`（`CommandId`、`KeyChord`、`CommandSpec`、`CommandRegistry`）、规范 `SpringSpec`/`Springs`/`MotionPhysicsTable`、`AxRelation`、`pointer_id: u32`。
  2. `forma-layout`：新增 `custom.rs`（`CustomLayout`、`ChildPlacement`），迁移 `StyleTable`/`LayoutCacheTable` 至 `NodeTable<T>`。
  3. `forma-design`：删除 `checkmark_polygon` 重复实现、`INFO_LIGHT`/`INFO_DARK` 硬编码与重复弹簧定义；新增 `color.rs`（`oklch`/`display-p3` + gamut map）、`icons.rs`（`IconId`/`IconRegistry`）、`ExtendedColors.info`、7 档 `TextRole`、`PartId`/`PartStyle`/`PartStyleDelegate`/`PaintTokens`、DTCG 2025.10 复合 token、`schema.rs`（`FormSchema`/`FieldSchema`/`export_json_schema`）、`meta.rs`（`ComponentMeta`）。
- **退出门禁**：
  - `cargo build -p forma-kernel --no-default-features`
  - `cargo build -p forma-design --no-default-features`
  - `cargo test -p forma-kernel -p forma-layout -p forma-design`（含 `SPEC-V2-01-AC3/AC4/AC7` 内核单测）
  - `cargo run -q -p forma-cli -- arch-lint`

### Wave 11B — L3 统一宿主循环、状态存储、动效手势与 `UiCommand` IR v2
- **对应规格**：`SPEC-V2-01`（`forma-runtime`）、`SPEC-V2-02`（`ir_schema.rs`/`modifier.rs`/`UiCommandV2`）、`SPEC-V2-04`（`TransitionRuntime`/`GestureArena`/`CustomPaint`）
- **核心任务（先删后增）**：
  1. 删除 `ShellRuntime<S>` 独立泵循环、`native::FrameScheduler`、`AppRunner<H>` 独立循环、`motion::{Spring, EnterFade}`、`InputRouter.drag_state` 独立字段、旧 `UiCommand` v1 / `NodePropPatch` / `BIT_EXT`、各端 `POLL_INTERVAL` 轮询常量。
  2. 将 Wave 10 `reactor/` 与 `compute.rs` 接线入 `host.rs`（`UnifiedHostLoop<S, W>`），`ComputeBridge::drain_budgeted` 严格限定于 P0/P1；`present.rs` 升级 `PresentFrame::SceneDirect(Arc<RecordedSceneFrame>)`。
  3. 迁移 `forma-runtime` 内全部 26 个 `BTreeMap<NodeId, _>` 侧表至 `NodeTable<T>`；新增 `state_store.rs`（`NodeStateStore`）、`resource.rs`（`Resource<T>` / `AsyncBoundary`）、`CustomPaint::{Static, Dynamic}`、`attach.rs` 挂载缝隙。
  4. 新增 `TransitionRuntime`、`GestureArena`（`Fine=4.0dp`/`Coarse=8.0dp` + `GestureA11yFallback`）。
  5. 新增 `ir_schema.rs`（锁死 27 `Role`/13 `ColorRole`/14 位 `AxStates`/12 `Key` 及 7 档 `TextRole`/`PartId`/`IconId` 稳定 `u16` 判别码）、`modifier.rs`（`Modifier`/`ModifierOp`/`LayerCursor` 折叠）、`FUIC` v2 / `FUEV` v2 编解码与 `UiCommandExecutorV2`。
- **退出门禁**：
  - `SPEC-V2-01-AC1/AC2/AC5/AC6/AC7` 全绿（无 `thread::sleep` 确定性 `VirtualWaiter` 测试）
  - `SPEC-V2-02-AC3/AC4/AC5/AC6/AC10` 全绿
  - `SPEC-V2-04` 弹簧 `EI-05` 减动与 `GestureArena` 冲突裁决单测全绿

### Wave 11C — L3 DSL v2、复合组件瘦身、四大孤岛闭环与 Schema 表单
- **对应规格**：`SPEC-V2-02`（`forma-rust-dsl`）、`SPEC-V2-03`（`widgets/`）、`SPEC-V2-04`（`FormController`/`AutoForm`）
- **核心任务（先删后增）**：
  1. 删除 `Scope<'g>`、`MountDraft<'a>`、字符串 `action_prefix`/`ActionRef`/`bind()`、`mount_with_style` 分裂、32 个重复控件字段、`checkmark_item`、ASCII 占位符、`BadgeTone::palette()` 硬编码、`ModalDialog::open_on()` 及 **全部 53（Wave 10: 54）处 `DefaultPack.tokens()` 调用**。
  2. 实现零 `<'a>` `ViewContext`/`SignalHandle<T>`（并导出 `pub type Binding<T> = SignalHandle<T>;`）/`MemoHandle<T>`/`MountedApp`/`ViewModifier`，将 `counter_demo.rs` 压缩至 `≤ 16 LOC`（15 LOC view/setup + 1 LOC mount，零重置 bug）。
  3. 合并 `widgets/` **25 文件 → 16 文件**（+`auto_form.rs` = 17，目标 **−44%~−46% LOC**），折叠 Wave 10 `widgets/responsive.rs` 至 `Modifier::responsive(...)`；落地 `Controllable<T>`、`Slot`、`PartOverride`、`CompoundWidget` 与 `ComponentMeta` 常量。
  4. 闭环四大运行时孤岛：`PortalSpec` → `overlay_stack`、`DragTrack` → `GestureArena`、`VirtualList` → 持久 `VirtualWindowState`、`CodeView` → 持久 `IncrementalHighlighter`。
  5. 实现 `form.rs`（`FormController` + `FieldBinding` + `Binding<FormValue>`）与 `widgets/auto_form.rs`（`AutoForm`）。
- **退出门禁**：
  - `grep -rn "DefaultPack" crates/forma-rust-dsl/src/widgets/` 返回 **0** 命中
  - `SPEC-V2-02-AC1/AC2/AC8/AC9`、`SPEC-V2-03` 全部 AC、`SPEC-V2-04` 表单 AC 全绿
  - `widgets/` 非测试总 LOC 实测较基线下降 **≥ 40%**

### Wave 11D — L3 三端真对拍（`Forma-TS` 原生 + Web WASM + `Forma-UniFFI`）
- **对应规格**：`SPEC-V2-02`（§4.3–4.5）、`SPEC-V2-04`（TS 镜像）、`SPEC-V2-05`（`hot_reload.rs`）
- **核心任务（先删后增）**：
  1. 删除手写 `forma.js`/`.d.ts` 枚举表、旧 JSON 桥接（`createNode`/`updateNode`/`pollActions`/`struct Props`）、UniFFI 全量卸载重挂路径、`wasm32` 上的 `rquickjs` 依赖。
  2. 实现 `forma codegen-ir [--check]` 自动生成 `generated_ir.js` / `generated_ir.d.ts` 与 UniFFI 对拍测试。
  3. 瘦身 `forma-runtime-ts` 原生 `ReactiveBridge`，增加 `SignalSnapshot` 热重载钩子；新增 `forma-platform` `wasm32` 的 `submit_fuic_v2` / `drain_events_v2` 直通入口。
  4. 升级 `bindings/forma-uniffi`：`sync_tree` 增量键控 diff、`FfiActionHandler` 推送、`FfiViewNodeV2`、`FfiResolvedTokensV2`（13/13 `ColorRole`）。
- **退出门禁**：
  - `cargo run -q -p forma-cli -- codegen-ir --check` 退出码 `0`
  - `SPEC-V2-02-AC11`（UniFFI `NodeId` 保持）与 `AC12`（`wasm32` 无 `rquickjs`）全绿
  - `cargo build -p forma-platform --target wasm32-unknown-unknown` 通过

### Wave 11E — L4 Live AX、零 iframe A2UI 1.0、12 命令 CLI、Recipes 与 Live Workbench
- **对应规格**：`SPEC-V2-05` 全篇
- **核心任务（先删后增）**：
  1. `forma-ax`：迁出 `server.rs` 3,585 行内联测试至 `tests/server_tests.rs`；删除 `actions.rs` 重复注册表与 `AuditLog::records_for<'a>`；新增 `live.rs`（经 `Reactor::create_async_signal` + 有界通道挂载 `UnifiedHostLoop`）、MCP `resources/*` + 30 Hz SSE、`a2ui.rs`（`A2uiCompiler` + 默认拒绝 `TrustCatalog` → `UiCommandV2`，闭环 `EI-07`）、`EI-08` 手势回退审计与 `Voronoi`/`focus`/`@eN` 非侵入叠加层。
  2. `forma-cli`：删除 `SceneKind::{Demo, List}` 合成场景与 HTTP MCP 每请求重建引擎 Bug、伪 `inspect --diff`；新增 `attach.rs`、`new_app.rs`、`dev.rs`（零依赖 mtime 监听 + TS 保态热重载）、`recipe.rs`（`recipe.json` 零新外依 + 安全路径防穿越 + 自动 `forma audit`）、`test_matrix.rs`（默认 7 平台 DLP，可选 `--include-web`/`--include-hmi`/`--include-hc`）。
  3. 迁移 `examples/forma-workbench/src/kits/` → 仓库顶层 `recipes/`（6 款可弹射源码配方 + 行为测试 + `SKILL.md`）。
  4. 升级 `examples/forma-workbench` 为消费 `ComponentMeta` 的 Live DX Workbench（7 DLP × 极性 × 断点 × 300% 字号 × `EI-01..08` 实时叠加 + Attach 面板 + `.forma/llms-cache/` 导出）。
- **退出门禁**：
  - `SPEC-V2-05` 全部 AC（含路径穿越 `EXIT_SECURITY=6`、`EI-07` 拦截、A2UI 零 iframe 编译、真实应用 Attach）
  - 全仓终门：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint` + macOS / Podman Linux 双跑
  - 更新 `AGENTS.md`（若 CLI 命令或门禁表述变化）、`docs/sdd/README.md`、`docs/design/COMPONENT-EXPLORER.md`、`docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`

---

## 3. 回退与风险控制

| 波次 | 回退锚点 | 主要风险 | 缓解手段 |
| --- | --- | --- | --- |
| 11A | `pre-wave-11a` tag | `forma-kernel` 公共类型变化影响全仓编译 | 单原子提交内同步穷举匹配；先跑 `no_std` 与 `arch-lint` |
| 11B | `pre-wave-11b` tag | 删除旧宿主循环暴露 macOS/Linux/Android 窗口时序 bug | 保留 `VirtualWaiter` 回归套件 + `step_once()` 推送契约，逐端冒烟 |
| 11C | `pre-wave-11c` tag | `widgets/` 大规模合并造成视觉或 AX 回归 | 以 `vello_cpu` 基线快照 + `forma audit` + 键盘焦点测试护航 |
| 11D | `pre-wave-11d` tag | `FUIC` v2 / UniFFI 跨端线格式不兼容 | `codegen-ir --check` CI 强门禁 + 双向无损 round-trip 单测 |
| 11E | `pre-wave-11e` tag | `forma add` 路径穿越或 Live Attach 安全越界 | 仅限 `0600` Unix Socket / 恒定时间 Bearer Loopback、`EXIT_SECURITY=6` |
