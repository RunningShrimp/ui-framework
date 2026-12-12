# PHASE-8 HCE COMMAND M1 — `forma metrics hce` 对照评测 Δ 计算

规范出处:ai-native §6.2——HCE = Pass@1(Full Harness) − Pass@1(Raw Shell),
MVP 红线 Δ ≥ +15 pp(同时记录 Token 节省倍数与中位步数,M2 范围)。
现状:`FormaBench` 双跑各落 bench-run 快照(pass1 字段),但没有命令把两份
快照相减成 Δ 并接进判定链;report 的 `hce_ge_15pp` 列只能靠外部证据文件手填。

## 方案

1. `forma metrics hce --full <bench-run.json> --raw <bench-run.json>
   [--save-evidence <path>]`:
   - 读两份快照(复用 `load_bench_snapshot`,缺失/损坏→`insufficient`);
   - `delta_hce_pp = (pass1_full − pass1_raw) × 100`(任一 pass1 缺失→
     `{"delta_hce_pp":null,"verdict":"insufficient"}`,exit 0,零幻觉);
   - `verdict = pass`(Δ ≥ 15,exit 0)/ `fail`(Δ < 15,exit 2);
   - `--save-evidence <path>` 把 `{"hce_pp": <delta>}` 原子写入 ExternalEvidence
     片段文件(merge_external 链可直接消费;只写这一个键,不覆盖其他证据字段
     ——若目标文件已是合法 JSON 对象则合并写入,否则新建)。
2. 输出 JSON:`{"pass1_full":…,"pass1_raw":…,"delta_hce_pp":…,
   "threshold_pp":15,"verdict":"pass|fail|insufficient"}`。
3. 解析挂在 `parse_metrics` 分支:`metrics hce` 后接子旗标,复用
   MetricsConfig 加 `hce_full/hce_raw/hce_save_evidence: Option<PathBuf>`。

## 验收

- 测试 +4(metrics.rs):`hce_delta_computes_pp_from_two_pass1`、
  `hce_delta_none_when_either_pass1_missing`、`hce_verdict_thresholds_at_15pp`、
  `hce_evidence_save_merges_into_existing_object`。
- 冒烟:两个临时快照 0.90/0.70 → delta 20.0 verdict pass exit 0;0.80/0.70 →
  10.0 fail exit 2;缺 pass1 → insufficient exit 0。
- 门禁:fmt/clippy/test + `gate.sh --with-linux` RESULT PASS。
