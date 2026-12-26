# PHASE-8-ESCALATION-BRIEF-M1 详设 · `forma escalate`(ai-native §5.4)

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.4「有界人工升级协议」+ §2.4 退出码表第 6 行。

## 目标

Harness 触发熔断(步数/Token)、连续 2 次相同失败指纹、`governance-change`、`Destructive` 缺 HITL 证明或 Reviewer 二次否决时,严禁倾倒数万行日志,而是产出**严格 1 页内(人类 ≤2 分钟可决策)**的结构化升级简报,以确定性退出码 `6 ESCALATION_REQUIRED` 挂起任务。本里程碑把该协议落地为无头 CLI 命令。

## CLI 契约

```
forma escalate --task-id <id>
               --reason repeat-fingerprint|budget-exhausted|governance-change|
                        destructive-needs-hitl|reviewer-second-reject
             [ --fingerprint <fp> ] [ --checkpoint <id> ]
             [ --steps <n> ] [ --tokens <n> ] [ --elapsed <secs> ]
             [ --passed <item> ]…           # 已验证通过项,可重复
             [ --blocking <text> ]          # 精确阻塞点(必填语义,缺失 WARN)
             [ --hypothesis <text> ]        # 根因假设
             [ --diff-stat <text> ]         # 最小差异(如 "+34/-8, 仅 features/x")
             [ --evidence <path> ]          # 视觉/遥测证据路径
             [ --option <text> ]…           # 建议决策选项,可重复
             [ --json ] [ --artifact-dir <dir> ]
```

- 成功渲染简报 ⇒ 输出到 stdout,退出码恒 `EXIT_ESCALATION`(6);编排器以非 0 感知挂起。
- 缺 `--task-id` 或 `--reason`、未知 reason 值 ⇒ `CliError` exit 1(环境/参数错,非升级语义)。
- `--json`:输出 `{task_id, reason, exit_code, brief, brief_chars}` 单行 JSON。
- `--artifact-dir`:另落盘 `<dir>/<task-id>.md`,供 PR/工单附件。

## 简报预算(规范常量)

`ESCALATION_BRIEF_BUDGET_CHARS = 2000`(≈1 页 / ~500 Tokens,§5.4「1 页以内」的机器化判级)。超预算时**裁内容不裁骨架**:先截 `passed` 列表、再截 `options` 列表,每处截断追加 `(…N 项省略)`,正文段落单条超长则按字符截断加 `…`。最终若仍超预算,报告打印 WARN 行但退出码仍为 6(简报已可决策,超长不是失败)。

## 输出骨架(对齐 §5.4 模板)

```
## [FormaUI Escalation] 任务 #<task-id> 需要人工裁决(退出码 6)

- **触发原因**:<reason 中文标签>(<指纹/检查点补充>)
- **当前消耗**:<steps> 步 / <tokens> Tokens / 耗时 <elapsed>
- **已验证通过项**:<passed 列表,顿号连接;无则 (未提供)>
- **精确阻塞点**:<blocking 或 (未提供)>
- **根因假设**:<hypothesis 或 (未提供)>
- **最小差异与视觉证据**:Diff(<diff-stat>)| 证据 <evidence 或 (无)>
- **建议决策**:
  - [ ] <option 1>
  - [ ] <option 2>
  (无 option 时输出「(需人工给出决策,见阻塞点)」)
```

reason 标签映射:`repeat-fingerprint`→连续 2 次相同失败指纹(熔断);`budget-exhausted`→步数/Token 预算熔断;`governance-change`→修改棘轮/门禁规则;`destructive-needs-hitl`→Destructive 外部副作用缺 HITL 授权;`reviewer-second-reject`→Reviewer 二次否决。

## 实现面

- `crates/forma-cli/src/escalate.rs`:`EscalationReason` 枚举 + `EscalationBrief` 结构 + `render_brief(&brief) -> String` + `run_escalate_in(&config)`(纯函数渲染,便于测试与后续 MCP 工具复用);`format_elapsed(secs)`。
- `lib.rs`:`Command::Escalate(EscalationConfig)` + `"escalate"` 分派;退出码 `EXIT_ESCALATION`。
- 不改 kernel;零新增外部依赖(serde_json 已登记)。

## 测试(行为化命名,`#[cfg(test)]`)

1. `escalate_requires_task_id_and_reason` — 缺任一必填 ⇒ exit 1。
2. `unknown_reason_rejected_as_runtime_error` — 未知 reason ⇒ exit 1。
3. `brief_contains_all_template_sections` — 全字段输入,输出含 §5.4 七段标题与「退出码 6」。
4. `brief_budget_truncates_lists_not_skeleton` — 40 条 passed/option,输出 ≤2000 chars 且七个段落标题仍在。
5. `escalate_always_exits_with_code_six` — 成功路径退出码 = `EXIT_ESCALATION`。
6. `json_envelope_reports_exit_code_six` — `--json` 结构可解析且 `exit_code == 6`。

## 非目标(M1)

- 熔断触发器的自动接线(检查点回滚联动、步数计数器来自 harness 运行时)→ 后续里程碑。
- Reviewer 双上下文协议(§5.3 Doer/Reviewer)编排 → 独立里程碑。
