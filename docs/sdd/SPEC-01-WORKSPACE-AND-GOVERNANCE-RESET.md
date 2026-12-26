# SPEC-01：工作区拓扑收敛与治理重置

> **覆盖波次**：Wave 0–1 · **上游决策**：[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · **任务映射**：`W1-T1`–`W1-T6`（[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md)）

---

## 1. 标准工作区拓扑与依赖矩阵（`SPEC-01-R1`）

### 1.1 目标 11 核心 Crate（`crates/*`）

- **`SPEC-01-R1.1`**：`crates/` 下 `MUST` 仅保留以下 11 个核心 crate；`forma-parity` `MUST` 迁至 `tests/parity/`，`forma-acceptance-app` 与 `forma-shell-web-demo` `MUST` 迁至 `examples/`。
- **`SPEC-01-R1.2`**：`forma-shell-native` `MUST` 并入 `forma-runtime`；7 个端壳（`macos`/`win32`/`linux`/`ios`/`android`/`harmonyos`/`web`）`MUST` 收敛为 `forma-platform` 内的 `cfg`/feature 门控模块（如目标打包需独立 `cdylib`/`wasm`，薄打包壳放 `examples/` 或专用发布目录，且不反向污染核心依赖图）。

| 层级 | Crate | 允许 `[dependencies]`（内部） | 允许 `[dev-dependencies]`（内部） | 外部依赖上限 |
| --- | --- | --- | --- | --- |
| L0 | `forma-kernel` | （无） | （无） | **0（仅 `core`+`alloc`；`std` 仅 panic 隔离）** |
| L1 | `forma-layout` | `forma-kernel` | （无） | `taffy` |
| L1 | `forma-text` | `forma-kernel` | （无） | `parley`, `ttf-parser` |
| L1 | `forma-render` | `forma-kernel` | （无） | `vello_cpu`, `png`；opt: `wgpu`, `vello`, `pollster` |
| L2 | `forma-design` | `forma-kernel` | （无） | （可选 JSON 解析；禁 OS/GPU/UI） |
| L3 | `forma-runtime` | `kernel`, `layout`, `text`, `design` | `render` | （无或极简） |
| L3 | `forma-platform` | `kernel`, `layout`, opt `render` | （无） | 平台官方 FFI / `wasm-bindgen` / `web-sys` / `objc2*` / `windows-sys` |
| L3 | `forma-rust-dsl` | `kernel`, `design`, `runtime` | `render`, `ax`（单向） | （无） |
| L3 | `forma-runtime-ts` | `kernel`, `design`, `runtime` | `platform` | `rquickjs`, `serde`, `serde_json`；opt: `oxc_*` |
| L4 | `forma-ax` | `kernel`, `design`, `runtime`, `render` | （无；**严禁回依 `forma-rust-dsl`**） | `serde_json` |
| L4 | `forma-cli` | `kernel`, `design`, `runtime`, `render`, `ax` | （无） | `serde`, `serde_json`（**移除 `syn`**） |

- **`SPEC-01-R1.3`**：`forma-platform` `MUST NOT` 在任何依赖段引用 `forma-rust-dsl`、`forma-runtime-ts`、`forma-design` 或 `forma-ax`。
- **`SPEC-01-R1.4`**：`forma-runtime` `MUST NOT` 反向依赖 `forma-platform`、`forma-rust-dsl`、`forma-runtime-ts` 或 `forma-ax`。
- **`SPEC-01-R1.5`**：全 workspace `[dependencies]` 与 `[dev-dependencies]` `MUST NOT` 存在有向环（含消除 `forma-ax ↔ forma-rust-dsl` 双向 dev 环）。

---

## 2. 新版 `forma arch-lint` 规格（`SPEC-01-R2`）

替换 [forma-harness/src/arch_gate.rs](../../crates/forma-harness/src/arch_gate.rs) 的手写 TOML 解析与事后追认白名单：

- **`SPEC-01-R2.1`（真相源）**：`arch-lint` `MUST` 调用 `cargo metadata --format-version 1 --no-deps` 解析 JSON，禁止手写 `split_once('=')` 文本解析。
- **`SPEC-01-R2.2`（别名防绕过）**：对依赖项 `MUST` 读取真实包名 `dep.name`（非 `dep.rename`），彻底封堵 `foo = { package = "evil", version = "1" }` 绕过。
- **`SPEC-01-R2.3`（依赖段分离）**：`MUST` 按 `dep.kind` 严格区分 `null`（`[dependencies]`）与 `"dev"`（`[dev-dependencies]`），禁止合并到同一白名单。
- **`SPEC-01-R2.4`（未登记即失败）**：workspace 中任意成员（`crates/*`）若未在规则表中登记，`MUST` 报错并返回非零退出码（修复旧 `arch_lint.rs:36-41` 静默放行）。
- **`SPEC-01-R2.5`（`unsafe` 与裸指针门禁）**：
  - `MUST` 扫描所有 workspace `.rs` 文件，拒绝 `forma-platform/src/<os>/ffi.rs` 与 `forma-render/src/gpu_window.rs`（仅限 [ADR-011](../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) 单点）以外的任何 `unsafe` 块或 `#![allow(unsafe_code)]`；
  - `MUST` 拒绝 `pub fn` 签名中出现裸指针 `*mut` / `*const`（`ffi.rs` 内部 `extern "C"` 导出入口除外）。
- **`SPEC-01-R2.6`（`--json` 与模式）**：支持 `--json` 输出结构化违规列表 `{ crate, rule, detail, file, line }`；若不实现真正增量 diff，**删除**虚设的 `--mode diff` 标志（杜绝两态同扫描）。

---

## 3. 退役清单与 6 命令精简 `forma-cli`（`SPEC-01-R3`）

### 3.1 必须退役/删除的内容

- **`SPEC-01-R3.1`**：删除 `crates/forma-harness/` 整包（19 文件，7,143 物理行）及外部依赖 `syn`。
- **`SPEC-01-R3.2`**：删除 `forma-cli` 以下 18 个治理剧场模块（合计 5,281 生产行）：
  `metrics`、`docs`、`suite`、`verify`、`test_guard`、`review`、`ratchet`、`audit_matrix`、`platform_gate`、`escalate`、`check`、`triage`、`agents`、`trailer`、`fix`、`test_runner`、`injection`、`genui`。
  - 有效断言迁移：`verify.rs` 的 8 端配置核对迁入 `forma-design` `#[cfg(test)]`；`injection.rs` 对抗语料迁入 `forma-ax/tests/`。
- **`SPEC-01-R3.3`**：删除 `.forma/test-baseline.json`、`.forma/check-baseline.json`、`.forma/metrics/*`、`formabench/suite.json`、`docs/evidence/external.json`、`.github/workflows/bench-cron.yml`、`.github/workflows/hce-cron.yml`、`scripts/hce-cron-run.sh`、`scripts/rehearse-ci.sh`。
- **`SPEC-01-R3.4`**：[ci.yml](../../.github/workflows/ci.yml) `MUST` 移除假 `capture` `/tmp` 往返与合成 `10×10` `audit --gate`，将 `AGENTS.md` 字数门改为单行 shell：`test $(wc -m < AGENTS.md) -le 3000`。

### 3.2 保留的 6 个真命令与退出码契约

- **`SPEC-01-R3.5`**：`forma-cli` `MUST` 收敛为表驱动参数解析，生产代码目标 `≤ 1,400` 行，支持 `--help` / `-h` / `--version` 及以下 6 个子命令：

| 子命令 | 核心职责 | 关键要求 |
| --- | --- | --- |
| `forma mcp serve` | 启动 stdio / loopback HTTP JSON-RPC MCP 服务（合并原 `dev`） | 绑定真实场景，支持 `--http <addr>`、`--token-env` |
| `forma inspect` | 输出指定场景的 `@eN` 紧凑语义快照与节点统计 | 支持 `--json` 与差分输出 |
| `forma audit` | 对真实应用/用例场景执行 `EI-01..08` 与 APCA 对比度审计 | **必须接收真实目标场景**，禁硬插假 `10×10` 按钮 |
| `forma capture` | 使用 `vello_cpu` 离屏渲染并对比**已提交入仓的基线图** | 基线缺失时明确报 `missing baseline`，禁写 `/tmp` 自比 |
| `forma bench` | 使用公开 `forma-rust-dsl::CollectionView` 跑基准 | 输出**全部轮次**、P50/P95/P99、真实 RSS（无则显式 `null`）与应用自身产物大小，**禁挑最优轮次** |
| `forma arch-lint` | 执行 `SPEC-01-R2` 架构与 `unsafe` 门禁 | 支持 `--json` |

- **`SPEC-01-R3.6`（唯一确定性退出码）**：
  `0` 成功 · `1` 业务/审计/基准/架构门失败 · `2` 参数或用法错误 · `3` I/O 或环境缺失 · `4` 权限/HITL 拒绝 · `5` 熔断或超时 · `6` 安全/越界升级。

---

## 4. `forma-acceptance-app` DDD 领域与授权规格（`SPEC-01-R4`）

根治 [FORMAUI-ENGINEERING-REVIEW.md](../research/FORMAUI-ENGINEERING-REVIEW.md) P0「只读工具实际写订单」漏洞：

- **`SPEC-01-R4.1`（聚合根与合法状态机）**：`ChangeOrder`（迁至 `examples/forma-acceptance-app/src/domain.rs`）`MUST` 封装状态字段，禁止直接赋值，仅允许以下合法迁移（其余返回 `Err(InvalidTransition)`）：
  - `Pending → Approved | Rejected`
  - `Approved | Rejected → RolledBack`
  - UI 选择态 `selected: BTreeSet<OrderId>` `MUST` 移出领域 `Store`，由呈现层视图模型持有。
- **`SPEC-01-R4.2`（单一 `RiskPolicy` 真源）**：所有工具名与 `RiskTier` 映射 `MUST` 仅在一个 `RiskPolicy::tier_of(tool)` 定义，UI 面板、MCP 调度器与 `GovernanceGate` 统一读取该真源，消除 3 处重复硬编码：
  - `workbench.query_order` → `RiskTier::ReadOnly`（**严禁写任何领域状态或产生审计变更**）
  - `workbench.approve` / `workbench.reject` → `RiskTier::ReversibleMutation`（**必须创建检查点并支持回滚**）
  - `workbench.rollback_purge`（或不可逆外部操作）→ `RiskTier::Destructive`（**必须携带有效 HITL 批准凭证**）
- **`SPEC-01-R4.3`（剧本分离）**：`agent_panel.rs`、`adaptive.rs`、`editor.rs`、`keyboard.rs`、`headless.rs` 中的纯测试驱动函数 `MUST` 迁入 `examples/forma-acceptance-app/tests/`。

---

## 5. 可证伪验收标准（Acceptance Criteria）

| ID | 验收测试 / 命令 | 断言条件 |
| --- | --- | --- |
| `SPEC-01-AC1` | `forma arch-lint` 针对真实工作区 | exit `0`，输出精确匹配 11 核心 crate，0 未登记 crate |
| `SPEC-01-AC2` | `arch_lint_rejects_package_alias_and_dev_to_prod_leak` | 注入 `foo = { package = "serde" }` 到 `forma-kernel` 及 `forma-rust-dsl` 到 `forma-platform` `[dependencies]` 时均判违规返回 exit `1` |
| `SPEC-01-AC3` | `arch_lint_rejects_unregistered_crate_and_pub_raw_ptr` | 新增未登记 `crates/tmp-bad` 或在非 `ffi.rs` 新增 `pub fn f(p: *mut u8)` 时返回 exit `1` |
| `SPEC-01-AC4` | `cargo metadata --format-version 1 \| grep '"name": "syn"'` | 0 命中（`forma-harness` 与 `syn` 彻底移除） |
| `SPEC-01-AC5` | `forma --help` / `forma unknown-cmd` | `--help` 打印 6 命令并 exit `0`；`unknown-cmd` 打印 stderr 并 exit `2` |
| `SPEC-01-AC6` | `readonly_query_order_never_mutates_state` | 调用 `workbench.query_order` 前后订单状态、版本与业务审计完全一致且无检查点 |
| `SPEC-01-AC7` | `approve_requires_checkpoint_and_reverts_cleanly` | 调用 `workbench.approve` 必须返回 `Some(checkpoint)`，回滚后恢复 `Pending`；非法迁移 `RolledBack → Approved` 返回 `Err` |
| `SPEC-01-AC8` | `bench_reports_all_runs_without_cherry_picking` | `forma bench --json` 包含 `runs.len() >= 3`、`p50`/`p95`/`p99` 与 `rss_bytes`（支持平台非 null），使用公开 `CollectionView` |
