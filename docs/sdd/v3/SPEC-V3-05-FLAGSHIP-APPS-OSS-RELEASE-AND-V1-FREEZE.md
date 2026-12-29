# SPEC-V3-05: 双旗舰自举应用、开源治理清理、`crates.io` 发布与 `v1.0` 契约冻结

> **状态**：Draft · **日期**：2026-12-28  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **所属目录 / Crate**：`apps/forma-inspect/` · `apps/forma-hmi-twin/` · `.github/actions/forma-test/` · `.well-known/skills/` · 根目录开源治理文件 · `docs/` · `crates/{forma-design,forma-layout,forma-rust-dsl}` & `bindings/forma-uniffi`  
> **分层检查**：双旗舰应用置于 `crates/` 之外的 `apps/`，严格维持 `ADR-018` 11 核心 crate 上限；不在 `crates/forma-rust-dsl` 中追加业务专用组件  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [SPEC-V3-01](./SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) · [SPEC-V3-02](./SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) · [SPEC-V3-03](./SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-04](./SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [双旗舰应用设计总览](../../design/flagship-apps/README.md)

---

## 1. 现状审计（Grounded Current-State Audit）

核对自 `HEAD 558a51a`：

| 子系统 / 文档 | 精确路径与当前状态 | 当前真实缺口 |
| --- | --- | --- |
| 真实旗舰应用 | 仓内无 `apps/` 目录 | 0 个真实可传播自举旗舰应用（仅 `examples/forma-workbench` 组件展厅） |
| 产品定位与 Gate 档案 | `docs/project/INSTANCE.md` | 问卷项与 `G1–G5.5` 多处仍为 `UNKNOWN` / `pending`，未回填 2026-12-27 三锚战略 |
| 过期架构文档与 ADR | `docs/architecture/ai-native-harness-and-governance.md`（`:98,127-130,183,696,832`）、`FORMAUI-ARCHITECTURE-MASTER.md`、`docs/adr/ADR-H01..H06` | 仍大段引用已删除的 `crates/forma-harness` 与旧 L6 层级 |
| Agent 可发现性 | `.well-known/skills/index.json`（仅 `1` 行 / `140` 字节，仅列 `forma-kernel`）；根目录无 `llms.txt` | 外部 AI Coding Agent 无法一站式发现完整 Skills、Recipes 与 CLI |
| 开源根目录文件 | 根目录缺 `LICENSE-MIT`、`LICENSE-APACHE`、`CONTRIBUTING.md`、`SECURITY.md` | `Cargo.toml` 已声明 `MIT OR Apache-2.0`，但缺独立许可全文与贡献/安全策略 |
| `crates.io` 发布标记 | `forma-design`、`forma-layout`、`forma-rust-dsl`、`bindings/forma-uniffi` 的 `Cargo.toml` 仍为 `publish = false` | 外部 Rust 开发者无法直接 `cargo add` 关键组件 |
| CI Action 与基准 | `.github/workflows/` 仅 `ci.yml` 与 `e2e-cron.yml` | 缺可复用 `forma-test` GitHub Action 与对 Playwright/Electron 的公开速度/Token 基准 |

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| `crates/forma-harness` 过期叙述与 `ADR-H01..H06` 活跃状态 | `docs/architecture/ai-native-harness-and-governance.md`、`docs/adr/ADR-H01..H06` | 顶部标注 `Superseded by ADR-018 / ADR-024` 并重写摘要指向 `forma-ax` + `forma-cli` | 消除新贡献者与 Coding Agent 的架构幻觉 |
| 4 处残留 `publish = false` | `crates/{forma-design,forma-layout,forma-rust-dsl}/Cargo.toml`、`bindings/forma-uniffi/Cargo.toml` | 配置完整 `description`/`repository`/`readme`/`categories`/`keywords` 并开放 `crates.io` 预发 | 打通外部真实生态采用通道 |

---

## 3. 核心架构与精确 API 契约

### 3.1 旗舰应用 #1：`Forma-Inspect`（`apps/forma-inspect/`）

完整功能域/非功能域拆分、产品设计与技术设计见 [FORMA-INSPECT-PRODUCT-AND-TECH-DESIGN.md](../../design/flagship-apps/FORMA-INSPECT-PRODUCT-AND-TECH-DESIGN.md)。

MCP Server 与 AI Agent 桌面实时调试器（复用 `recipes/`、`CORE_WIDGET_META` 与 `LiveAxBridge`）：
- **核心视图**：`TreeView`（节点层级与 DirtyFlags）、`DataTable`（MCP 工具调用/遥测流水）、持久化增量语法高亮 `LogViewer`（协议 JSON/JSONL 实时过滤）、`CommandPalette`（`Cmd/Ctrl+K` 快捷跳转）、`HitlApprovalCard`（高风险操作人工审批与审计哈希展示）。
- **自举自审查**：内嵌 `#[cfg(feature = "mcp")] LiveAxBridge`，允许外部 `forma attach` 审查 `Forma-Inspect` 自身 UI 树与 APCA/EI 合规性。
- **性能与跨端预算**：stripped release 二进制 **`< 8 MB`**；稳态 RSS **`< 30 MB`**；覆盖 macOS / Linux (Wayland) / Windows / HarmonyOS PC `2in1`。

### 3.2 旗舰应用 #2：`Forma-HMI-Twin`（`apps/forma-hmi-twin/`）

完整功能域/非功能域拆分、产品设计与技术设计见 [FORMA-HMI-TWIN-PRODUCT-AND-TECH-DESIGN.md](../../design/flagship-apps/FORMA-HMI-TWIN-PRODUCT-AND-TECH-DESIGN.md)。

单套 Rust 领域模型与视图层，双目标编译：
- **`device` 目标（RPi DRM/KMS + `embedded_hmi_pack`）**：工业/边缘设备屏，触控 + 旋钮导航，`BitmapFont` 清晰显示中文指标，`|Lc| >= 75` 高对比度。
- **`console` 目标（macOS/Linux/Win/HarmonyOS 桌面或平板）**：伴侣诊断控制台，通过 MCP 读取设备遥测，执行受 `HitlLedger` 保护的参数校准事务。
- **HIL 验证**：附 `apps/forma-hmi-twin/hil/test_hmi_twin.py`，使用 `SPEC-V3-03-R5` 的 Python `HilHarness` 自动化回归关键报警、旋钮焦点与 HITL 审批流程。

### 3.3 文档治理、Agent 可发现性与开源规范

- `docs/project/INSTANCE.md`：回填 `PROJECT_NAME`、三锚定位、MIT/Apache-2.0 许可、核心指标树与已拍板决策日期（`2026-12-27`）。
- `.well-known/skills/index.json`：登记全量可用模块 Skills（`forma-kernel`, `forma-design`, `forma-ax`, `forma-cli`, `forma-rust-dsl`, `recipes` 等），总 `chars <= budget_chars`（可按需扩展预算字段并校验）。
- 根目录 `llms.txt`：精炼索引架构原则、Quick Start、13 CLI 命令、6 Recipes、Core API 入口与安全约束。
- 根目录开源标准件：`LICENSE-MIT`、`LICENSE-APACHE`、`CONTRIBUTING.md`（含 4 步工作流与 PR 门禁）、`SECURITY.md`（漏洞披露渠道与 `unsafe`/HITL 边界）。

### 3.4 `forma-test` GitHub Action 与 `crates.io` 拓扑发布

- `.github/actions/forma-test/action.yml`：封装无头矩阵测试（`--matrix-dlp`、`--scale 1.0,2.0,3.0`、`<2k token` 失败诊断包上传）作为可复用 Composite Action。
- 公开基准报告 `docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`：相同 CRUD + Form + Modal 场景下冷启动时间、内存 RSS、无头单测耗时与快照 Token 消耗对照（可复现命令）。
- `crates.io` 拓扑发布顺序：`forma-kernel` → `forma-layout` / `forma-text` / `forma-render` / `forma-design` → `forma-runtime` / `forma-platform` / `forma-rust-dsl` / `forma-runtime-ts` → `forma-ax` / `forma-cli` → `forma-uniffi`。

### 3.5 `v1.0` 公共 API 契约冻结（`ADR-025`）

- 新增 `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` 锁定以下 4 个稳定性边界：
  1. `forma-kernel`：`NodeId`, `DirtyFlags`, `FormaError`, `SceneItem`, `ImageBuffer`, `NodeTable<T>`, `Signal`/`Memo`, `CommandRegistry`, `HitlLedger`。
  2. `forma-design`：`DTCG 2025.10` token schema、`ColorRole`, `TextRole`, `IconId`, `PackSpec`, `ComponentMeta`。
  3. `forma-ax`：11 核心 MCP 工具名称与 JSON Schema、`"ui-state-not-instructions"` 信封、`@eN` 紧凑协议、EI-01..08 编码。
  4. `FUIC v2` / `FUEV v2` 线上字节协议（魔数、版本、opcode 表与黄金字节快照测试）。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V3-05-R1**：MUST 在 `apps/forma-inspect/` 交付可自审查（`LiveAxBridge`）的桌面 MCP 调试器，含 `TreeView`/`DataTable`/`LogViewer`/`CommandPalette`/`HitlApprovalCard`，stripped 二进制 `< 8 MB` 且稳态 RSS `< 30 MB`。
- **SPEC-V3-05-R2**：MUST 在 `apps/forma-hmi-twin/` 交付单仓双端（RPi DRM/KMS + 桌面/鸿蒙伴侣台）参考系统，内置 HITL 参数校准与 Python UniFFI HIL 测试脚本。
- **SPEC-V3-05-R3**：MUST 同步更新 `docs/project/INSTANCE.md`、归档/重写 `ai-native-harness-and-governance.md` 与 `FORMAUI-ARCHITECTURE-MASTER.md` 清除 `crates/forma-harness` 过期叙述，并将 `ADR-H01..H06` 标记为 `Superseded by ADR-018/ADR-024`。
- **SPEC-V3-05-R4**：MUST 扩展 `.well-known/skills/index.json`、生成根目录 `llms.txt`，并补齐根目录 `LICENSE-MIT`、`LICENSE-APACHE`、`CONTRIBUTING.md`、`SECURITY.md`。
- **SPEC-V3-05-R5**：MUST 移除 `forma-design`/`forma-layout`/`forma-rust-dsl`/`forma-uniffi` 的 `publish = false` 并通过拓扑 `cargo publish --dry-run`；MUST 交付可复用 `.github/actions/forma-test/action.yml` 与可复现对比基准报告。
- **SPEC-V3-05-R6**：MUST 起草 `ADR-025` 冻结 `forma-kernel`/`forma-design`/`forma-ax`/`FUIC v2` `v1.0` 契约，并提交不可静默破坏的黄金快照测试。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

- **SPEC-V3-05-AC1**：`cargo build --release -p forma-inspect`（stripped）产物体积 `< 8,388,608` 字节（`8 MiB`）；无头/Wayland 实测 RSS `< 30 MB`；`forma attach` 可连接并读取其自身 `@eN` 树。
- **SPEC-V3-05-AC2**：`apps/forma-hmi-twin` 同时通过 `--features device` 与 `--features console` 构建，且 `pytest apps/forma-hmi-twin/hil/test_hmi_twin.py` 通过 HITL 审批阻断与放行断言。
- **SPEC-V3-05-AC3**：`rg "crates/forma-harness" docs/architecture/` 仅出现在明确的历史归档说明中；`docs/adr/ADR-H01*.md`..`ADR-H06*.md` 头部均含 `Superseded`。
- **SPEC-V3-05-AC4**：`.well-known/skills/index.json` 合法 JSON 且每个 `path` 均真实存在；根目录 `LICENSE-MIT`、`LICENSE-APACHE`、`CONTRIBUTING.md`、`SECURITY.md`、`llms.txt` 全部存在且非空。
- **SPEC-V3-05-AC5**：`cargo publish --dry-run -p <crate>` 按 L0→L4 拓扑检查 4 个目标 crate 均无缺失元数据错误（`publish = false` 已移除）。
- **SPEC-V3-05-AC6**：`.github/actions/forma-test/action.yml` 通过 YAML 语法校验，并在 CI 演练中成功产出无头测试结果与 `< 2,000 token` 诊断包。
- **SPEC-V3-05-AC7**：`docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md` 包含可复现测量脚本与冷启动/RSS/耗时/Token 四项对比数据表。
- **SPEC-V3-05-AC8**：`ADR-025` 与黄金契约测试覆盖 `FUIC v2` 魔数/opcode、`forma-ax` 11 工具 schema 与 `forma-kernel` 核心枚举/错误码；任意未批准破坏性变更触发测试红灯。
- **SPEC-V3-05-AC9**：`cargo run -q -p forma-cli -- arch-lint` 确认核心 `crates/` 数量仍严格为 `11`，且 `test $(wc -m < AGENTS.md) -le 3000`。

---

## 6. 安全、性能与平台边界约束

- **开源合规**：`crates.io` 发布前须核对所有传递依赖许可证兼容 `MIT OR Apache-2.0`（拒绝 GPL/AGPL 进入默认特性树）。
- **供应链安全**：`.github/actions/forma-test` 固定工具链版本并最小化 `permissions: contents: read`；禁止在 Action 中泄露宿主敏感环境变量。
- **零范围反弹**：旗舰应用开发过程中发现的通用缺失能力若须回流核心 crate，必须走 `ADR-017` 必要性审查，禁止塞入业务专用 Widget。
