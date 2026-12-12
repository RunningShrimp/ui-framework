# PHASE-8-CHURN-SHARED-M1 详设

规范出处:ai-native §5.2(同口径证据:同一仓库同一窗口,不同子命令算出的 churn 必须一致)。
现状:promote 分支(lib.rs ~1143)与 report 分支(~1170)各自内联
`collect_commit_files(repo, window_days)` + `churn_ratio(.., CHURN_FOLLOWUP_DAYS*24*3600)`。
两处口径目前一致,但靠复制维持——改一处漏一处即口径漂移。

## 范围

metrics.rs 新增单一入口:

```rust
/// 实测 Churn-14d(仓库内唯一采集口径;git 不可得/空窗口 → None)。
pub fn measure_churn(repo: &Path, window_days: u64) -> Option<f64> {
    let files = collect_commit_files(repo, window_days);
    churn_ratio(files.as_slice(), CHURN_FOLLOWUP_DAYS * 24 * 3600)
}
```

lib.rs 两个调用点改为 `metrics::measure_churn(&invocation.repo, config.window_days)`。

## 决策

- 不改任何行为:纯提取,现有 8 个 churn 测试与 4 个回填/端到端测试原样通过即为等价证明。
- collect_commit_files/churn_ratio 保持 pub(既有测试直接用)。
- measure_churn 带 `///` 标注规范出处与唯一口径声明,防止未来再内联。

## 非目标

- 不合并 promote/report 两次独立子命令运行的采集(不同进程各采一次是产品语义);
  只保证同一进程内代码路径唯一。

## 验收

1. 全库 grep 无第二处 `churn_ratio(` 调用(除 measure_churn 本体与测试)。
2. forma-cli lib 全绿(204 例);mac+podman 双平台门禁全绿。
