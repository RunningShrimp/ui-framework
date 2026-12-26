# PHASE-8-HARNESS-RUN-TESTS-M1 · `forma/run_tests` 切片测试执行 + Failure Artifact Bundle(M1 子集)

规范锚点:ai-native §2.3 族 4 L229(`forma/run_tests | ReadOnly | ≤ 2,000 tok | 运行指定切片 Tier 1 无头行为测试,失败时自动产出 Failure Artifact Bundle`)、§2.4 L271(exit 3 = 测试失败)、§4.5 L581-590(Failure Artifact Bundle 四件套)、§2.5(FormaDiagnosticEnvelope)。单源同构:核心下沉 `forma-harness`,CLI `forma test` 后续可换绑同一核心(M1 不动 CLI,避免双活)。

## 1. 范围裁决(M1)

- **切片映射**:与 PHASE-7-CLI-TEST-M1 同构 —— `slice` 即 crate 短名(`kernel` → `crates/forma-kernel`);存在性以 `<repo>/crates/forma-<slice>/Cargo.toml` 判定,不存在 → invalid(usage 语义)。slice 必填(规范措辞「指定切片」;全量运行不进 MCP 面)。
- **tier**:`1`(缺省)= `cargo test -p forma-<slice>`;`2` = 追加 `--tests`;`3` 不开放(MCP 面禁全量,防烧预算)。非法 tier → invalid。
- **seed**:可选,注入 `FORMA_TEST_SEED`(通道固化,确定性随机面 M2)。
- **执行**:Cargo 由外部进程执行;核心以可注入 runner(`&dyn Fn(&[String], Option<(&str,String)>) -> TestRunRaw`)测试,`RunTestsProvider` 默认 runner 用 `std::process::Command`。
- **Failure Artifact Bundle M1 子集**(§4.5 的可达子集,无头 harness 无事件流/无快照运行时):
  1. `summary.json` —— FormaDiagnosticEnvelope 形状的 M1 子集:`schema_version/tool/status/exit_code/slice/diagnostics[{code:"FORMA_TEST_FAILURE", slice, reason, context_snippet(log 尾部 ≤1,500 字符), suggested_patch("forma test --slice <s> --tier <t> 本地复现")}]/token_estimate`;字段齐备性 > 全字段伪造,M2 补 `node_id/four_axis_env/repro_seed`(随 §4.5 剩余件一起)。
  2. `raw.log` —— cargo 全量输出。
  3. `event_trace.jsonl` / `snapshot_compact.yaml` / `visual_diff.png` **defer M2**:需 engine 事件流与 @eN 快照运行时接入,M1 诚实留缺并在 summary.json `deferred:[...]` 声明,不伪造空件。
  - 目录:`<repo>/.forma/artifacts/<run-id>/`;run-id 缺省 `<slice>-t<tier>-<unix秒 16 进制>`,核心函数接受显式 `run_id` 供测试确定性;成功运行不写任何 artifact。
- **输出**:人类可读统计段 + 逐件清单,2000 字符硬顶整行截断(同 arch_gate render_capped)。

## 2. 模块与测试

新增 `crates/forma-harness/src/run_tests.rs`;`lib.rs` `pub mod run_tests` + 导出 `RunTestsProvider/RunTestsCommand/TOOL_RUN_TESTS/execute as execute_run_tests`。

1. `unknown_slice_is_invalid` —— 不存在 slice → `FormaError::InvalidOperation`,不 spawn cargo。
2. `runner_builds_expected_command` —— tier1/tier2 参数序;seed 环境变量捕获(测试 runner 记录收到的 env)。
3. `tier3_is_rejected`(usage)。
4. `failing_run_writes_artifact_bundle` —— 注入失败 runner + 显式 run_id:断言 `.forma/artifacts/<run-id>/{summary.json,raw.log}` 存在、summary.json 含 `"status":"fail"` 与 `"code":"FORMA_TEST_FAILURE"`、`deferred` 三件在列。
5. `passing_run_writes_no_artifacts`。
6. `output_is_capped_at_2000_chars`。
7. `provider_lists_and_executes_readonly` —— list_tools 返回 `forma/run_tests` 且 `risk_tier=ReadOnly`;execute_tool 无 HITL proof 时被 `require_hitl_approval` 拒(与 arch_gate 同口径)。

## 3. 非目标

CLI 换绑同一核心(M2)、event_trace/snapshot/visual_diff 三件(M2)、Vitest/nextest、行为标签路由、确定性随机面(种子只通不消费)。
