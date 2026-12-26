# Phase 3 · Harness H-M4:`forma bench --gate` 性能棘轮门禁(实现级详设)

- **状态**:已实现(提交见工作日志)
- **规范锚点**:`docs/architecture/ai-native-harness-and-governance.md` §2.4 工具表(L259)、确定性退出码表(L262–275)、§2.5 `FormaDiagnosticEnvelope`(L277–318);`docs/architecture/core-engine-and-ergonomic-api.md` 性能红线表(L830–835)与 Phase 1 验收门禁(L846)。
- **前置**:AX-M18(帧遥测,提交 cd5b6d7)提供 P0–P7 相位耗时与文本缓存计数;ADR-005(引擎只依赖 kernel+layout+text)。

## 1. 现状与缺口

| 项 | 规范要求 | 现状 |
| --- | --- | --- |
| 命令 | `forma bench --gate`,`--baseline <file>` `--json`,预算 `< 45 s` | CLI 只有 `checkpoint` 子命令 |
| 红线 | 包体、内存、冷启动、P99 帧时、L1 文本缓存命中率 | 数据源齐备(AX-M18),无判定与输出 |
| 退出码 | 0–6 七值枚举,「严禁各子命令自行发明冲突状态码」 | CLI 现有常量「用法错误 = 2、运行时失败 = 3」与规范表冲突(2 是 arch/lint,3 是 EI 不变量失败) |
| 诊断输出 | 统一 `FormaDiagnosticEnvelope` JSON | 无实现;`crates/forma-kernel/src/error.rs` 头注释明确信封属 CLI 层 |
| 负载 | 10,000 项虚拟列表 120 FPS | `CollectionView` 虚拟化未实现(ADR-007 留待组件层;PRIMITIVES-M1 详设 §3 划归 `CollectionView-M1`) |

## 2. 设计

### 2.1 归属与依赖

- 判定逻辑放 `crates/forma-cli/src/bench.rs`:CLI 是组合根,规范也把它列为 CLI 命令。**不放进 `forma-harness`**——该 crate 的模块头写明「纯逻辑控制面,只依赖 `forma-kernel`,不依赖前端 crate」,帧循环负载会破坏这条边界。
- `forma-cli` 新增依赖:`forma-engine`、`forma-render`(均为 workspace 内 path 依赖,不涉及外部依赖登记);`serde`(derive)+ `serde_json`(外部依赖,按 AGENTS.md 在依赖登记表新增一行,锚点 §2.4 `--json` 与 §2.5 信封)。`forma-kernel` 改为默认特性(引擎需要 std 线)。

### 2.2 内建负载 `virtual-list`(回收式)

规范场景是「10,000 项虚拟列表 120 FPS」。`CollectionView` 组件本身另立里程碑;门禁只需要等价的负载形态——**数据 10,000 项,只实例化可视行,滚动时回收行节点**:

- 视口 800×600;`scroller` 为列方向、纵向裁剪的滚动容器,子项依次为 `top_pad`、W+1 个行节点、`bottom_pad`。行高 `BENCH_ROW_H = 32`,行宽 800;可视行数 `ceil(600 / 32) = 19`,实例化 `20` 行。
- 行节点自身是文本叶子(`set_leaf_text`,14px / 400 / 行高 20),文案 `Row {i} · 项目 {i}`(拉丁 + 汉字混排,走真实塑形)。
- 每帧滚动 `BENCH_SCROLL_PX = 10`(1200 px/s,120 Hz 下每帧 10 px);`first = floor(offset / 32)`:
  - `top_pad` 高 = `first × 32`,`bottom_pad` 高 = `(10_000 − first − 20) × 32`(样式直写后调 `invalidate_layout()`);
  - 行 k 显示第 `first + k` 项,**只在序号变化时**调 `set_leaf_text`;
  - `set_scroll_offset(scroller, offset)`。
