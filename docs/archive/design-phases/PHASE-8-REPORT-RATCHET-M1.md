# PHASE-8-REPORT-RATCHET-M1 详设

规范出处:ai-native §5.2(证据可追溯:报告要能回答"比上次是好是坏")。
前置:PHASE-8-METRICS-WARN-M1(c531f37)已有 warnings 渲染通道
(`snapshot_warnings` → render_json `warnings[]` / render_md `## 证据诊断`)。

## 范围

`forma metrics report` 每次运行:
1. 读上次快照 `.forma/metrics/report-latest.json`(缺失/损坏 → 无对比,只落新快照)。
2. 纯函数 `ratchet_warnings(prev, cur) -> Vec<String>` 产出恶化提示(复用 warnings 通道)。
3. 把本次关键指标写成新快照(原子:先写 tmp 再 rename,失败仅丢对比不报错——报告本身不受影响)。

## 对比口径(M1 最小集)

- `churn_14d`:上升且绝对增幅 > `RATCHET_CHURN_STEP=0.05` → WARN。
- `pass1`:下降且绝对降幅 > `RATCHET_PASS1_STEP=0.05` → WARN。
- 一侧 None 不比(零幻觉);快照超过 `RATCHET_MAX_AGE_H=168`(7 天)不比(过旧无意义)。

## 快照结构

```json
{"saved_at":"<RFC3339 UTC>","churn_14d":0.97|null,"pass1":1.0|null}
```

pass1 取 report 现有 `merge_bench_snapshot` 回填后的聚合值路径同款来源(bench 快照缺省回填结果)。

## 决策

- 纯函数可测:`ReportSnapshot{saved_at,churn_14d,pass1}` + `ratchet_warnings(Option<&ReportSnapshot>, &ReportSnapshot, now_unix)`。
- 新鲜度判据复用 `parse_rfc3339_utc`(与 bench 快照一致:ts<=now+300 且 now-ts<=MAX_AGE*3600)。
- `save_report_snapshot(path,&snapshot)` 失败静默(返回 `()`),不阻断报告输出。
- CLI:`metrics report` 分支末尾追加 load → warnings 合并 → save;不加新旗标。

## 非目标

- 不比 trr/vt/der(尚无稳定数据源);不落 triage 结果;不改 promote 棘轮状态机。

## 验收

1. prev churn 0.05 → cur 0.15:WARN"churn_14d 恶化";0.05→0.09:静默(迟滞内)。
2. prev pass1 0.9 → cur 0.8:WARN;升或平:静默。
3. prev 过旧(>7 天)/解析不了:无 WARN。
4. 快照落盘后二次运行可读;损坏文件不 panic。
5. 测试纯函数全覆盖 + 落盘读回;mac+podman 双平台全绿。
