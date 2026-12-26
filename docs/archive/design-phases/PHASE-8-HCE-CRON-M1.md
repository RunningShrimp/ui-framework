# PHASE-8 HCE 双周 CI 编排 M1(`hce-cron.yml`)

来源:ai-native §6.2(双周 HCE 对照评测)、§6.4(CI 编排红线);前序:`PHASE-8-HCE-COMMAND-M1.md`
(`forma metrics hce`)、`PHASE-8-BENCH-MULTI-M1.md`(`forma bench-compare`)。

## 目标与边界

- **目标**:把「每两周一次的 HCE 对照评测」落进 CI——不在本机跑,不依赖任何人记得。
- **边界**:CI 只跑 FormaBench 套件与既有 CLI 判定命令;新增一个轻量判定子命令
  `metrics regress`;不新增外部依赖。真正的 full-vs-raw 双例试卷需要外部 raw-shell
  智能体运行,CI 里不可复现——流程降级为**套件回归门**(对比上一周期快照,pass1
  掉档即红),并如实标注 `insufficient`,零幻觉不造数。

## 工作流(`.github/workflows/hce-cron.yml`)

1. **触发**:`schedule` cron `0 4 1,15 * *`(每月 1/15 日 ≈ 双周节奏,错开 e2e-cron 03:00)
   + `workflow_dispatch` 手动。`concurrency: hce-cron`。
2. **跑套件**:`cargo run -q -p forma-cli -- bench-suite --run`
   ——写 `DEFAULT_BENCH_SNAPSHOT` = `.forma/metrics/bench-run-latest.json`(no `--no-save`)。
   套件自身退出码非 0 即红。
3. **取上一周期基线**:`actions/cache/restore`,`key: hce-baseline-${{ github.run_number }}`,
   `restore-keys: hce-baseline-`(前缀匹配回最近一份)。**跑卷覆写前**先把旧快照抄到
   `/tmp/bench-baseline.json`(否则基线被本期快照覆盖);不存在 = 首个周期,回归门如实跳过。
4. **回归门**(基线存在时):`forma metrics regress --baseline /tmp/bench-baseline.json
   --candidate .forma/metrics/bench-run-latest.json`——棘轮判定(candidate 的 pass1 不得低于
   baseline),fail 退出码 4 → job 红;任一侧缺数如实 insufficient(不阻断)。
   ⚠两个不可混用:①`metrics hce` 是「增益门」(full 领先 raw ≥15pp 才 pass,持平判 fail,
   方向相反);②`bench-compare` 消费 FormaBench 信封(schema 1.1),与套件快照是两种格式,
   实测混用报 "expected forma/bench schema 1.1"。为此新增轻量子命令
   `metrics regress`(metrics.rs `compute_regress`/`render_regress_json` + 单测 4 断言)。
5. **完整 HCE 双侧**:raw 侧试卷由外部 raw-shell 智能体产出,属仓库外流程,CI 不伪造;不设该步骤。
6. **外部证据三态**(信息性,不阻断):`forma metrics evidence --check`。
7. **落盘**:cache `actions/cache` 以 `hce-baseline-${{ github.run_number }}` 保存新快照目录
   (供下一周期 restore-keys 命中);同时 `upload-artifact` 留档。
   注意:cache 的 save 步骤只有在 job 成功时才会真正写入——**基线只在绿周期滚动更新**,
   红周期不污染基线(符合棘轮语义)。

## 验证

- YAML 可解析(ruby YAML.load_file)。
- 引用的子命令/旗标与 CLI 静态对拍:`bench-suite --run`、`metrics regress --baseline/--candidate`、
  `metrics evidence --check`。
- 本机冒烟:`bench-suite --run` 50/50 绿;`metrics regress` 自比(同一快照)pass、delta 0、exit 0。
