# PHASE-8-REPORT-EVIDENCE-ATTRIB-M1 · report unknown 项外部证据归因

## 目标

`forma metrics report` 的 `unknown` 列表(der/hce/vt 等无源项)此前只有名字,读者无法知道"缺数据从哪来"。本里程碑把外部证据三态评级(R271 `EvidenceStatus`)接入 report 输出:md 增一行 `External evidence`、json 信封 `parallel_gate` 增 `external_evidence` 字段,使 unknown 归因到 `evidence-absent / evidence-baseline-partial / evidence-baseline-complete` 三态之一。

## 非目标

- 不改变判定:unknown 仍 unknown,评级只回显(ai-native §6 零幻觉原则)。
- 不改 render_md/render_json 签名:注入走既有 `warnings: &[String]` 通道,由执行层(`lib.rs` Command::Metrics 默认 report 路径)在调用前追加一条 `external_evidence=<flag>` 警示行。
- triage 的证据行 R271 已落,不重复。

## 实现

1. `lib.rs` report 执行路径:evidence 文件 = `config.external_evidence` 或 `metrics::DEFAULT_EXTERNAL_EVIDENCE`;`metrics::evidence_check(&path).map(EvidenceStatus::flag).unwrap_or("evidence-absent")`,将 `format!("external_evidence={flag}")` 追加到 warnings 尾部(评级失败按 absent 处理,不因证据文件损坏阻断 report,损坏原因已被 evidence --check 显式报错覆盖)。
2. 无新测试函数:归因只是 warnings 通道的既有行为(`render_outputs_embed_snapshot_warnings` 已覆盖 warnings 透传),行为验证走 CLI 冒烟 + 全量门禁回归;report 快照 schema 未变(warnings 本就是自由文本数组)。

## 门禁

`cargo test -p forma-cli --lib` → fmt → clippy(-D w) → 冒烟 report md/json 含 `external_evidence=` → `scripts/gate.sh --with-linux`。
