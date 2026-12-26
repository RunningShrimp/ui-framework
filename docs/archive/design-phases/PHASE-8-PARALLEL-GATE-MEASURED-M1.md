# PHASE-8 · 并行门禁实测回填 M1(report 路径接入本地代理指标)

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.4。

## 现状勘误(设计更正留痕)
`judge_parallel_gate` 已在早前里程碑全量实现(L0–L3 全门槛、P0 降级、逐级三态三列证据),`PHASE-8-PARALLEL-GATE-M1.md` 草案与其重复,**该草案作废,本文取代之**。真正的缺口是数据接线:`lib.rs` report 分支在无 gate 文件时走 `check_parallel_gate(None, true)`(M1 兼容入口,恒 L0、恒把 trr/pass1/churn/vt 记 unknown),即使 R255–R257 的本地代理已能实测 trr/churn/vt。

## 目标
report 主路径把本地可实测代理喂进 `GateInputs`,让 `parallel_gate` 三列如实反映:
- `trr` ← `trr_overall(trr_rows(repo, window))`(与 measured 同源);
- `churn_14d` ← `measure_churn`(已算,复用变量);
- `vt_median_min` ← `vt_seconds / 60`;
- `pass1` ← bench(已有 `bench.as_ref().and_then(|b| b.pass1)`);
- `check_fast_ms`/`audit_clean` 维持现状(audit_clean: Some(true) 来自 audit_passed_total 判定口径不变;checkpoint_drill/der/hce/p0 无源仍 unknown);
- 窗口天数:本地代理是即时采样,`window_days` 不臆造,保持 None(unknown,L2 不放行——符合"连续 14 天滚动窗口"规范,单次快照不解锁)。

## 实现(仅 lib.rs report 分支 + 1 个新测试)
`None =>` 臂改为:构造 `GateInputs{check_fast_ms: None, audit_clean: Some(true), trr, churn_14d, pass1, vt_median_min, ..default}` → `judge_parallel_gate`。
抽出 `report_gate_inputs(trr: Option<f64>, churn: Option<f64>, vt_seconds: Option<f64>, pass1: Option<f64>) -> GateInputs`(纯构造,可测)。**不改 `check_parallel_gate`(CLI 兼容入口,M1 裁决注释保留)。**

## 测试
- `report_gate_inputs_maps_proxies_to_judge_fields`(四映射断言)
- `judge_with_report_proxies_stays_l0_but_resolves_columns`(trr=1.0/churn=0.97/vt=900s → passed 含 trr_ge_085? 否——trr≥0.85 应 passed,churn 0.97>0.12 应 failed,vt 15min failed,列不再全 unknown)

## 门禁
cargo test -p forma-cli --lib → fmt/clippy → gate.sh → --with-linux → 提交。