- 两个阶段(常量是护栏):
  - **scroll**:`BENCH_SCROLL_FRAMES = 360`(3 秒 @120 Hz),对应「120Hz 复杂滚动/动画」;
  - **resize**:`BENCH_RESIZE_FRAMES = 300`(2.5 秒),视口宽度按 `+4, +4, −4, −4` 往复(窗口拖拽微调),高度不变,行数不变。
- 帧边界:负载侧更新 + `tick`。**首帧不计入稳态样本**——它同时是冷启动 TTFF 的终点。
- **重复测量**:`BENCH_REPETITIONS = 5`,整段负载在新引擎上跑 5 遍,再聚合:
  - 时间类(TTFF、P99、P95、缩放 P99)与相位剖析取「稳态 P99 最小的那一遍」——最小值是最不受 CPU 争用影响的估计;
  - 字节类(RSS、结构字节、产物体积)取各遍的**最大值**,内存红线按最坏情况判;
  - 命中率取各遍的**最小值**;
  - `duration_ms` 取全部遍数的总时长(对 45 s 预算负责)。

  依据(实现期实测,同一份 release 二进制):机器上有其他会话的容器与模拟器时(单进程 CPU 200% / 136%),单次测量的 TTFF 从空闲时的 20–130 ms 冲到 331 ms 而越线;五次连续运行的波动为 P99 ×1.14、P95 ×1.18、缩放 P99 ×1.33(60 帧时)、TTFF ×1.22。缩放阶段由 60 帧加到 300 帧也是同一原因——60 帧时最近秩 P99 就是最大值。
- **运行前提**:绝对红线校验须在空闲机器上进行;持续高负载下每一遍都慢,门禁照常判失败(此时它验证不了红线,如实报告)。

### 2.3 指标、红线与数据源

| 键 | 定义 | 红线 | 阶段 | 数据源 |
| --- | --- | --- | --- | --- |
| `ttff_ms` | 自创建引擎到首帧完成(不含进程启动) | `< 150` | — | 计时器 |
| `frame_p99_ms` / `frame_p95_ms` | 稳态帧时最近秩百分位 | `< 8.33` / `< 6.5` | scroll | 计时器 |
| `resize_p99_ms` | 缩放阶段帧时 P99 | 无绝对线,只上报不入基线比较 | resize | 计时器 |
| `l1_hit_rate` | 缩放阶段 L1 命中率 | `> 0.95` | resize | `engine.text.cache_stats()` 阶段差分 |
| `scroll_l1_hit_rate` | 滚动阶段 L1 命中率 | 无绝对线,入基线 | scroll | 同上 |
| `rss_bytes` | 进程常驻内存 | `< 20 MB`(L846) | — | Linux 读 `/proc/self/smaps_rollup` 的 `Rss:` 行(std,零 `unsafe`);其他平台 `null`,判定退 `structural_bytes` 下界并出 info(M-11 注:非 macOS 不判红线,而是下界代理) |
| `structural_bytes` | 像素缓冲 + 留存场景字节 | 同上下界 | — | `engine.memory_watermark()` |
| `artifact_bytes` | CLI 自身可执行文件大小 | 无绝对线,入基线 | — | `current_exe()`;M-11 注:非 core-engine L831「应用单文件 <6 MB」口径,该红线对象是 shell 应用产物(发布流水线测) |
| `duration_ms` | 全程 | `≤ 45 000` | — | 计时器 |

判定口径:

1. **L1 命中率只对缩放阶段设绝对线**。规范原文把这条线限定在「窗口缩放/微调」:此时文本键不变,重排全部命中。滚动阶段每换一行必然产生一次键级未中,命中率由回收比决定(20 行、每次重排换 1 行时恰为 95.0%),拿它过同一条线没有意义——该值如实上报并进基线棘轮。
2. **内存**:RSS 可用则比红线;不可用时只做下界判定——`structural_bytes ≥ 20 MB` 直接判失败(下界已越线),否则出 `info` 级诊断 `FORMA_BENCH_RSS_UNAVAILABLE`,不判。
3. **包体**:规范红线针对桌面壳的 Forma-Rust / Forma-TS 单文件,仓库目前只有 `forma` 一个可执行产物,如实上报、不设绝对线。
4. **百分位**:最近秩,升序第 `ceil(p × n)` 个。

