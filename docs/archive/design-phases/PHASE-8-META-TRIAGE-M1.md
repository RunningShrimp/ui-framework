# PHASE-8 元环异常分诊矩阵 M1(`forma metrics triage`)详设

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.3。
M1 范围:把 §6.3 五行「指标异常信号 → 优先根因假设 → 元环确定性修正动作」
矩阵机器化为确定性 CLI 面;信号由编排器/人工观测传入,本命令只做
**确定性查表与动作展开**,不采集指标(采集属 `forma metrics report`)。

## CLI 契约

```
forma metrics triage --signal <der-up|over-constraint|pass1-down-trr-stable|vt-up-trr-high|churn-up> [--json]
```

- 成功:输出「信号 → 根因假设 → 确定性修正动作清单」,exit 0。
- 缺 `--signal` / 未知旗标:参数错,exit 1(不是分诊语义)。
- `--json`:单行信封 `{signal,label,hypothesis,actions:[...]}`。

## 五行矩阵(与规范逐行对齐)

| 信号旗标 | 根因假设 | 确定性修正动作 |
| :--- | :--- | :--- |
| `der-up` | 存在未被现有门禁覆盖的缺陷类别 | ① 48h 内沉淀 1 条 forma-test 行为回归用例;② 可静态化则新增 1 条 arch-lint 规则;③ 更新对应包 SKILL.md 反例(禁止只往 AGENTS.md 贴自然语言警告) |
| `over-constraint` | 过约束:某条 Lint 规则误报率过高或阈值过低 | ① 标红高误报规则;② 放宽阈值或降级 Warn 或移除;③ FormaBench-50 验证 HCE 恢复正增益 |
| `pass1-down-trr-stable` | 报错文案晦涩 / llms-local.txt 漂移 / 切片过大 | ① 审计高频重试 fingerprint;② 重写对应错误 suggested_patch 文案;③ `forma docs --llms-txt --verify-sync`;④ 拆分超大视图文件 |
| `vt-up-trr-high` | PR 改动面过大或人工审阅缺行为证据 | ① 收紧单任务切片(单 PR ≤ 1 个主切片);② 增强 PR 自动摘要(嵌 DLP 裁剪对比图与 EI 绿标表) |
| `churn-up` | Doer 满足测试但遗漏隐性业务契约 | ① 强化需求规格验收行为条款;② Reviewer 检查清单补充契约一致性核验项 |

## 实现落点

- `crates/forma-cli/src/triage.rs`:`TriageSignal` 五值枚举
  (`flag()/label()/from_flag()` 同 escalate 模式)、`TriageEntry`
  (hypothesis + actions)、`triage(signal) -> TriageEntry`(纯查表)、
  `render_md/render_json`、`run_triage(config) -> Result<(String, i32), CliError>`。
- `metrics.rs`::`MetricsConfig` 增 `triage_signal: Option<TriageSignal>`;
  lib.rs `metrics` 子命令接受 `report|triage` 两个二级词,`triage` 走
  `parse_triage`。执行臂:triage 优先于 report。
- 测试:每个信号一行矩阵断言 + 未知旗标 exit 1 + json 信封字段齐全。
