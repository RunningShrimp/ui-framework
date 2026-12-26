# MOTION-M4 · 动效运行时(弹簧求解 + 滚动惯性)

## 目标

把 DLP-M3 的弹簧契约(`forma-design::motion` 的 ζ/k 预设)接进帧循环:提供确定性、
可中断、可回归的逐帧状态机,首个消费场景是**滚动惯性(fling)**;不新增帧相位,
由宿主在 `tick` 前调用(与 `apply_events` 同层)。

## 契约(`crates/forma-engine/src/motion.rs`)

```rust
pub struct Spring { pub damping_milli: u16, pub stiffness: u16 }
pub struct SpringState { pub value: f32, pub velocity: f32 }
pub struct SpringSolver { /* target, spring, state */ }
pub struct ScrollInertia { /* velocity */ }
```

- `SpringSolver`:**半隐式欧拉**(m=1,`a=-k(x-target)-2ζω·v`),步长钳制 `MAX_STEP_SECONDS=0.05`,
  无超越函数 → 确定性、no_std 友好、可逐帧回归;
  - `retarget(t)` **保留位置与速度**(可中断过渡从中途速度接续,不重新起跑);
  - `is_settled(ε)`:位置与速度同时低于阈值。
- `ScrollInertia`:指数摩擦 `v *= e^{-4·dt}`(60fps 每帧保留约 93.6%),`STOP_VELOCITY=12px/s`;
  位移经 `[0, max]` 钳制,撞界即停,反向/贴边不抖动。
- 引擎入口:`FrameEngine::begin_scroll_fling(node, v)` / `step_motion(dt) -> usize`
  (逐节点推进、钳制、清理耗尽惯性)。`step_motion` 在 `tick` 前调用:同帧
  `refresh_glyphs` 会按新偏移扣减,字形与矩形一致(ADR-007)。

## 为什么不用设计层的解析解

`forma-design::motion::SpringSpec::sample(t)` 依赖 `std` 指数函数且是**绝对时间采样**;
运行时需要逐帧增量、可中断与速度状态,且引擎依赖收口 kernel+layout+text(ADR-005,
不得依赖 design)。两层各司其职:契约层给参数与视觉验收,运行时给积分与播放控制;
宿主(L6)把 `SpringSpec` 映射为 `Spring`(千分比字段同名,零成本)。

## 验收

- 5 个单测:临界阻尼不过冲、欠阻尼过冲后收敛、`retarget` 不改状态且从当前速度接续、
  惯性衰减至停且不越界、撞界立即停止且重放为零位移;
- 演示 `cargo run -p forma-ax --example motion_demo`:同列表 fling 600px/s,
  偏移 10→19.36→28.11→36.29→40(钳制到 max_scroll=40)并抓 0/4/9 帧 PNG;
- workspace 测试全绿(macOS + podman Linux)。

## 范围外

- 场景过渡(淡入/滑动)需要渲染层每帧透明度/位移属性,留待 R-M3;
- 手势速度估计与 fling 触发策略(平台速度阈值)由后端(L1)负责;
- 可访问性 Reduced Motion 的运行时降级由宿主读 `environment.reduced_motion` 后
  直接不调 `begin_scroll_fling`(契约层 `effective` 已给语义)。
  **作废说明(2026-12-10,AX-M17)**:上面这条「宿主侧约定」不再是唯一防线——引擎现在
  持有环境,减少动效时 `begin_enter_transition` 与 `begin_scroll_fling` 一律不登记
  (后者视为取消),切换时在途动效立即清空。宿主约定保留。见
  `PHASE-3-AX-M17-ADAPTIVE-ENV.md` §2.2。
