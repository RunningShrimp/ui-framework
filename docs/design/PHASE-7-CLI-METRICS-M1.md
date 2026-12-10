# PHASE-7-CLI-METRICS-M1 · `forma metrics report` 六指标聚合与并发门禁

规范锚点:ai-native L261(`--window 14d|30d` `--format json|md` `--check-parallel-gate`,< 3 s)、§6.1 六大指标(TRR / Pass@1 / Churn14d / VT / HCE / DER)与 Git Trailer 遥测契约、§6.4 四级并发解锁门禁。

## 1. 范围裁决(M1)

六指标中 TRR / Pass@1 / VT / HCE 依赖 CI Webhook、PR 状态机与双周对照评测,**仓库内无数据源**——M1 不造假数字(沿袭 fix/check 的裁决纪律):无源指标输出 `value: null` + MVP/GA 目标值展示。M1 真算的:

- **Trailer 聚合**(§6.1 契约,数据源 `git log --format=%B --since=<window>`):commits、agent_authored(`Agent-Authored: true`)、sessions 去重数、`Harness-Steps` 求和、`Harness-Tokens` 求和、`Harness-Self-Heals` 求和;`Harness-Audit-Matrix: ci-N-passed` 解析为 audit 总通过数。
- **Churn14d 近似**:M1 以 `git diff <14d前HEAD..HEAD> --numstat` 总行数为分母不可得(需 blame 归因 AI 代码行,git blame 按行映射提交开销可控但 AI 归因依赖 trailer 历史完整)→ 同样 `null`,留 M2 blame 管线。
- **DER**:依赖 Issue Tracker 标签 → `null`。
- **并发门禁**(§6.4):确定性核算现有证据——`check_fast_ms` 用 `forma check --fast` 计时(M1 阈值 < 2000ms);`audit_clean` 跑 arch-lint;检查点回滚演练、TRR 等无源 → `unknown`。规则:任一 unknown 或不达标 → 维持 L0;L1 达标(check < 2s ∧ audit clean ∧ 其余 unknown 视为未证)仅输出 `L1_candidates` 不解锁(L1 本身还需回滚演练 100%,数据缺)。**M1 永不输出解锁结论**,只输出证据与差距——门禁是编排器职责。

## 2. 测试

1. parses_trailer_contract(样例 commit body → 六字段)。
2. window_filters_commits(纯函数 collect(trailers, window_days))。
3. json_and_md_render(json 含指标键;md 表格行)。
4. gate_holds_at_l0_when_unknown(无遥测 → level L0、非 unlock)。

## 3. 非目标

blame 归因 Churn、CI webhook 接入、FormaBench HCE 对照、Issue Tracker 对接、自动降级路径(§6.4 P0 逃逸降级,M2)。
