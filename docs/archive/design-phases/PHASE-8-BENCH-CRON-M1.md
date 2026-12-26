# PHASE-8-BENCH-CRON-M1 · 双周 FormaBench HCE 回归流水线

- 规范出处:ai-native §6.2/§8.3 Phase 4 交付项「双周多模型 FormaBench-50 HCE 回归流水线」。
- 现状缺口:`.github/workflows/` 仅 ci.yml(push 门禁)与 e2e-cron.yml(每日 Web E2E);FormaBench 回归无定时面。
- 定位:证据链采集面,非门禁面——bench-suite --run 的 exit 3(用例违例)是 Pass@1 证据链(§6.3 元环输入),不挂任何 PR; workflow 恒 exit 0(失败仅影响 artifact)。

## 1. 交付物

`.github/workflows/bench-cron.yml`,单 job `formabench`:

1. 触发:`schedule` 双周一次(周一 04:00 UTC,`cron: "0 4 * * 1"` 每 2 周;GitHub cron 无“每 2 周”语义 → 用日历日期算子 `0 4 1,15 * *` 每月 1/15 日近似双周节奏) + `workflow_dispatch` 手动。
2. 步骤:checkout → rust 1.99 → `forma bench-suite --validate`(套件合法性硬门,exit ≠ 0 即失败本 job) → `forma bench-suite --run`(结果落 `bench-result.json`,exit 3 仍继续) → `forma metrics report --format json`(churn/vt/pass1 快照) → 上传 artifact `formabench-regression`(含 run 输出与 report json,retention 90 天)。
3. 并发组 `bench-cron`,cancel-in-progress: true。

## 2. 不变量

- 采集面不改变任何现有命令语义;CI 内不落盘快照(no_save 等价:不传 --no-save 会写 .forma/ 遥测,CI 只读 checkout → 用 `--no-save`)。
- 多模型对照属外部证据链(`--external-evidence`/`docs/evidence/external.json`),CI 只跑本地基线,不臆造 HCE(同 metrics M1 裁决)。

## 3. 验证

- 本地:`bash -n .github/workflows/bench-cron.yml`(yaml 语法靠 actionlint 不在本仓 → 以 `forma bench-suite --validate` 实跑代替)。
- `forma bench-suite --validate --run --no-save` 冒烟;文档纯新增,代码零改动。
