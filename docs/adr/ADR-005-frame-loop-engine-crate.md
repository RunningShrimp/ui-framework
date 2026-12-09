# ADR-005：帧循环总编层 `forma-engine` 的层级归属与依赖边界决策

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [FormaUI 核心引擎架构与人体工学 API 设计规范 §4.1](../architecture/core-engine-and-ergonomic-api.md)
  - [FormaUI AI-Native Harness 治理规范 · crate 分层表](../architecture/ai-native-harness-and-governance.md)
  - [ADR-001](./ADR-001-microkernel-and-dual-isomorphic-languages.md) / [ADR-003](./ADR-003-ai-native-harness-and-behavior-first-verification.md)

---

## 1. 背景与决策驱动

1. 内核 `forma-kernel` 已具备八相位帧循环的**守卫**（`schedule.rs` 相位机、`run_layout_passes` 迟滞、写守卫、熔断），但按零依赖红线它不能依赖 layout/text，因此"把 P0 输入派发 → P1 Signal 求值 → P3 布局 → P7 @eN 快照串起来"的**总编**无人承担。
2. 规范"被治底座"清单（治理规范 crate 分层表）列举了 `forma-kernel + forma-layout + forma-text + forma-render + forma-design + forma-runtime-ts`，未给 Rust 侧总编层显式命名；`forma-ax`（L6）按规范只经只读视图 + 受限 `ActionDispatcher` 消费状态，不是总编。
3. 若把总编塞进 `forma-ax` 或 `forma-harness`（L6），则 L6 会同时承担调度与协议两职，违反分层单一职责，且 `forma-test` 行为引擎将被迫依赖 L6。

## 2. 架构决策

1. **新增 `crates/forma-engine`，定位 L2 被治底座的帧循环总编层**：
   - 依赖范围（单向、收口）：`forma-kernel` + `forma-layout` + `forma-text`；**禁止**依赖 `forma-ax`/`forma-harness`/`forma-test` 等任何 L6 crate，也禁止依赖 shell/前端。
   - 职责：持有应用树（`NodeArena` + `StyleTable`）与各子系统实例，驱动 `tick()` 完成 P0 输入派发、P1 Signal flush、P2 语义树刷新、P3 布局（经 `run_layout_passes` 迟滞循环 + §6 dirty 裁剪）、P4 渲染后端调用、P5/P6 命中回执、P7 `@eN` 快照与增量 Diff；组装 `TextEngine → LeafTextBridge` 适配器（依赖方向合规：text→layout 的桥在此层向上闭环）。
   - 红线不动：`forma-kernel` 零依赖、layout/text/design/render 仅依赖 kernel 且彼此禁依赖，均不受影响；`forma-engine` 是这三者的**唯一合法消费者**（在 L2 内）。
2. **渲染以后端 Trait 占位**：`RenderBackend` trait（P4 调用点）先以 `NullBackend` 落地；`vello_cpu` 真后端随 `crates/forma-render` 另行落地，届时 `forma-engine` 仅增一个 backend 实现，不改相位协议。
3. **单线程确定性**：引擎无锁、无内部线程；帧预算计时（120Hz 预算核算）交由 `forma-test` 的 `VirtualClock` 外部观测，`TickReport` 只回传相位推进记录与布局轮数等确定性事实。

## 3. 后果

- `forma-test`、`forma-ax`、`forma-shell-*` 后续以 `forma-engine` 为应用树运行面，不再各自拼装 kernel+layout+text。
- AGENTS.md 外部依赖登记表不变（`forma-engine` 零外部 crate 依赖）。
- 新增约束登记进 AGENTS.md 红线区：`forma-engine` 依赖收口为 kernel+layout+text 三者。
