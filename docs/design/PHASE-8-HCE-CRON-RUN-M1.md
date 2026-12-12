# PHASE-8 · HCE cron 本地实跑 M1(scripts/hce-cron-run.sh)

规范出处:`docs/architecture/ai-native.md` §6 双周 HCE 编排;运维项②
(coverage-audit 结论)。前置:PHASE-8-HCE-CRON-M1(bd2eb04)的
`.github/workflows/hce-cron.yml`。

## 1. 缺口
workflow 步骤只在 GitHub Actions 上跑;本仓库当前无 git remote(2026-12-13 实查
`git remote -v` 为空),「远端实跑」前置不成立。M1 把 workflow 的**同序步骤**落成
本地脚本,让双周周期在无 remote 环境也可真实执行;将来推上远端时 workflow 与本
脚本共享同一套命令,行为一致。

## 2. 设计(scripts/hce-cron-run.sh)
逐条对齐 workflow 步骤:
1. 基线保全:`.forma/metrics/bench-run-latest.json` 存在则先抄
   `/tmp/hce-baseline-$(date +%s).json`(对应 cache/restore + preserve old baseline;
   不存在则如实跳过回归门,首个周期语义)。
2. 跑卷:`cargo run -q -p forma-cli -- bench-suite --run`(覆写快照)。
3. 回归门:有基线才跑 `metrics regress --baseline <tmp> --candidate <latest>`
   (exit 4 即红,`set -e` 直通)。
4. 外部证据回显:`metrics evidence --check`(informational,不拦)。
5. 周期落档:latest 快照原位即本周期基线;副本另存
   `.forma/metrics/history/bench-run-<epoch>.json` 对齐 artifact 语义。
`set -euo pipefail`;脚本只编排既有 CLI,不引入新判定逻辑。

## 3. 不做(M1 边界)
不建 git remote、不推远端(需用户凭据);不改 workflow。

## 4. 验证
真实执行脚本一次(bench-suite 全量跑卷),绿即交付;输出含各步骤标记。
