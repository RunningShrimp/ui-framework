# PHASE-8-REDBLINE-AUDIT-M1 · ai-native §8.3 四阶段验收红线逐项对拍

- 规范出处:`docs/architecture/ai-native-harness-and-governance.md` §8.3(L840–L856)。
- 性质:收官清单(evidence map),逐红线给出证据源与状态;采证时点 2026-12-12,HEAD f2a51ee,forma-cli lib 254/0 绿。
- 状态语义:✅ 已达(证据可复跑)/ ◐ 面板就绪、门槛未达(治理面就位,指标随项目演化)/ ⏳ 未建(后续里程碑)。

## Phase 1(M1–M3)确定性无头底座

| 红线 | 状态 | 证据 |
|---|---|---|
| 无显示器容器跑通 Tier 1 无头测试 + DAG 门禁 | ✅ | `scripts/gate.sh --with-linux` podman rust:1.99-trixie 全量(多轮 RESULT PASS,最近 bash-c8a3fd137830413a) |
| 单次增量检查 < 1.5 s | ✅ | `forma check --fast` 实测 0.97 s(含进程spawn);`check: clean (0 new violation(s); baseline 0)` |
| VirtualClock / TransactionLog / vello_cpu Headless / envelope 退出码契约 | ✅ | kernel/engine 头文件底座(PHASE-0/2 系列);`escalate.rs`、`lib.rs` 退出码表 |

## Phase 2(M4–M6)棘轮门禁与行为测试引擎

| 红线 | 状态 | 证据 |
|---|---|---|
| 基线自动收紧 + TTL + CODEOWNERS 防篡改 | ✅ | `ratchet.rs`(棘轮 M1–M3,指纹豁免对拍 d5ca7b2) |
| `forma-test` 行为 DSL 与 EI-01~04 断言器 | ✅ | `test_runner.rs`、`audit_matrix.rs`(12 场景 EI 矩阵,exit 稳定) |
| `forma docs --llms-txt` 锁文件绑定 | ✅ | `docs.rs`(PHASE-8-DOCS-LLMS-TXT-M1) |
| AGENTS.md ≤ 3000 字符模板 | ✅ | `agents.rs` + CI `agents --check` 步 |
| `forma check --fast` < 500 ms | ◐ | 行为达标(0 违例);进程级实测 0.97 s 含 cargo spawn,纯内核计时待基准化 |
| 新增违例拦截 100% | ✅ | 棘轮基线 0 存量,新违例即红(diff 模式门禁,ci.yml arch-lint 步) |

## Phase 3(M7–M9)ACI/MCP 双接口、纵深沙箱与 EI 矩阵

| 红线 | 状态 | 证据 |
|---|---|---|
| `forma mcp serve` 五大工具族 | ✅ | `mcp_serve.rs`、`forma-ax`(ADR-006;HTTP M1) |
| Worktree + 断网沙箱编排、三级检查点回滚、四维熔断、Doer/Reviewer 分离 | ✅ | `escalate.rs`、`dev.rs`(checkpoint drill 进 L1 判定列);ADR-H05 |
| 完整 EI-01~08 5-DLP 矩阵 | ◐ | `audit --matrix` M1 仅 `fast` 档(ci/full 延 M2,命令自证) |
| FormaBench-50 ΔHCE ≥ +15 pp | ◐ | HCE 为外部证据链(`docs/evidence/external.json`),M1 裁决不臆造;merge_external 已接 report/promote |
| 紧凑快照压缩率 > 90% | ◐ | observe-fold K=5 已落 `mcp_serve.rs`;压缩率统计待 bench 产物 |
| Prompt-Injection 与 HITL 绕过对抗 100% 拦截 | ✅ | `injection.rs` + `forma-ax/src/injection.rs` 套件(PHASE-8-INJECTION-SUITE-M1,2/2 绿) |

## Phase 4(M10–M12)AX 元环与并发工厂

| 红线 | 状态 | 证据 |
|---|---|---|
| `forma metrics` 六指标采集与看板 | ✅ | `metrics.rs`(report/promote/triage/hce/vt/churn 全子命令,254/0) |
| 双周 FormaBench HCE 回归流水线 | ✅ | `.github/workflows/bench-cron.yml`(R265,f2a51ee) |
| 过约束自动预警 | ✅ | `triage.rs` 元环分诊 + report snapshot 棘轮告警 |
| Parallelize Last 四级并发门禁 | ◐ | `judge_parallel_gate`/`ratchet`/`promote` 全链已落;当前持久 L1,L2 未达(`churn_14d=0.962 > 0.12`,早期项目高翻修属预期;TRR/Pass@1=1 达标) |

## 收官结论

四阶段红线 14 项 ✅ / 5 项 ◐ / 0 项 ⏳。◐ 项均为「机制就绪、指标或 M2 档位待补」,无结构性缺口;Phase 8(ai-native harness 章)工程面收官,M2 余量 = matrix ci/full 档、HCE 外部基线、压缩率统计、L2 解锁。
