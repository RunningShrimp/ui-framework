# PHASE 3 · AX-M18 · `query_telemetry` 帧遥测详设

状态:已实现(提交见工作日志)
规范锚点:`ai-native-harness-and-governance.md` L219(工具行)、L259/L272(P99 帧时与 L1 缓存命中率红线);`core-engine-and-ergonomic-api.md` §4.1 P7 行(L272,「记录帧耗时直方图……遥测指标可供 `forma-ax` 性能剖析工具查询」)、§4.4 L325–326(两级文本缓存)、§7 L835(L1 `ShapeCache` 命中率 > 95%)。
前序:`PHASE-3-AX-M16-ADVANCE-CLOCK-SETTLE.md` §7 登记本项;`PHASE-3-AX-M1-DETAILED-DESIGN.md` §「Out」把本工具列为「待遥测事件流」。

## 1. 背景与缺口

`forma/query_telemetry` 现有实现只回帧号、布局轮数、紧凑字节数、时钟、语义条目数、节点数与视口。对照规范三行:

| 规范要求 | 本轮之前的现状 |
| --- | --- |
| 8 阶段帧循环(P0–P7)耗时直方图 | 引擎逐相位 `advance_to`,但没有任何计时 |
| L1/L2 文本缓存命中率 | 文本层有 `CacheStats`,但没有 L2 未中计数,也没有对外出口 |
| 内存/显存水位 | 无 |

AX-M16 §7 登记的三个「要先定的事」,本详设逐条回答(§2.1、§2.4、§2.5)。

## 2. 详设

### 2.1 计时与确定性时钟的关系

内核的 `VirtualClock` 是**仿真时间**,决定动效与快照结果;帧耗时是**观测数据**,两者分离:

- 内核不读时间。它只提供纯聚合类型(`forma_kernel::telemetry`),输入是别人量好的纳秒数。no_std、零依赖、可单测。
- 引擎持有观测时钟 `TelemetryClock = fn() -> u64`(纳秒),默认宿主墙钟,测试可注入脚本时钟。
- 帧逻辑永不读遥测值。遥测只写不读,布局、快照、Diff 的输出与是否计时无关。

### 2.2 内核 `telemetry` 模块

```rust
pub const PHASE_BUCKET_BOUNDS_NS: [u64; 7] =
    [1_000, 4_000, 16_000, 64_000, 256_000, 1_024_000, 4_096_000];
pub const FRAME_BUCKET_BOUNDS_NS: [u64; 7] =
    [4_000_000, 8_000_000, 16_700_000, 33_300_000, 66_700_000, 100_000_000, 250_000_000];

pub struct PhaseHistogram { /* counts[[u32;8];8],last/total/max[8],帧直方图 */ }
pub struct CacheRate { pub hits: u64, pub misses: u64 }
```

- 桶语义:第 `i` 桶覆盖 `(bounds[i-1], bounds[i]]`,第 8 桶为开放桶 `> bounds[6]`。相位桶 1µs–4.096ms 四倍程;帧桶对齐帧预算(16.7ms = 60Hz,33.3ms = 30Hz,66.7ms = 15Hz)。
- `PhaseHistogram::record_frame(&mut self, phase_ns: [u64; 8])`:累加 8 个相位各自的桶计数、最近值、总和、最大值,以及整帧(8 段之和)的同四项。
- 读接口全部是 owned 值(`frames`、`last_ns(phase)`、`mean_ns(phase)`、`max_ns(phase)`、`bucket_count(phase, bucket)`、`frame_p99_ns()`),不返回借用。
- `frame_p99_ns()`:取累计计数首次达到 `ceil(99% × frames)` 的桶,回该桶上界;落在开放桶时回实测最大值。它是分桶近似,不是逐帧排序。
- `CacheRate::hit_rate() -> Option<f32>`:没有任何查询时回 `None`。

### 2.3 引擎:相位计时与 P5/P6 归位

- `FrameEngine` 新增私有字段 `telemetry: PhaseHistogram` 与 `telemetry_clock: TelemetryClock`;公共接口 `set_telemetry_clock(clock)`、`telemetry() -> PhaseHistogram`(回副本)。
- `tick_with_inputs` 在 `begin_frame` 之后取第 0 个时间戳,之后每次 `advance_to` 之前取一个,`end_frame` 之后取最后一个,共 9 个;相邻差得到 8 段,记入直方图。中途以 `?` 返回的失败帧不记录。
- P0 的口径:`begin_frame` 加输入派发,到推进 P1 为止。
- **P5/P6 归位**:此前 `backend.submit_frame*` 调用位于 P5 窗口内,离屏光栅被记在「增量绘制」名下。本轮把后端提交移到 `advance_to(GpuSubmitHeadless)` 之后,与规范表一致:P5 = 场景录制 + 帧间增量比较 + 脏区计算;P6 = 后端提交(离屏光栅)。只移动调用位置,不改提交条件,R-M3/R-M5 的既有测试继续覆盖。作废留痕(对象: 引擎此前「后端提交在 P5 窗口内」的相位归属;原因: 离屏光栅发生在后端提交里,记在「增量绘制与场景」名下会让 P5/P6 的耗时失真,AX-M16 §7 对该工具「只有帧号/布局轮数/紧凑字节数/时钟/视口」的缺口登记同时作废)。

### 2.4 文本缓存命中率

`CacheStats` 增加 `break_misses`,并把定宽未中从 `shape_misses` 里拆出来:

| 计数 | 含义 |
| --- | --- |
| `shape_hits` / `shape_misses` | 不限宽测量(L1 键级)命中 / 未中 |
| `break_hits` / `break_misses` | 定宽折行(L2 行级)命中 / 未中 |

