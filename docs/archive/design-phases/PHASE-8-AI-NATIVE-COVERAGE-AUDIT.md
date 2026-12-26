# PHASE-8-AI-NATIVE-COVERAGE-AUDIT · ai-native 规范逐节对账(截至 9c17034)

对账对象:`docs/architecture/ai-native-harness-and-governance.md`(§1–§8.3)。
方法:逐节 grep 实现证据(文件/提交),只记「已落地/部分/未落地」与证据指针,不写计划。

## §2 ACI/MCP 与无头 CLI 双接口

| 小节 | 状态 | 证据 |
| --- | --- | --- |
| §2.3 五大工具族 MCP | 已落地 | `crates/forma-cli/src/mcp_serve.rs`、`forma-harness`(code_view/code_edit/docs_tools/run_tests/checkpoint+observations 折叠);HITL 审批盾 `arch_gate.rs::require_hitl_approval`(RiskTier 分级,checkpoint/edit 均要求 proof) |
| §2.4 CLI 命令契约/退出码 | 已落地 | `forma-cli/src/lib.rs` EXIT_* 常量;checkpoint/breaker/guard/escalate/audit/fix/check/test/docs/metrics/bench 系全接;Trip=6、fail=4 |
| §2.5 结构化诊断信封 | 已落地 | FormaError + 各子命令 `--json` 单行信封 |

## §3 垂直切片门禁与棘轮

- `arch_lint.rs` 六层 DAG 门禁 + `audit --matrix ci/full`(37028ba);棘轮 `ratchet.rs`
  (单调收紧/回填 M1–M3:ffa24fd/9ceab62/25839ae/29e05f7)。
- 未落地(跨出 harness 章,属 lint 插件与切片拓扑样板):`@formaui/lint` Oxlint 插件、
  业务 `features/<slice>/manifest.toml` 样板仓。

## §4 行为优先无头测试引擎

- `test_runner.rs`(无头 runner)、`suite.rs`(FormaBench-50,M1 233 里程碑)、
  `bench.rs` compare/multi_model(ΔHCE 对照,M1 68d22ed)、`injection.rs`(反注入对抗)。
- 未落地:双前端行为 DSL 全集与 EI 断言器矩阵(属 forma-ax/测试 DSL 章,Phase 3 红线)。

## §5 沙箱、三级检查点、熔断与升级

| 能力 | 状态 | 证据 |
| --- | --- | --- |
| Level A Shadow Refs | 已落地 | `forma-harness/src/checkpoint.rs`+`git.rs`(盘点:PHASE-8-CHECKPOINT-SHADOW-M1.md) |
| Level B 内核 CheckpointId | 已落地 | `forma-kernel/src/transaction.rs`;任务循环自动接通:AutoAnchor(66ea3ae)+Session 钩子(1917adc,PHASE-8-CHECKPOINT-AUTO-M1/M2) |
| Level C 状态机/租约 | 已落地 | `lease.rs`(JSON 载体,规范 sqlite 的偏离已注释留痕) |
| 四维熔断 | 已落地 | `breaker.rs`(5f0c5bc+M2 a40320a 配置覆盖) |
| Trip→回滚闭环 | 已落地 | `guard.rs`(9c17034) |
| checkpoint finalize 整理 | 已落地 | `GitRepo::finalize`(0a13d45) |
| 有界人工升级 | 已落地 | `escalate.rs`(dd09109)+EXIT_ESCALATION=6 |
| Doer/Reviewer 分离判定 | 已落地 | 打回/二次否决判定在 `session.rs`;职责门禁 set_roles(自审→SelfReviewBlocked)+打回联动 repeat_fingerprint 熔断(987d9ca,PHASE-8-ROLE-GATE-M1) |
| 纵深沙箱(Worktree×Microsandbox) | 部分 | `worktree.rs` 有;Microsandbox 编排未落地(podman cross-check 覆盖构建/测试面) |

## §6 六大 AX 指标与元环

- `metrics.rs` 采集/report/check(L1 等级化,unknown 项显式 der/p0/vt)、`trr`(三池)、
  `triage.rs`(元环分诊+外部证据回显,evidence 基线 78fab7f)、promote 棘轮/churn 恶化
  检测(549873a/e8737a1)、`--check-parallel-gate`(L1 两列实测,946 行)。
- 双周多模型 HCE 编排:本地 cron 骨架已落(`bd2eb04`,PHASE-8-HCE-CRON-M1);远端 CI
  侧实跑与 VT 压降/DER/P0 真实外部数据源接入为运维挂起项(见结论)。

## §7 零幻觉与 AGENTS.md 契约

- `docs --llms-txt`(M1)、`agents --check`(≤3000 字符,e5e3e91)、skills-index/SKILL 卡、
  详设先行纪律(本仓库流程)。

## §8.3 Phase 红线判读

- Phase 1–2(确定性底座/棘轮):**满足**(无头测试+DAG 门禁+棘轮全绿,`< 1.5 s` 由
  check fast 实测列守护)。
- Phase 3 红线:FormaBench-50 ΔHCE≥+15pp 已有对照门(bench-multi gate,阈值 2 模型/逐模
  型正增益);**+15pp 阈值本身未作为默认门**(bench-multi 允许自定义 raw,护栏在
  report 棘轮)。压缩率>90%、注入 100% 拦截:两项量化指标已实测并进 `judge_parallel_gate`
  三态判定(`injection_intercept` / `snapshot_compact_ge_090`,PHASE-8-PHASE3-REDLINE-MEASURED-M1)。
- Phase 4 红线:L2 并发解锁(TRR≥85%/Pass@1≥75%/Churn<12%/VT≥60%/DER<2%)——采集与
  判定函数在(`judge_parallel_gate`),外部真实数据未接,当前 L1。

## 结论

ai-native harness 章工具面(§2/§5/§6 采集与判定/§7/§8 判读)已闭环;代码侧缺口已
清零(Level B 自动接通 66ea3ae/1917adc、Doer/Reviewer 联动 987d9ca、量化红线
PHASE-3-REDLINE-MEASURED)。剩余缺口均属「接外部系统」的运维项,不在框架代码内:
①外部真实数据源(§6 DER/P0/VT);②双周 HCE 远端 CI 实跑;③Microsandbox 编排;
④VoiceOver 手测。列入 Phase 8 收口后的运维项。
