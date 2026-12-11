# PHASE-7 CLI Bench Calib M1:校准化相对计时(H4-BENCH-GATE §5 差距收口)

## 1. 锚点与问题
- 锚点:`docs/design/PHASE-3-HARNESS-H4-BENCH-GATE.md` §5(已登记差距)——共享机器上
  时间类指标与存档基线不可比,时间类已退出棘轮比较;要在共享机器上拦「红线内的缓慢变慢」,
  需要校准化相对计时。
- 问题:`forma bench` 的 `frame_p99_ms` 等是绝对墙钟,换机器/负载即漂移。

## 2. 设计
同进程先跑一段**小型参考负载**(固定形状:`CAL_ITEMS=32`、滚动 16 帧、缩放 2 帧,
复用 `measure_once` 同一条代码路径),得出参考负载的每帧毫秒 `ref_ms_per_frame`;
JSON 新增:
- `metrics.ref_load_us`(参考负载每帧微秒;机器速度标尺)
- `metrics.frame_p99_norm`(= `frame_p99_ms / ref_load_ms`,无量纲相对帧时)
比较口径(人工对比两份 JSON 时)改看 `_norm` 列:同机器漂移在分子分母同时抵消。
时间类指标仍不进棘轮(不变);`SCHEMA_VERSION` 1.0 → **1.1**,新字段带
`#[serde(default)]`——旧基线 JSON 可继续反序列化(ratchet 只用诊断计数,不受影响)。

## 3. 非目标
归一化只覆盖滚动帧时一族;跨负载形状的归一(如按场景项数缩放)不做;ref 负载
不进诊断与棘轮。

## 4. 验证
纯函数 `normalize_ratio` 边界(ref ≤ 0 → 0.0);旧基线 JSON(无新字段)反序列化
成功且 norm 缺省 0.0;真实 run_bench 输出 `ref_load_us > 0` 且 `frame_p99_norm > 0`。
