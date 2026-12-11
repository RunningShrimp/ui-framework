# PHASE-8 · ai-native §5.3 Reviewer 证据包与裁决输出 M1(`forma review`)

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.3「Doer/Reviewer 双上下文职责分离」。

## 目标

把 §5.3 隔离执行协议中 Reviewer 的**输入契约**与**输出契约**机器化为确定性 CLI 面 `forma review`:

1. **输入 = 四份客观证据**(Reviewer 严禁继承 Doer 思考链,只收证据):
   - ① `--spec <file>` 原始需求规格;
   - ② `--diff <file>` 最小 git diff;
   - ③ `--arch-lint <file>` `forma arch-lint` 结构化证据(JSON);
   - ④ `--audit <file>` `forma audit --matrix ci` 结构化证据(JSON)。
   另收 `--changed-tests <list>` 修改测试文件清单(逗号分隔;**Reviewer 重点审查 Doer 是否删改/弱化既有断言**,故清单为第五必填输入)。
2. **裁决输出**:`--verdict approve|request-changes`。
   - `approve` ⇒ 渲染裁决书(MD/`--json` 信封),exit 0;
   - `request-changes` ⇒ 必须携带 ≥1 条精确行号 findings(`--finding "<path>:<line> <契约缺口>"`,可多条),否则 exit 1(契约要求带行号打回);
   - 第 1 轮打回(exit 3 = review gate);`--round 2` 仍 `request-changes` ⇒ 触发 §5.4 `ReviewerSecondReject` 升级简报,exit 6(复用 escalate::render_brief)。
3. **确定性校验**(fail-fast,exit 1):四份证据文件任一不可读即报缺失证据名;`--task-id`/`--verdict`/`--round∈{1,2}` 必填。

## 非目标(M1)

- 不实际拉起独立 Agent/不共享会话历史(那是编排器职责);本命令只固化证据包完整性与裁决格式。
- 不解析 diff 内容做断言弱化检测(M2:对 `--changed-tests` 与 diff 文件集交叉,标红"改了测试但没加测试"模式)。

## 退出码

| 情形 | 码 |
| --- | --- |
| approve | 0 |
| round 1 request-changes | 3(EXIT_ERGONOMIC,review gate) |
| round 2 request-changes(升级) | 6(EXIT_ESCALATION) |
| 参数/证据缺失/未知旗标 | 1(EXIT_RUNTIME) |

## 模块

`crates/forma-cli/src/review.rs`:`ReviewConfig`(含 `evidence: ReviewEvidence` 四路径 + changed_tests + findings)、`render_verdict`(裁决书七段:任务/裁决/四证据清单/改动测试清单/findings/升级提示/轮次)、`run_review`(校验→渲染→按 verdict/round 定退出码;round2 打回转 escalate 简报)。lib.rs `Command::Review(review::ReviewConfig)`,main.rs 挂 `review` 分派。

## 测试

行为化命名:四证据缺一即 exit 1 带证据名;request-changes 无 findings 拒绝;approve exit 0 裁决书含全部段;round2 打回 exit 6 且含 ReviewerSecondReject 文案;JSON 信封 exit_code 字段;finding 缺行号(`path:` 前缀)拒绝。
