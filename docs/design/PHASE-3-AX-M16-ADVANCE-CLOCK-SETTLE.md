# AX-M16 · advance_clock 步进动效直至静止(详设)

状态:已实现(提交见工作日志)
规范锚点:ai-native §2.3 工具表(`forma/advance_clock` | ReversibleMutation | ≤ 400 tok | 步进 VirtualClock,`ms=16` 或 `until="springs_settled"`);platform-dlp §3.3 动效运行时(宿主每帧在 tick 前调 `step_motion`)。
前置:AX-M6B(治理通道与分级表)、AX-M15(`dispatch_input` 键位与文本)。

## 1. 起因

AX-M15 交付后逐工具核对规范参数,`advance_clock` 有三处与规范不符:

| # | 规范 | 实现(AX-M1 起) | 后果 |
| --- | --- | --- | --- |
| 1 | 参数名 `ms`,或 `until="springs_settled"` | 只收 `ns` | Agent 按规范调用直接被拒;没有「跑到静止」的入口 |
| 2 | 步进 VirtualClock 以消除动画测试竞态 | 只拨时钟;不动效、不跑帧 | 弹簧只经 `FrameEngine::step_motion(dt)` 推进,拨完针画面纹丝不动——静默空操作,与 AX-M15 的 `key` 同类 |
| 3 | RiskTier = ReversibleMutation | ReadOnly(AX-M6B 分级表沿用,无理由) | 一个会跑帧、改滚动偏移的写入被按只读直通 |

## 2. 目标 / 非目标

目标:让 `advance_clock` 真正推进时间——时钟、动效、帧三者同步;提供 `until="springs_settled"`;分级对齐规范。

非目标:不新增帧相位;不改 `step_motion` 的语义与调用约定(宿主仍然自己驱动);不实现真实墙钟等待。

## 3. 行为口径

### 3.1 参数(三选一)

| 形态 | 含义 | 步数 |
| --- | --- | --- |
| `{"ms": 16}` | 规范名;非负有限数,毫秒 | 1 |
| `{"ns": 16_000_000}` | 既有调用兼容;非负有限数,纳秒 | 1 |
| `{"until": "springs_settled"}` | 每步 16 ms,直到无活跃动效 | ≤ 1024(≈16.4 s) |

拒绝(`CapabilityDenied`,不留半步):`ms` 与 `ns` 同时出现;`ms`/`ns` 与 `until` 同时出现;三者全缺;负数或非有限数;`until` 不是 `springs_settled`;类型不对。
理由:时间步长是确定性的输入,歧义参数不能靠默认值猜。

### 3.2 一步 = 时钟 + 动效 + 帧

每一步依次执行:

1. `engine.clock.advance_ns(delta_ns)`
2. `engine.step_motion(delta_ns as f32 / 1e9)`
3. `engine.tick(graph, root)`

第 3 步不可省:滚动偏移与入场透明度在 tick 里才进入场景与紧凑快照,Agent 紧接着的 `capture_frame` / `inspect_tree` 读的才是推进后的画面。

「静止」的定义取自引擎现有判据:`fades` 与 `scroll_inertia` 两张表都为空(`step_motion` 在 `is_settled()` 后清理条目)。引擎为此暴露 `FrameEngine::motion_active() -> bool`。

### 3.3 返回(5 个键,远低于 400 tok)

| 键 | 类型 | 含义 |
| --- | --- | --- |
| `now_ns` | number | 推进后的虚拟时钟 |
| `advanced_ms` | number | 本次实际推进的毫秒数(frames × 步长) |
| `frames` | number | 跑过的帧数(单步恒为 1) |
| `settled` | boolean | 末步之后没有活跃动效 |
| `truncated` | boolean | `until` 模式到了上限仍未静止(单步恒为 false) |

`truncated: true` 不报错:不收敛的动效是应用侧问题,如实标记比抛错更便于定位。

### 3.4 分级

目录里 `advance_clock` 改为 `ReversibleMutation`:经 `call_governed` 调用时自动 begin → commit/rollback,返回 `Some(CheckpointId)`,与 `dispatch_input` 同道。AX-M6B 分级表同步改写。

## 4. 改动面

| 文件 | 改动 |
| --- | --- |
| `crates/forma-engine/src/engine.rs` | 新增 `pub fn motion_active(&self) -> bool`(插在 `step_motion` 之前)+ 1 测试 |
| `crates/forma-ax/src/server.rs` | `advance_clock` 重写;目录项 schema/描述/RiskTier;4 测试 |
| `docs/design/PHASE-3-AX-M6B-GOVERNED-TOOLS.md` | 分级表把 `advance_clock` 移到 ReversibleMutation 行 |

不涉及 kernel,红线 1/2/2b 不动;无新增依赖。

## 5. 测试

| 层 | 测试 | 断言 |
| --- | --- | --- |
| engine | `motion_active_reflects_fades_and_inertia` | 起始 false;`begin_enter_transition` 后 true;步进到静止后 false;`begin_scroll_fling` 后再 true |
| ax | `advance_clock_accepts_ms_and_runs_a_frame` | `ms: 16` → `now_ns = 16_000_000`、`frames = 1`、`advanced_ms = 16`、`settled = true`;引擎帧号前进 1 |
| ax | `advance_clock_until_springs_settled_stops_when_motion_rests` | 入场过渡 + 滚动惯性同时活跃时 `until` 返回 `settled = true`、`truncated = false`、`frames > 1` 且 < 1024;`now_ns = frames × 16 ms`;之后 `motion_active()` 为 false |
| ax | `advance_clock_rejects_conflicting_or_unknown_params` | ms+ns、ms+until、全缺、负数、未知 `until` 各自 `CapabilityDenied`,时钟不动 |
| ax | `advance_clock_is_reversible_mutation_per_spec` | 目录里该工具的 `risk_tier` 为 `ReversibleMutation` |

既有 `advance_clock_advances_virtual_time`(`ns` 两次累计 1500 → 2000)保持通过。

## 6. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`(macOS + podman `rust:1.99-trixie`)、`cargo build -p forma-kernel --no-default-features`。

## 7. 登记差距(本轮不做)

同一次逐工具核对里发现、但需要独立详设的两项:

| 项 | 规范要求 | 现状 | 需要先定的事 |
| --- | --- | --- | --- |
| `forma/set_adaptive_env` | ReversibleMutation,≤ 600 tok;dlp / window_size / pointer / text_scale / contrast_mode / glass_opacity / reduced_motion | **已落地(AX-M17,`PHASE-3-AX-M17-ADAPTIVE-ENV.md`)**:内核持有四轴子集,引擎消费 `window_size` / `text_scale` / `reduced_motion`,审计下限跟随 `pointer`;`contrast_mode` / `dlp` 自 E-M8 起重解析令牌并改像素,`glass_opacity` 只入环境与裁决 | 未做部分见 AX-M17 §5 与 E-M8 §5(`glass_opacity` 的像素后果等)。更正留痕:原「三者只入环境与裁决,不改像素」「令牌与材质的重解析路径未做」已作废 |
| `forma/query_telemetry` | ≤ 600 tok;8 阶段 P0–P7 耗时直方图、L1/L2 文本缓存命中率、内存/显存水位 | 已落地(`PHASE-3-AX-M18-FRAME-TELEMETRY.md`):相位与整帧直方图、L1/L2 命中率、结构化内存水位 | 本行原先登记的缺口已关闭;显存水位仍待 GPU 后端(回 `null`) |