口径: L1 命中率 = `shape_hits / (shape_hits + shape_misses)`; L2 命中率 = `break_hits / (break_hits + break_misses)`。此前「定宽未中也计入 `shape_misses`」的口径作废(对象: `cache.rs` 的 `constrained` 未中分支;原因: 两层未中混在一个计数里,算不出 L2 命中率)。

解读注意(实测,14px 四字标签):首帧每个文本叶是 1 次键级未中、3 次行级未中,不是缓存缺陷。L2 按(键,宽度)精确匹配,首帧依次在三个不同宽度各折行一次:最小内容宽(14)、上限宽(量宽 `ceil + 0.5` 的亚像素吸收,56.5)、最终取整宽(57)。因此 L2 命中率要跨帧看,首帧偏低是构造使然;后续帧同宽复查全部命中。让 L2 对相差不足 0.5px 的宽度复用折行结果可再省一次首帧折行,本轮未做(§5)。

### 2.5 内存与显存水位

规范写作「内存/显存水位」。当前后端只有 Headless 与 `vello_cpu` 离屏(ADR-003),没有显存。本轮回**结构性水位**,不猜进程 RSS:

| 键 | 来源 |
| --- | --- |
| `backend` | `RenderBackend::backend_kind()` 的小写标识:`wgpu_gpu` / `vello_cpu_headless` / `custom` |
| `pixel_buffer_bytes` | 视口宽 × 高 × 4(RGBA8) |
| `retained_scene_bytes` | 引擎保留的上一帧场景项占用的字节数 |
| `gpu_bytes` | 恒为 `null`,直到有 GPU 后端 |

进程常驻内存需要分配器钩子,不在本轮范围(§5)。

`custom` 的来源要如实理解:引擎默认的占位后端 `NullBackend`(engine/src/render.rs)上报 `BackendKind::Custom`,所以不接真后端的 Headless 引擎会回 `custom`,这不是遥测的归类错误。

### 2.6 工具输出(`forma/query_telemetry`,`ReadOnly`,无参数)

保留既有键(`frame`、`layout_passes`、`compact_rendered_bytes`、`compact_diff_present`、`now_ns`、`ax_entries`、`node_count`、`viewport`),新增:

| 键 | 内容 |
| --- | --- |
| `frames` | 直方图累计的帧数 |
| `frame_ns` | `last` / `mean` / `max` / `p99` |
| `frame_buckets_ns` | 帧桶上界(7 个) |
| `frame_histogram` | 8 个桶计数 |
| `phase_ns` | `P0`…`P7` 各含 `last` / `mean` / `max` |
| `phase_buckets_ns` | 相位桶上界(7 个) |
| `phase_histogram` | `P0`…`P7` 各 8 个桶计数 |
| `phase_names` | 规范 §4.1 英文列名(逐字) |
| `text_cache` | `shape` 与 `line_break` 各含 `hits` / `misses` / `hit_rate`(无查询时省略 `hit_rate`) |
| `memory` | §2.5 四键 |

预算:规范给 `≤ 600` tok。载荷按 4 字符折 1 token 估算,由测试钉住上限(§3)。

## 3. 测试

| 测试 | 层 | 验证的行为 |
| --- | --- | --- |
| `bucket_for_uses_upper_bounds` | kernel | 桶边界:恰等于上界落入本桶,上界加一落入下一桶 |
| `record_frame_accumulates_per_phase_and_frame` | kernel | 两帧后桶计数、均值、最大值、帧数正确 |
| `frame_p99_returns_bucket_upper_bound` | kernel | 99% 落点取累计计数首次达标的桶上界 |
| `frame_p99_in_open_bucket_returns_observed_max` | kernel | 超出最后上界时回实测最大值 |
| `hit_rate_is_none_without_lookups` | kernel | 零查询回 `None`,有查询回命中占比 |
| `constrained_miss_counts_in_break_layer` | text | 定宽未中只进 `break_misses`,不动 `shape_misses` |
| `telemetry_records_eight_phases_with_injected_clock` | engine | 脚本时钟下 8 段各等于脚本步长,帧长为 8 段之和 |
| `telemetry_ignores_clock_that_goes_backwards` | engine | 时钟回退时该段记 0,不 panic |
| `raster_cost_lands_in_p6_not_p5` | engine | 后端提交产生的耗时应记在 P6 |
| `query_telemetry_reports_phase_histogram_and_cache_rates` | ax | 新键齐全,缓存命中率与注入的查询一致 |
| `query_telemetry_stays_within_token_budget` | ax | 序列化载荷折算 ≤ 600 tok |
| `query_telemetry_reports_structural_memory_watermark` | ax | `memory` 四键,`gpu_bytes` 为空 |

## 4. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`、`cargo build -p forma-kernel --no-default-features`、内核 LOC ≤ 15000、podman Linux 交叉验证。新增外部依赖:无。

## 5. 边界与登记差距

- 显存水位:待 GPU 后端。
- 进程常驻内存:需要分配器钩子,属宿主层。
- `forma bench --gate` 的 P99 帧时与 L1 命中率红线(规范 L259/L272):本工具提供数据源,红线的判定与阻断属 CLI/harness 阶段。
- 不提供 `reset` 参数:工具分级为 `ReadOnly`,带副作用的清零不应出现在只读工具上。
- L2 近似宽度复用(§2.4 的 56.5 与 57):会改变「按宽度精确匹配」的缓存语义,留待性能剖析拿到真实数据后再定。
- `FrameStats { raster_time_ns, draw_calls }` 是单次后端提交的返回值,直方图不读它:相位耗时统一由注入的观测时钟测得,避免两套计时口径。