### 2.4 计时与可测性

- `trait Stopwatch { fn now_ns(&mut self) -> u64; }`:正式运行用 `WallStopwatch`(`Instant`),测试注入 `ScriptedStopwatch`(按序返回脚本值)。
- 引擎遥测时钟(`set_telemetry_clock`)在正式运行时接同一墙钟,输出 `profile`:滚动阶段 P0–P7 各相位的均值与峰值(`PhaseHistogram`)。规范要求退出码 4「附带 P0–P7 帧遥测剖析」。
- 帧逻辑不读任何指标;判定是纯函数 `evaluate(&Metrics, Option<&Baseline>) -> Report`。

### 2.5 输出:`FormaDiagnosticEnvelope`

`--json` 输出一个信封,字段对齐 §2.5 样例并追加度量块:

```json
{
  "schema_version": "1.0", "tool": "forma/bench", "mode": "gate",
  "status": "fail", "exit_code": 4, "truncated": false, "token_estimate": 480,
  "diagnostics": [ { "code": "FORMA_BENCH_FRAME_P99_OVER", "fingerprint": "fnv1a64:…",
    "severity": "error", "category": "performance_budget", "invariant": null, "slice": null,
    "location": null, "node_id": null, "reason": "…", "context_snippet": "P0–P7 均值…",
    "suggested_patch": null, "doc_ref": "docs/architecture/core-engine-and-ergonomic-api.md#L834", "fixable": false } ],
  "ratchet": { "baseline_violations": 0, "current_violations": 1, "new_violations": 1, "resolved_violations": 0, "can_tighten": false },
  "workload": { … }, "metrics": { … }, "profile": { … }
}
```

- 诊断码:`FORMA_BENCH_TTFF_OVER`、`FORMA_BENCH_FRAME_P99_OVER`、`FORMA_BENCH_FRAME_P95_OVER`、`FORMA_BENCH_L1_HIT_RATE_UNDER`、`FORMA_BENCH_RSS_OVER`、`FORMA_BENCH_DURATION_OVER`、`FORMA_BENCH_BASELINE_REGRESSION`、`FORMA_BENCH_RSS_UNAVAILABLE`(info)、`FORMA_BENCH_TIMING_DRIFT`(info,时间类相对基线漂移,只提示)。
- `token_estimate` 取 JSON 字符数 `/ 4`(与 `forma-ax` 同口径)。
- 指纹用 FNV-1a 64(`fnv1a64:` 前缀)。规范样例写的是 `sha256:`,但仓库没有 SHA-256 实现且不为此引入依赖;前缀如实标算法。
- 不带 `--json` 时输出 markdown 表(指标、实测、红线、判定)+ 诊断列表。

### 2.6 基线棘轮(`--baseline <file>`)

- 基线文件就是上一轮的 `--json` 输出:`forma bench --gate --json > .forma/bench-baseline.json`。
- 逐指标比较,**只有确定性指标会判失败**(容差 `BASELINE_TOLERANCE = 0.05`):字节类(RSS、结构字节、产物体积)越小越好,`当前 > 基线 × 1.05` 记退化;命中率(L1、滚动)越大越好,`当前 < 基线 × 0.95` 记退化。退化出 `FORMA_BENCH_BASELINE_REGRESSION`(error,退出码 4)。
- **时间类不判失败,只提示**:TTFF、P99、P95、缩放 P99 相对基线漂移超过 `TIMING_DRIFT_REPORT_THRESHOLD = 0.50` 时出 `FORMA_BENCH_TIMING_DRIFT`(info,不计入违规);`duration_ms` 是墙钟总时长,连提示也不出,只对 45 s 预算负责。时间类的硬门是 §2.3 的绝对红线。
- 依据(同一台机器,期间有其他会话的容器与模拟器在跑,全部为 release 构建的实测):
  1. 单次测量:TTFF 在较空闲时 20–130 ms,负载下冲到 331 ms 而越线 → 改五遍取最小。
  2. 统一 5% 容差、三遍取最小:八次运行误报 2 次(P95 +8% / +11%、缩放 P99 +22%);更早六次运行里有 1 次仅因总时长 +17% 被判退化 → 总时长退出比较。
  3. 分类容差(TTFF ×2、帧时 ×1.5)、五遍取最小:固定一个基线时八次运行零误报;但**全配对验证**(八个基线 × 各八次新运行,共 64 次)仍有 10 次被判退化、13 条诊断,全部落在 P99/P95,最大 ×1.82——两批运行之间机器负载本身在漂移(前一批 P99 1.05–1.40 ms,后一批 1.59–1.85 ms)。缩放 P99 的离散度达 ×2.9。
  4. 结论:共享机器上,时间类指标与「存下来的基线」不可比,任何容差都只是把误报率调低而非消除;会判失败的比较只保留确定性指标,时间类改为只提示。代价是「红线内的缓慢变慢」不再自动拦截——由绝对红线、info 级漂移提示与人工对比两份 JSON 负责,校准化相对计时登记为差距(§5)。
