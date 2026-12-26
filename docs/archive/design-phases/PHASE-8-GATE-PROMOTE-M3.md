# PHASE-8-GATE-PROMOTE-M3 · bench-run 快照新鲜度校验

规范出处:ai-native §6.4 门禁证据须来自真实近期运行;本文件属实现级设计,
不引入规范常量(新鲜度是 CLI 工具策略,非架构红线)。
前置:PHASE-8-GATE-PROMOTE-M2(9ceab62,快照自动回填 pass1)。

## 问题

M2 的回填不看快照落盘时刻:一份 30 天前的 `bench-run-latest.json` 仍会被当作
有效证据,违反 §6.4"证据来自真实近期运行"精神。

## 设计

1. 常量 `BENCH_SNAPSHOT_MAX_AGE_H: f64 = 48.0`(超过 48h 的快照不作为证据;
   48h 覆盖一次完整 bench 周期 + CI 重跑余量)。
2. `parse_rfc3339_utc(ts: &str) -> Option<f64>`:解析 suite.rs `rfc3339_utc_now`
   产出的 `YYYY-MM-DDTHH:MM:SSZ`(手写 civil→days 算法,与 Hinnant 反向对应);
   非 UTC `Z` 后缀或字段非法 → None。放 metrics.rs,test 用已知锚点
   `2026-12-12T00:00:00Z = 1797033600`。
3. `merge_bench_snapshot` 签名改为 `merge_bench_snapshot(inputs, snapshot, now_unix)`:
   - `snapshot.saved_at` 解析失败或 `now_unix - ts > MAX_AGE` → 不回填(等价缺失)。
   - 未来时间戳(`ts > now_unix + 300` 容差)同视作无效(时钟漂移防护)。
4. exec promote/report 分支传入 `crate::suite::unix_utc_now()`——rfc3339_utc_now
   内部的 epoch 已存在,拆出 `pub(crate) fn unix_utc_now() -> f64` 供复用。
5. 输出不变:`pass1_source: null` 即"无有效快照"(过期与缺失统一口径,
   避免第三种状态污染门禁判断)。

## 测试清单

- `parse_rfc3339_utc_parses_known_anchor` / `_rejects_non_utc`
- `merge_bench_snapshot_rejects_stale_snapshot`(49h 前)
- `merge_bench_snapshot_accepts_fresh_snapshot`(2h 前)
- `merge_bench_snapshot_rejects_future_timestamp`
- 既有 promote 测试需同步改签名传 now(回归)。

## 非目标

- 不做 report 侧新鲜度告警(M4 候选)。
- 不改 suite.rs 快照结构。
