# PHASE-8 · metrics report 快照诊断 WARN M1

规范出处:ai-native §6.1(报告不造假数字)、PHASE-8-GATE-PROMOTE-M3(新鲜度语义复用)。

## 目标

`forma metrics report` 在 bench-run 快照缺失或不可信时输出结构化 WARN,
CI 日志一眼可见证据缺口;不改变 exit 0 的信息性语义。

## 设计

1. `metrics.rs` 新增 `snapshot_warnings(bench, now_unix) -> Vec<String>`:
   - `bench=None`(缺失/损坏)→ `["bench snapshot missing or unreadable: .forma/metrics/bench-run-latest.json (run bench-suite --run)"]`
   - `saved_at` 解析失败 → `"snapshot saved_at unparseable: <ts>"`
   - 过期(>48h)→ `"snapshot stale: saved_at <ts> exceeds 48h"`
   - 未来(>300s 容差)→ `"snapshot in the future: saved_at <ts>"`
   - 新鲜且可解析 → 空表。仅诊断;数值回填仍走 merge_bench_snapshot(M3 语义不变)。
2. `render_json` 增参 `warnings: &[String]`,顶层输出 `"warnings":[...]`;
   `render_md` 增同参,末尾追加 `- WARN: <w>` 行(有才输出,空则无 WARN 段)。
3. `lib.rs` report 分支:`snapshot_warnings(bench.as_ref(), Some(unix_utc_now()))`
   传入两个渲染函数(与 M3 同一时钟源)。
4. **exit 语义不变**:恒 exit 0,信息性(M1 裁决延续)。
5. 测试:+4(缺失/解析失败/过期/新鲜无警告),快照 fixture 复用 M3 的
   20 字节 UTC 格式。

## 验证

- forma-cli 单测全绿;CLI 冒烟:无快照时 JSON 含 warnings、MD 含 WARN 行;
  fresh 快照时 warnings 空。
- mac 全绿门禁 + podman 交叉验证。