- 全配对验证是容差是否成立的判据:同一台机器连续跑 N 次,把每一次的输出轮流当作基线去比对其余各次,零误报才算成立(最终记录见 §6)。
- `ratchet`:`baseline_violations` = 基线里的诊断数,`current_violations` = 本次,`new_violations` / `resolved_violations` 按诊断码集合差,`can_tighten` = 无新增且无退化。
- 基线文件缺失字段或 `schema_version` 不是 `1.0` → 运行时错误(退出码 1)。防篡改属仓库治理(基线文件的修改须人工审签),与 §3 棘轮基线同一原则;工具侧不做不可信的「可信锚」。
- 绝对红线永远生效,基线只在其之上收紧。

### 2.7 退出码对齐规范

| 常量 | 值 | 含义 |
| --- | --- | --- |
| `EXIT_OK` | 0 | 全部通过 |
| `EXIT_RUNTIME` | 1 | 运行时/环境错误、用法错误(规范表无单独用法码,归 1) |
| `EXIT_ARCH_OR_LINT` | 2 | 静态 Lint、切片跨界、棘轮基线退化 |
| `EXIT_ERGONOMIC` | 3 | EI 不变量失败 |
| `EXIT_PERF` | 4 | 性能/预算红线 |
| `EXIT_SECURITY` | 5 | 安全/HITL 阻断 |
| `EXIT_ESCALATION` | 6 | 需人工裁决 |

`forma bench`:`--gate` 下有 error 级诊断 → 4;不带 `--gate` 只报告,恒 0(运行时错误除外)。

## 3. 测试(行为化命名)

| 测试 | 验证 |
| --- | --- |
| `percentile_uses_nearest_rank` | P99/P95 取升序第 `ceil(p·n)` 个 |
| `virtual_list_recycles_only_changed_rows` | 序号变化的行才换文案;占位高度跟随 |
| `frame_samples_and_ttff_come_from_the_stopwatch` | 注入计时器 → 样本与 TTFF 可预测 |
| `l1_hit_rate_comes_from_the_phase_delta` | 命中率 = 阶段内命中 / (命中 + 未中) |
| `gate_passes_within_red_lines` | 全部达标 → `status: pass`、0 条诊断 |
| `gate_reports_one_diagnostic_per_breached_line` | 每条越线一个诊断码,退出码 4 |
| `rss_unavailable_is_info_not_failure` | 无 RSS 且下界未越线 → 仅 info |
| `baseline_regression_is_detected` | 确定性指标超 ±5% → `BASELINE_REGRESSION`;时间类漂移只出 info;改进 → `can_tighten` |
| `repetitions_take_the_least_contended_run` | 多遍里采纳稳态 P99 最小的一遍;时长对全部遍数负责 |
| `baseline_with_wrong_schema_is_a_runtime_error` | 退出码 1 |
| `envelope_json_roundtrips` | 序列化含全部信封字段,可反序列化 |
| `parse_bench_flags` / `parse_rejects_unknown_bench_flag` | CLI 参数解析 |
| `run_bench_emits_consistent_status_and_exit_code` | 端到端(小规模参数),`status` 与退出码一致 |

