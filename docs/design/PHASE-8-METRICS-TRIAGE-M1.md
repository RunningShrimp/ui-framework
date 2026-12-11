# PHASE-8-METRICS-TRIAGE-M1：metrics report 元环分诊矩阵(§6.3)自动检测 M1

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.3、§5.3。
关系:与 `PHASE-8-META-TRIAGE-M1`(手工 `forma metrics triage` 查表,79498c7)互补——本模块由 trailer 遥测**自动检测**信号,根因/动作文案**复用** `crate::triage::triage` 同一张矩阵表,不设第二套口径(step_spike→OverConstraint 行、token_spike→Pass1DownTrrStable 行;self_heal_storm 为 §5.4 升级前预警,矩阵无对应行,文案内联)。

## 1. 目标与非目标

- **目标**:在 `forma metrics report` 的 json/md 输出中新增「元环分诊」段——由窗口内 trailer 遥测(`TelemetryRecord`)确定性推导「异常信号 → 优先根因假设 → 元环修正动作」,对齐 §6.3 矩阵中仓库内可判定的子集。纯信息性,不改 exit code(恒 0),不动门禁。
- **非目标**:DER/HCE/VT/Churn14d 需 CI webhook、对照评测、PR 时间线、git blame 等外部数据源,M1 不实现采集,只输出 `insufficient` 清单声明不可判定行(零幻觉:不猜不报)。

## 2. 分诊规则(确定性,纯函数)

输入:`records: &[TelemetryRecord]`(窗口内 trailer 记录)。仅对 `agent_authored == true` 且 `steps`/`tokens`/`self_heals` 有值的记录取样。

阈值常量(规范出处标注在代码 `///`):

- `TRIAGE_MAX_STEPS_MEDIAN: u64 = 25`(§5.3 单任务步数预算 max_steps)
- `TRIAGE_MAX_TOKENS_MEDIAN: u64 = 120_000`(§5.3 token 预算 120k)
- `TRIAGE_MAX_MEAN_SELF_HEALS: f64 = 2.0`(§5.3 自愈上限 3 次;均值 2 = 熔断前预警)
- `TRIAGE_MIN_SAMPLE: usize = 3`(低于 3 条有效记录一律 insufficient,防小样本误报——§6.3 防过约束)

判定(样本不足时全部 insufficient;否则逐条):

| 信号 | 条件 | 根因假设(§6.3) | 修正动作(§6.3) |
| --- | --- | --- | --- |
| `step_spike` | median(Harness-Steps) > 25 | 切片过大或某条 Lint 规则误报率高(过约束) | 审计高频重试 fingerprint;收紧单任务切片;标红高误报规则并放宽/降级 Warn,用 FormaBench-50 验证 HCE 恢复正增益 |
| `token_spike` | median(Harness-Tokens) > 120k | 内环诊断文案晦涩或 llms-local 漂移致上下文稀释 | 重写对应错误 `suggested_patch` 文案;`forma docs --llms-txt --verify-sync`;拆分超大视图文件 |
| `self_heal_storm` | mean(Harness-Self-Heals) ≥ 2 | Doer 反复触碰同错误指纹,接近熔断 | 同指纹 ×2 触发 Escalation Brief(§5.4);Reviewer 清单补契约一致性核验 |

## 3. 代码落点

- `crates/forma-cli/src/metrics.rs`:
  - `pub struct TriageRow { signal, hypothesis, action: &'static str }`
  - `pub struct TriageReport { alerts: Vec<TriageRow>, insufficient: Vec<&'static str> }`
  - `pub fn triage(records: &[TelemetryRecord]) -> TriageReport`(纯函数,median 用排序取中位;mean 为 f64)
  - `render_json`/`render_md` 增参 `triage: &TriageReport`;JSON 顶层 `"triage":{"alerts":[{"signal","hypothesis","action"}],"insufficient":[…],"thresholds":{…}}`;MD 无 alerts 时不加段,有则加「## 元环分诊(§6.3)」,- INSUFFICIENT 行列出不可判定矩阵行(DER/HCE/VT/Churn14d/Pass@1)。
- `lib.rs` report 分支:`let triage = metrics::triage(&records);` 传入双渲染。

## 4. 测试

- `triage_quiet_when_budgets_respected`:steps=10、tokens=30k、self_heals=0×4 条 → alerts 空,insufficient 含 5 项。
- `triage_flags_step_and_token_spike` + `triage_flags_self_heal_storm`。
- `triage_insufficient_below_min_sample`:2 条记录全 insufficient。
- `render_outputs_embed_triage`:json 含 `"triage"` 与 signal 名;md 含「元环分诊」段(仅 alerts 非空时)。

## 5. 验收

`cargo test -p forma-cli` 全绿;mac 全量门禁;podman rust:1.99-trixie 交叉验证;`--format json/md` 冒烟可见分诊段。
