# PHASE-8 · VT 会话验证税代理口径 M1(Verification Tax Proxy)

- 规范出处:`docs/architecture/ai-native-harness-and-governance.md` §6.1 指标 4。
- 里程碑:M1(本地代理口径)。真口径 `Median(T_PR_Approved − T_First_Green_Commit)` 需 PR 时间线事件;CI/PR 数据源接入前先用 Git trailer 聚合出会话级代理,填报进 `metrics report` 的 VT 字段(当前为 `n/a(需 PR 时间线)`)。

## 代理口径(与 TRR/Churn 同一套 §6.1 trailer 契约)

- **会话(session)**:同一 `Forma-Agent-Session: <id>` 的全部 commit,按 author 时间戳排序。
- **会话验证税**:`VT_session = T_last − T_first`(秒)。语义:会话首 commit ≈ First Green Commit 的本地近似(外环门禁已过才会提交);会话末 commit ≈ Approved 的本地近似(收官提交即交付)。
- **VT**:`Median(VT_session)`,单位秒,仅统计 commit 数 ≥ 2 的会话(单 commit 会话无区间)。无合格会话返回 `None`。

## CLI

`forma metrics vt --window N --format md|json`(默认 30 天,md):

- markdown:`## Verification Tax(会话代理)\n\n- sessions: n\n- measured: m\n- vt_median_seconds: X\n\n> M1 代理口径…`
- json:`{"vt":{"window_days":N,"sessions":S,"measured":M,"vt_median_seconds":X}}`(X 为 null 当 None)。

## 实现

`metrics.rs`:

```rust
pub fn vt_rows(repo: &Path, window_days: u32) -> Vec<(String, i64, i64)>; // (session, first_ts, last_ts)
pub fn vt_median(rows: &[(String, i64, i64)]) -> Option<f64>;
pub fn render_vt_markdown(...) -> String;
pub fn render_vt_json(...) -> String;
```

`vt_rows` 复用 §6.1 trailer 解析:按 author 时间(`%at`)+ `Forma-Agent-Session` trailer 逐 commit 采集(`git log --since=... --format=%at%x1e%B%x1e`,`chunks(2)` 取 hash/body 相邻分段——复用 trr 采集的既知坑)。无 session trailer 的 commit 跳过。

`lib.rs`:前置派发表 `"vt" => { let mut config = parse_metrics(iter)?; config.vt = true; config }`;`MetricsConfig.vt: bool`(默认 false,serde default)。

## 测试(行为化命名,`#[cfg(test)]`)

1. `vt_median_uses_middle_of_sorted_session_spans` — 三个会话跨度中位。
2. `vt_median_none_when_no_multi_commit_sessions` — 全部单 commit → None。
3. `vt_rows_reads_trailer_sessions_from_temp_repo` — 临时仓两个会话(一个 2 commit、一个 1 commit),验证 span 与过滤。

## 验收

- `cargo test -p forma-cli --lib` 全绿(234+3)。
- `forma metrics vt --format md` / `--format json` 冒烟在本仓可运行(无 PR 数据,输出代理值或 measured: 0)。
- mac 内环全绿 + podman Linux 交叉验证 PASS 后提交。