既有 `checkpoint` 测试里对 `EXIT_USAGE` / `EXIT_FAILURE` 的断言随常量对齐一并更新。

## 4. 更正与作废留痕

- **作废**:`crates/forma-cli/src/lib.rs` 既有常量口径「用法错误 = 2、运行时失败 = 3」。原因:与规范退出码表冲突(2 = ARCH_OR_LINT_VIOLATION,3 = ERGONOMIC_INVARIANT_FAIL),规范明令禁止子命令自创冲突状态码。`forma checkpoint` 的失败退出码由 2/3 改为 1,行为变更,详设 `PHASE-3-HARNESS-H2B-CHECKPOINT-CLI.md` 表后补作废说明。
- **说明**:本门禁的负载不是 `CollectionView` 组件,只是等价负载形态;组件化、窗口化回收策略与强制回收(规范 core-engine L491)不在本里程碑。

## 5. 边界与登记差距

- 冷启动 TTFF 不含进程启动与字体加载之外的壳层初始化(无桌面壳可测);桌面壳产物出现后补测。
- RSS 仅 Linux 可读;macOS/Windows 无 std 接口且红线禁 `unsafe`,上报 `null`。
- 基线文件的防篡改依赖仓库审签治理;远端 CI 与 `CODEOWNERS` 仍缺外部条件。
- 时间类指标不进棘轮比较(依据见 §2.6)。要在共享机器上自动拦「红线内的缓慢变慢」,需要校准化相对计时(同进程跑一段参考负载做归一)或按机型分基线,两者都未做。
- 实测数字在完成后回填 §6。

## 6. 实测

两端均为 release 构建的最终二进制;负载 10,000 项、滚动 360 帧、缩放 300 帧、重复 5 遍(时间类取稳态 P99 最小的一遍)。

| 指标 | 红线 | macOS(后台有其他会话的容器与模拟器) | podman Linux(`rust:1.99-trixie`) |
| --- | --- | --- | --- |
| TTFF | `< 150 ms` | 22.5–34.1 ms | 5.08 ms |
| P99 帧时 | `< 8.33 ms` | 1.03–1.40 ms | 1.279 ms |
| P95 帧时 | `< 6.5 ms` | 0.77–1.02 ms | 0.958 ms |
| 缩放 P99 | 只上报 | 0.62–1.83 ms | 0.786 ms |
| 缩放阶段 L1 命中率 | `> 95%` | 100% | 100% |
| 滚动阶段 L1 命中率 | 只上报 | 99.58% | 99.58% |
| RSS | `< 20 MB` | 读不到(info) | 10.03 MiB |
| 结构字节 | 同上下界 | 1.83 MiB | 1.83 MiB |
| 产物体积 | 只上报 | 8.95 MiB | 9.10 MiB |
| 全程 | `≤ 45 s` | 1.58–1.90 s | 1.54 s |
| 退出码 | — | 0 | 0 |

- Linux 那一遍诊断列表为空(连 info 都没有),token 估算 404。
- 相位剖析(Linux 均值 / 峰值):GPU Submit / Headless 175.7 / 977 µs,Layout & Text Co-Pass 249.4 / 966 µs,Incremental Paint & Scene 27.2 / 125 µs,其余五个相位均值都不到 1 µs——帧时间的大头是离屏光栅与文本布局。
- 棘轮全配对验证(macOS,八个基线 × 各八次新运行,共 64 次):全部通过,其中 6 次带 info 级 `FORMA_BENCH_TIMING_DRIFT`。
- 滚动阶段命中率 99.58%:可视 20 行循环复用,每换一行产生一次键级未中。
- 规范 L846 的验收数字是「10,000 项虚拟列表 120 FPS、冷启动 `< 150 ms`、内存 `< 20 MB`」:后两项达标;帧率按 P99 `< 8.33 ms` 判,达标。
