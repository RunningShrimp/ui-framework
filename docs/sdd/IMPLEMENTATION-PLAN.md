# FormaUI 激进重构与八端 Widgetbook 分阶段实施计划

> **日期**：2026-12-26 · **基线**：`7ce1ce9` · **治理依据**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018（Proposed）](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · **规格索引**：[docs/sdd/README.md](./README.md)

本计划遵循「**先立规矩 → 再砍冗余 → 再封口止血 → 再造肌肉 → 最后八端自举真验收**」顺序。每一波次均可独立编译、验证和回退，预计总周期 **10 周**（按 1–2 名主程 + 平台联调并行度估算）。

---

## 波次总览与 LOC 净变化预算

> **重要口径**：Wave 1–2 兑现减重与止血（对齐 [审查报告 §6](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md#6-砍掉一半代码但不影响功能定量推演) 方案 A/B）；Wave 3–4 新增真实渲染原语、控件、八端真像素与自举 Widgetbook 属于**明确授权的用户价值增量**，每波分别记录「删除」与「新增」。

| 波次 | 主题 | 周期 | 对应规格 | 关键退出里程碑 | 预期 Rust LOC 净变动（参考） |
| --- | --- | --- | --- | --- | --- |
| **Wave 0** | 架构宪章与 ADR-018 签核 | 1–2 天 | `ADR-018` | 唯一分层/OS 版本表、归档 244 份旧详设、清垃圾文件 | `0`（纯文档与仓内清理） |
| **Wave 1** | 切除治理肿瘤与 23→11 收敛 | 第 1 周 | `SPEC-01` | 删 `forma-harness` 与 18 个 CLI 剧场、上线 `cargo metadata` `arch-lint`、切断倒置依赖、关 P0 只读审批 | 约 `−23.4k` 物理 / `−12.3k` 生产 |
| **Wave 2** | 封口聚合根、清零 P0 与统一 IR | 第 2–3 周 | `SPEC-02` | `FrameEngine` 0 `pub` 表、原子卸载、单一 `GeometryIndex`、真缓存、双端 `UiCommand` IR 与真对拍 | 约 `−14k` 物理 / `−5.5k` 生产 |
| **Wave 3** | 现代 UI 肌肉与八端真像素 PAL | 第 4–7 周 | `SPEC-03` + `SPEC-04 §1–2` | RRect/Shadow/Blur/Image、生产级文本与编辑、动态 DLP/品牌/Delegate、14+ 真控件、8 端真上屏与内存修复 | 约 `−2.5k` 样板 / `+6k–9k` 真实能力 |
| **Wave 4** | 自举八端 Widgetbook 与诚实放行 | 第 8–10 周 | `SPEC-04 §3–4` | 纯 FormaUI 工作台替换 HTML `explorer`、第三方皮肤验证、公开 DSL 基准+真实 RSS、8/8 实证归档 | `+2k–3.5k`（独立示例/工作台） |

---

## Wave 0：架构宪章与 ADR-018 签核（1–2 天）

- **进入门禁**：负责人审阅并签核 [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)。
- **任务清单**：
  - `W0-T1`：将 `ADR-018` 状态改为 `Accepted`，同步修订 `AGENTS.md`（保持 `≤3,000` 字符）与 `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md` 的 L0–L4 分层图、11 crate 拓扑及 OS 最低版本表。
  - `W0-T2`：将 `docs/design/PHASE-*.md`（244 份历史微里程碑）整体 `git mv` 至 `docs/archive/design-phases/`，保留 `docs/design/DEPENDENCY-REGISTRY.md` 与 `COMPONENT-EXPLORER.md` 为活索引。
  - `W0-T3`：删除根目录未跟踪遗留文件（`C:forma-m15probe.out`、`^`）与重复定时工作流 `.github/workflows/bench-cron.yml`、`.github/workflows/hce-cron.yml`。
  - `W0-T4`：在 git 打回退锚点标签 `pre-radical-refactor`。
- **退出门禁**：`git status` 干净；`AGENTS.md` ≤3,000 字符；所有文档仅存唯一 L0–L4 层级表与 OS 版本表。
- **回退点**：`git reset --hard pre-radical-refactor`（文档变更无代码风险）。

---

## Wave 1：切除治理肿瘤与 23 → 11 拓扑重置（第 1 周）

- **进入门禁**：Wave 0 完成，已签核 `ADR-018` 对 `ADR-012`/`ADR-014`/`ADR-015` 的替代条款。
- **任务清单**（严格实现 [SPEC-01](./SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md)）：
  - `W1-T1`（`SPEC-01-R2`）：在 `forma-cli` 中实现基于 `cargo metadata --format-version 1` 的新版 `arch-lint`（分离 `dependencies` vs `dev-dependencies`、解析 `package` 别名、对未登记 crate 报错、校验 `unsafe` 路径与禁公有裸指针），先写反例测试确认旧 `arch_gate.rs` 被绕过、新版拦截。
  - `W1-T2`（`SPEC-01-R3`）：删除 `crates/forma-harness/` 整包，从 `Cargo.lock` 与 `DEPENDENCY-REGISTRY.md` 移除 `syn`；删除 `.forma/test-baseline.json`、`.forma/check-baseline.json`、`.forma/metrics/*`、`formabench/suite.json`、`docs/evidence/external.json`、`scripts/hce-cron-run.sh`、`scripts/rehearse-ci.sh`；更新 `.github/workflows/ci.yml` 移除假 `capture` `/tmp` 往返与假 `audit --gate`，改为 `wc -m AGENTS.md` 单行检查。
  - `W1-T3`（`SPEC-01-R3`）：删除 `forma-cli` 的 18 个治理剧场模块，将 `verify`/`injection` 中真实断言迁回对应 crate `#[cfg(test)]`；用表驱动解析重构为 6 个真命令（`mcp serve`、`inspect`、`audit`、`capture`、`bench`、`arch-lint`）并补齐 `--help` / `--version`。
  - `W1-T4`（`SPEC-01-R1`）：目录收敛——将 `forma-parity` 移至 `tests/parity/`、`forma-acceptance-app` 与 `forma-shell-web-demo` 移至 `examples/`；合并 `forma-shell-native` 入 `forma-shell`；切断 `shell-native-{android,win32} → forma-rust-dsl`、`shell → forma-design`、`forma-ax ↔ forma-rust-dsl` dev 环。
  - `W1-T5`（`SPEC-01-R4`）：按 DDD 重构 `examples/forma-acceptance-app`——建立 `ChangeOrder` 合法状态迁移，统一单一 `RiskPolicy`，将 `approve`/`reject` 从 `ReadOnly` 改为 `ReversibleMutation`（带检查点可撤销），新增真只读 `query_order`；将 5 个剧本模块迁入 `tests/`。
  - `W1-T6`（`SPEC-01-AC1..AC8`）：补全验收测试并执行 macOS + Podman Linux 双跑。
- **退出门禁**：
  ```sh
  cargo fmt --all --check &&
  cargo clippy --workspace --all-targets --all-features -- -D warnings &&
  cargo test --workspace &&
  cargo run -q -p forma-cli -- --help &&
  cargo run -q -p forma-cli -- arch-lint
  ```
  且 `cargo metadata` 中无 `syn` 依赖、`arch-lint` 对注入的别名依赖与 dev→prod 泄漏反例返回非零。
- **回退点**：Wave 1 每条任务独立提交；以 `W1-T1`（新 `arch-lint`）→ `W1-T2/T3`（删除治理）→ `W1-T4`（迁包）→ `W1-T5`（修验收应用）分 4 个可单独 revert 的 commit 落地。

---

## Wave 2：封口聚合根、清零 P0 与统一双前端 IR（第 2–3 周）

- **进入门禁**：Wave 1 全绿，新版 `arch-lint` 启用。
- **任务清单**（严格实现 [SPEC-02](./SPEC-02-KERNEL-ENGINE-AND-UI-IR.md)）：
  - `W2-T1`（`SPEC-02-R1`）：纯化 `forma-kernel`——删除 `registry.rs` 及死 trait（`ServicePlugin`/`CustomElement`）；迁出 `compact.rs`/`hitl.rs`/`transaction.rs`/`PayloadValue`/`AgentToolProvider` 至 `forma-ax`，迁出 `AccessKit` 线编码至 `forma-platform`（三合一修复错位 Bug），迁出 `telemetry.rs` 至 `forma-runtime`。
  - `W2-T2`（`SPEC-02-R1`）：修复核心模块缺陷——`NodeArena` O(1) `Append` 与 `insert_child` 原子越界校验；`EventBus` 移除时释放闭包、按节点索引、保护盾检查完整祖先链；`ReactiveGraph` 拓扑 flush、保留错误详情与帧前快照回滚（关闭 P1 循环不回滚）；`VirtualClock` 修正共享语义。
  - `W2-T3`（`SPEC-02-R2`）：合并 `forma-engine` + `forma-shell` 为 `forma-runtime`，解剖 `FrameEngine`（6,916L）为 `SceneGraph`、`GeometryIndex`、`TextEditorService`、`VisualThemeService`、`MotionRuntime`、`InputRouter` + 薄 `FrameEngine` 门面，**私有化全部 29 个 `pub` 字段**；落地原子 `unmount_subtree`（关闭 P0 卸载泄漏）、唯一世界坐标 `GeometryIndex`（关闭 P0 坐标分裂与命中反序）、指针捕获 `Click`、`set_leaf_rich_text` 保留 `multiline`、`glass_opacity` 纳入脏标志、P7 `@eN` 惰性构建。
  - `W2-T4`（`SPEC-02-R2`）：修通真增量排版与帧管线——`forma-layout` 真正调用 `taffy::compute_cached_layout` 并向祖先失效、删除坏掉的 `forma-layout::hit_test`；修复多轮布局收敛首轮返回 `Changed(0.0)` 的死代码；消除无变化时全树文本重塑与 `prev_scene` 自我克隆。
  - `W2-T5`（`SPEC-02-R3`）：拆分 `forma-ax/src/server.rs`（5,715L）为 `transport`（合并双 JSON-RPC 循环）/ `use_cases` / `governance`；删除零调用 `ws.rs`/`genui.rs`；`injection.rs` 移入 `tests/`；私有化 `HitlApprovalProof` 构造并接通 `HitlLedger::redeem`；`set_adaptive_env` 对未知 DLP 显式报错且禁静默固定 macOS。
  - `W2-T6`（`SPEC-02-R4`）：定义共享 `UiCommand` IR 与 `UiCommandExecutor`；`Forma-Rust` 与 `Forma-TS` 统一发射 `UiCommand`（TS 经 `ArrayBuffer` 批量提交）；QuickJS 绑定 Rust `ReactiveGraph`（暴露 `.value` 与 `Owner`）与 `ActionId(u32)` 回调，移除 `forma.js` 独立响应式图与 `pollActions()`，提供 `"forma/ui"` ESM 入口；修复 `CollectionView` 稳定 key 与固定行高（关闭 P0 列表几何错乱）；重写 `tests/parity/` 真实对拍 `FormaTS.*` 与 `Forma-Rust`。
  - `W2-T7`（`SPEC-02-R2`）：`WindowSession` 显式持有每窗 `PresentPlanner`、AX、IME，强制 `PresentTarget::present(WindowId, ...)`（关闭 P0 多窗失身份）。
- **退出门禁**：
  - `cargo test --workspace`（含 `SPEC-02-AC1..AC10` 全部反例回归测试）在 macOS + Podman Linux 全绿；
  - `cargo build -p forma-kernel --no-default-features` 通过，且 `crates/forma-kernel/src` 生产代码 `≤ 2,200` 行；
  - `grep` 确认 `FrameEngine` 无 `pub` 内部集合字段。
- **回退点**：`W2-T1/T2`（内核）→ `W2-T3/T4`（引擎）→ `W2-T5`（AX）→ `W2-T6/T7`（IR 与多窗），每段保持编译全绿后进入下一段。

---

## Wave 3：现代 UI 框架肌肉与八端真像素 PAL（第 4–7 周）

- **进入门禁**：Wave 2 全绿，所有 5 个 P0 与 4 个 P1 反例已进入长期回归套件。
- **任务清单**（实现 [SPEC-03](./SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md) 与 [SPEC-04 §1–2](./SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md)）：
  - `W3-T1`（`SPEC-03-R1`）：升级 `PaintCommand` IR（`RoundedRect`、`BoxShadow`、`Gradient`、`BackdropBlur`、`Image`、`Path`、`PushLayer`/`PopLayer`），提取 `gpu.rs`/`gpu_window.rs`/`lib.rs` 重复辅助代码；修复 `gpu_window.rs` 全部 5 处 Bug；打通 `RawWindowHandle` 直呈 Swapchain（零 GPU→CPU→GPU、零逐帧 PNG）。
  - `W3-T2`（`SPEC-03-R2`）：升级 `forma-text`——O(1) 有界 `parley::Layout` 缓存、`FontFamily`（含等宽/粗斜/可变轴 `set_variation`）、多语种与彩色 Emoji 回退、对齐/省略号/`max_lines`、Grapheme 安全编辑、点击定位光标/拖选/上下行/空框光标/剪贴板接口。
  - `W3-T3`（`SPEC-03-R3`）：统一 `forma-design` 实现 `forma_kernel::DesignLanguagePack`；以 `PackSpec` 数据表合并重复 ZST；落地动态 `DlpRegistry` + W3C DTCG 2025.10 JSON 加载器 + 三档 `BrandStrategy` + `ControlStyleDelegate` 代理接口；保留 `EI-01`/`EI-02`/`reduced_motion` 不可覆盖兜底。
  - `W3-T4`（`SPEC-03-R4`）：重构核心交互控件（接入 `forma-design` 8 个无头状态机 + `ControlStyleDelegate` + 语义 `ColorRole`），替换所有波将金方块控件，补齐 `Slider`、`Select`、`Tabs`、`TreeView`、`SplitPane`、`ModalDialog`（真 Overlay+Scrim+焦点陷阱+Esc）、`Popover`/`Tooltip` 与滚动条。
  - `W3-T5`（`SPEC-04-R1`）：收敛 7 端壳层至统一事件驱动 `PlatformHost` PAL（`forma-platform`），提取 `BaseWindowTable`、`AccessKitDecoder`、`Option<Key>` 映射表与 `PlatformCapabilities`（禁空操作返 `Ok(())`），彻底清除所有公有 API 裸指针，将 `unsafe` 锁死在 `src/<os>/ffi.rs`。
  - `W3-T6`（`SPEC-04-R2`）：逐端修复真实像素、生命周期、DPI、输入、IME 与无障碍（Linux GTK4 纹理、鸿蒙 stride 真写+`fence_fd`、iOS `IOSurface`+释放、Android 恢复周期+`AInputQueue`+16 KiB、Win32 DPI+代理对+有符号坐标、macOS Metal 直呈+VoiceOver 增量+菜单 target、Web ARIA 镜像+IME）。
- **退出门禁**：
  - `SPEC-03-AC1..AC8` 与 `SPEC-04-AC1..AC4` 全绿；
  - `cargo check -p forma-render --features gpu`、`cargo build -p forma-platform --target wasm32-unknown-unknown` 及 Android/iOS/OHOS/Win32/Linux 交叉编译检查通过；
  - 第三方自定义风格包在不修改任何控件状态机前提下完整替换 `Switch`/`Slider`/`Button`/`FocusRing`。
- **回退点**：Render/Text/Design（Wave 3A）与 8 端 PAL（Wave 3B）解耦为独立 PR 批次；各平台适配器独立合入互不阻塞。

---

## Wave 4：自举八端 Widgetbook 与诚实发布门禁（第 8–10 周）

- **进入门禁**：Wave 3 完成，至少 macOS/Windows/Linux/Web 与移动端/鸿蒙完成双帧真像素冒烟。
- **任务清单**（实现 [SPEC-04 §3–4](./SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md)）：
  - `W4-T1`（`SPEC-04-R3`）：以纯 FormaUI 构建 `examples/forma-workbench`（彻底取代 206 行 HTML/JS `explorer`），包含可折叠目录树、搜索、可拖拽分栏、类型化 Knobs、可组合 Addon 管线、持续挂载可交互的 `PreviewViewport`、代码/令牌/动作日志面板及 `RouterState` 深链。
  - `W4-T2`（`SPEC-04-R3`）：接入 Rust 与 TS 双前端用例切片，实证同一工作台可无缝预览「平台默认 / 品牌自适应 / 第三方自定义风格」三态。
  - `W4-T3`（`SPEC-04-R4`）：重写 `forma bench` 为使用公开 `forma-rust-dsl::CollectionView` 的多轮基准，输出全轮次与 P50/P95/P99、真实 RSS（Linux/macOS 系统接口）与应用自身包体，移除挑最优逻辑。
  - `W4-T4`（`SPEC-04-R4`）：在 8 个目标端/真容器上基于**同一 commit** 执行：2 帧差异上屏回读、双窗红/蓝不串帧、共享 Widgetbook 交互用例 walkthrough、AX 增量校验、挂起恢复/缩放/300% 字号走查，填充 `docs/acceptance/evidence/<platform>/`（零 `<待填>` 占位）。
  - `W4-T5`（`SPEC-04-AC5..AC9`）：建立独立审核签核记录，按实测范围区分 **GA / Preview / Unsupported** 发布说明。
- **退出门禁**：
  - 8 端证据包全部非占位且可复现；
  - `SPEC-04-AC5..AC9` 全绿；
  - 无未关闭的 P0 阻断缺陷；性能报告包含真实 RSS 与多轮 P50/P95/P99。

---

## 跨波次风险登记表

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| 删除 `test-baseline.json` 后误删核心行为测试 | 中 | 在 `W1-T2` 前冻结 P0/P1 反例清单；PR 评审必看测试 diff；`arch-lint` 强制保持回归套件编译运行 |
| Android/iOS/鸿蒙真机环境缺失阻塞 Wave 4 签核 | 高 | 允许分批 GA（如桌面+Web 先行），缺真机证据的端严格标记 `Preview`，严禁伪造 8/8 通过 |
| `FrameEngine` 拆解引起大规模调用点编译破坏 | 中 | `W2-T3` 先加门面方法并迁移全部内部调用者，最后一小步再把 `pub` 字段改为私有，利用编译器穷举清零越界点 |
| Wave 3 GPU 直呈在不同驱动上行为不一致 | 中 | `vello_cpu` 始终保留为一等无头与回退后端；GPU 与 CPU 用同一组 `PaintCommand` 黄金图做容差对拍 |
| `PaintCommand` 与真实控件补齐导致代码重新膨胀 | 中 | 严格遵循 `ADR-017`：每新增抽象须有 ≥2 处真实复用或明确外部边界，禁用预测性框架代码 |
