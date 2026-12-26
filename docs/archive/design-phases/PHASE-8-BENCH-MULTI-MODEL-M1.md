# PHASE-8 · Bench Multi-Model Gate M1（详设先行）

规范出处：`docs/architecture/ai-native.md` §6.2——`FormaBench` 新 Harness 变更须在 **≥2 个不同家族/档位基座模型** 上双跑（满配 Harness vs 无门禁裸 Shell 消融），仅当每个模型均 `Δ_HCE > 0` 且**无 Token 爆炸**才允许合入主干。

## 1. 目标与非目标

目标：`forma bench-multi` 子命令，输入每模型一组 `(name, full 信封, raw 信封)`（复用 `bench load_baseline` 校验的 JSON 信封），复用 [`compare`](crates/forma-cli/src/bench.rs:1147) 做逐模型 A/B（baseline=raw、candidate=full），聚合裁决：

- **模型数下限** `BENCH_MULTI_MIN_MODELS = 2`，不足 → 不判定（exit 4）。
- **逐模型通过条件**：`report.passed`（token 守卫 + 四 norm 回归守卫全绿）**且** `hce_proxy_pp > 0`；proxy 为 `None`（raw token 为 0，不可证）→ 该模型不通过（零幻觉：不可验证 ≠ 通过）。
- 聚合 `passed` = 全部模型通过；JSON/Markdown 渲染；任一不过 → 退出码 4（与 bench --gate/bench-compare 同表）。

非目标：不自动跑 bench、不调模型 API（双跑信封由外部流程产出后喂入）；`hce_proxy_pp` 仍是 token 确定性代理，§6.2 真 Pass@1 双跑留待有模型运行时的后续里程碑；不改 compare/bench-run 语义。

## 2. 实现落点

- `crates/forma-cli/src/bench.rs`：`MultiModelRow{name, report, hce_positive}` / `MultiModelReport{rows, passed}`；纯函数 `multi_model(&[(String, Envelope, Envelope)])`（name, full, raw）；`render_multi_model_json` / `render_multi_model_markdown`。
- `crates/forma-cli/src/lib.rs`：`Command::BenchMulti{models: Vec<(String, PathBuf, PathBuf)>, json}`；parse 子命令 `bench-multi`，旗标 `--model <name> --full <f> --raw <f>` 可重复三元组（缺任一报 usage）、`--json`；exec：逐对 `load_baseline` → `multi_model` → 渲染 → `passed ? 0 : 4`。

## 3. 验收与测试

- `multi_model_requires_two_models`、`multi_model_fails_when_any_model_hce_not_positive`、`multi_model_fails_when_unverifiable_zero_token_raw`、`multi_model_passes_when_all_models_positive_and_guards_green`、`bench_multi_parse_collects_repeatable_triples`、`bench_multi_exec_exit_four_on_failed_gate`（冒烟用 tmp 信封文件）。
- 门禁：`cargo test -p forma-cli --lib`、fmt/clippy `-D warnings`、`bash scripts/gate.sh --with-linux`。

## 4. 风险

信封 token_estimate 在 `finalize` 会重算——与 bench-compare 同口径：只消费已落盘信封、不再 finalize。浮点比较 `> 0.0` 用原始值不做 eps 修正（Δ=0 属"无增益"，规范红线本就要求 >0）。
