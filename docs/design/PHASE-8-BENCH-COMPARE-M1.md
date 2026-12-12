# PHASE-8-BENCH-COMPARE-M1 · `forma bench compare` A/B 对照门禁

## 1. 规范依据与范围
- 出处:`docs/architecture/ai-native-harness-and-governance.md` §6.2——FormaBench 升级核心规则/AGENTS.md/MCP 工具/基座模型时强制 A/B 评测,仅当 **Δ_HCE > 0 且无 Token 爆炸** 才允许合入主干。
- 本里程碑落地**确定性对照门禁**:对两份 `forma bench` 信封 JSON(基线 vs 候选)做机器可读对比,输出守卫判定。多模型双跑的编排属流程纪律,不由本命令承担(§6.2 明示)。
- 非目标:不跑 bench、不产生信封(消费方自备两份 `bench report --json` 产物);不改 bench 棘轮逻辑。

## 2. CLI 契约
```
forma bench-compare --baseline <a.json> --candidate <b.json> [--json]
```
- 新独立子命令 `bench-compare`(与 `bench-suite` 命名先例一致;不改 `bench` 现有旗标表)。
- 缺任一路径 → usage exit 1;文件缺失/坏 JSON → `BenchError::Io` exit 1(复用既有 From 映射)。
- 两份文件均走 `bench::load_baseline`(同一 schema 校验)+ `finalize`。
- 退出码:守卫全过 = 0;任一守卫违反 = 4(性能/预算红线,与 `bench --gate` 同表)。`--json` 输出单行信封(§2.4),缺省 Markdown。

## 3. 判定模型(全部确定性,无阈值魔法——常量见 §5)
1. **Token 守卫(无 Token 爆炸)**:`candidate.token_estimate / baseline.token_estimate ≤ TOKEN_EXPLOSION_RATIO(1.5)`。基线为 0 时该守卫按未测(`unknown`)处理,不 fail。
2. **性能守卫(Δ 性能不退化)**:对四个校准化无量纲指标(`frame_p99_norm / ttff_norm / frame_p95_norm / resize_p99_norm`),`candidate / baseline ≤ PERF_REGRESSION_RATIO(1.25)`。任一侧为 0(旧基线缺字段)该行 `unknown`,不 fail——归一化字段 1.1/1.2 起才出现。
3. **Δ_HCE 代理**:HCE 是人工协作增益,需对照实验;本命令输出其确定性代理 `hce_proxy_pp = (base_tokens - cand_tokens) / base_tokens * 100`(候选诊断输出更省 token 记为正增益),仅报告不判定——判定依据 §6.2 属多模型双跑流程,M1 不越权。

## 4. 输出
- Markdown:`## bench compare` + token 行 + 逐指标表(指标/基线/候选/比值/判定 pass|unknown|FAIL)+ 结论行。
- JSON:`{"tool":"bench-compare","exit_code":N,"token_base":u32,"token_candidate":u32,"token_ratio":f64|null,"token_guard":"pass|unknown|fail","hce_proxy_pp":f64|null,"perf":[{"key":...,"base":f64,"candidate":f64,"ratio":f64|null,"verdict":"pass|unknown|fail"}],"passed":bool}`(单行)。

## 5. 常量(护栏,改动须先改规范走 ADR)
- `BENCH_COMPARE_TOKEN_EXPLOSION_RATIO: f64 = 1.5`
- `BENCH_COMPARE_PERF_REGRESSION_RATIO: f64 = 1.25`

## 6. 实现落点
- `crates/forma-cli/src/bench.rs`:`CompareVerdict` 枚举(pass/unknown/fail)、`PerfCompareRow`、`CompareReport{token_base,token_candidate,token_ratio,hce_proxy_pp,token_guard,perf_rows,passed}`、`pub fn compare(baseline:&Envelope, candidate:&Envelope)->CompareReport`(纯函数,可单测)、`render_compare_markdown`、`render_compare_json`。
- `crates/forma-cli/src/lib.rs`:`Command::BenchCompare(bench::CompareArgs)`;`parse_bench_compare`;执行臂 load 两文件→compare→渲染→退出码;usage 文案更新。
- 测试(bench.rs `mod tests`):token 爆炸 fail / token 减少代理为正 / 归一化退化 1.3× fail / 旧基线(全 0)全 unknown / JSON 信封字段齐全 / 退出码映射。
