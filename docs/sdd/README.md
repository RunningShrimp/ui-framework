# FormaUI 规格驱动开发（SDD）索引与执行协议

> **日期**：2026-12-26 · **上游依据**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018（Proposed）](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [全面批判性架构审查](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md)

本目录定义 FormaUI 激进重构与八端 Widgetbook 交付的**唯一可执行规格集合**。它取代已泛滥至 244 份的历史碎片化 `docs/design/PHASE-*.md` 推进方式，回归“少量活规格、强契约测试、逐波收敛”。

---

## 1. SDD 闭环生命周期（对齐仓库 4 步契约）

每一项需求 ID（`SPEC-XX-Rn`）必须严格走完 5 步闭环，禁止跳步或先写代码后补文档：

1. **Spec Freeze（规格冻结）**：在对应 `SPEC-*.md` 锁定类型契约、不变量、错误边界与可证伪验收项 `SPEC-XX-ACn`。
2. **Red（红基线复现）**：先写失败的行为/契约测试（命名如 `unmount_subtree_returns_all_tables_to_baseline`），或运行复现命令确认红灯。
3. **Minimal Atomic Edit（最小原子实现）**：一次只修改一个限界上下文/行为，遵循 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) 先删冗余再加代码。
4. **Green（全门禁验证）**：跑通该波次退出门禁（`cargo fmt --check`、`clippy -D warnings`、`cargo test --workspace`、新版 `cargo metadata` `arch-lint` 及双端/目标平台检查）。
5. **Evidence Sign-off（证据归档）**：非无头项必须附真实宿主机/设备运行证据（提交哈希、前后状态、像素、AX、RSS/延迟），禁止用占位文件或合成假测试翻转 ✅。

---

## 2. 规格矩阵与波次映射

| 文档 | 覆盖波次 | 所属限界上下文 | 核心目标 | 验收门禁数 |
| --- | --- | --- | --- | ---: |
| [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) | Wave 0–4 | 全仓统筹 | 依赖顺序、工作包拆解、回退点、LOC 预算与风险登记 | 5 道波次门禁 |
| [SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md](./SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md) | Wave 0–1 | DevTools & Topology | 23 → 11 crate 拓扑、`cargo metadata` `arch-lint`、退役治理剧场与 6 命令 CLI、DDD `ChangeOrder` 修复只读审批 | `SPEC-01-AC1`..`AC8` |
| [SPEC-02-KERNEL-ENGINE-AND-UI-IR.md](./SPEC-02-KERNEL-ENGINE-AND-UI-IR.md) | Wave 2 | Core Engine & AX | 微内核纯化、`FrameEngine` 拆 6 聚合（0 `pub` 表）、`unmount_subtree`、`GeometryIndex`、真缓存、`forma-ax` 拆分、`UiCommand` IR 与双端真对拍 | `SPEC-02-AC1`..`AC10` |
| [SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md](./SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md) | Wave 3A | Render / Text / Design | 现代 2D `PaintCommand` IR、修 5 处 `gpu_window.rs` Bug、生产级 `forma-text`、动态 `DlpRegistry`/DTCG/三档品牌/`ControlStyleDelegate`、真实交互控件 | `SPEC-03-AC1`..`AC8` |
| [SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md](./SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md) | Wave 3B–4 | Platform & Product | 事件驱动 `PlatformHost` PAL、8 端内存/ABI/真像素修复、自举 8 端 Widgetbook（`forma-workbench`）、诚实发布证据规范 | `SPEC-04-AC1`..`AC9` |

---

## 3. 编号与措辞规范

- **`SPEC-XX-Rn`**：规范性需求条目，使用 RFC 2119 关键字：**`MUST`**（必须）、**`MUST NOT`**（严禁）、**`SHOULD`**（推荐）。
- **`SPEC-XX-ACn`**：可证伪验收标准，每条必须给出明确输入、操作、期望结果（或测试函数/命令），禁止使用“良好/完善/支持/正常”等模糊形容词。
- **`Wx-Ty`**：[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) 中的可执行任务编号（如 `W1-T2`），须反向引用其实现的 `SPEC-XX-Rn`。

---

## 4. 非目标与反过度设计护栏

以下事项在 Wave 0–4 **明确不做**，违者按 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) 驳回：

- **不做**通用插件市场/动态 ABI/`forma-extension.toml` VM（先以 `DlpRegistry` 验证真实第三方风格包）。
- **不做**鸿蒙 Intents Kit / HMAF 三路投影、`onContinue` 分布式接续、UDMF 键鼠穿越的纸面占位 API（待鸿蒙双端真像素与基础交互稳态后再单独立项）。
- **不做** Repository / AbstractFactory / DI 容器 / 跨子系统异步事件总线 / 宏代码生成体操。
- **不做**任何压行、删真实断言、隐藏错误诊断或将逻辑挪进脚本制造虚假减行的行为。
