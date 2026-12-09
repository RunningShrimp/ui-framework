# PHASE-2 · R-M6 呈现规划器（PresentPlanner）

## 1. 问题

R-M5 让 `CpuBackend` 能按脏区局部重绘，但**上屏决策**散落在调用方：引擎每帧都把 `damage` 交给平台层，
平台层再各自判断「整帧 / 局部 / 跳过」。静态界面（无任何可视变化）在 60/120Hz 下仍每帧整帧贴图，
移动端会持续唤醒 GPU/合成器。R-M6 把上屏决策收敛为一个平台无关、可单测的规划器。

## 2. 契约（`forma-shell::present`）

```rust
pub enum PresentDecision {
    Skip,                    // 无可视变化：平台侧零拷贝
    Full,                    // 整帧上屏
    Partial(Vec<Rect>),      // 仅拷贝脏区
}

pub struct PresentStats { pub frames: u64, pub full: u64, pub partial: u64, pub skipped: u64 }

pub struct PresentPlanner { /* viewport + stats */ }

impl PresentPlanner {
    pub fn new() -> Self;
    pub fn decide(&mut self, viewport: (u32, u32), damage: &[Rect]) -> PresentDecision;
    pub fn stats(&self) -> PresentStats;
}
```

决策规则（顺序判定）：

| 条件 | 决策 | 理由 |
| --- | --- | --- |
| 首帧，或视口尺寸变化 | `Full` | 平台缓冲内容未知/尺寸变了，必须重铺 |
| `damage` 为空 | `Skip` | 场景与布局均无变化，像素必然不变 |
| 脏区并集面积 ≥ 视口 60% | `Full` | 局部拷贝 + 重绘成本超过整帧 |
| 脏区块数 > `MAX_PARTIAL_RECTS`(8) | `Full` | 碎片化贴图抖动 |
| 其余 | `Partial(damage)` | 典型情况：局部编辑、悬停、过渡小区域 |

常量：`FULL_FRAME_RATIO: f32 = 0.6`、`MAX_PARTIAL_RECTS: usize = 8`。统计计数器只用于观测与测试，
不参与决策。

## 3. 集成点

- `ShellRuntime` 持有 `planner: PresentPlanner`；`present` / `present_in_shell` 先从引擎报告的
  `TickReport.damage` 得到决策，再分派到 `PresentTarget::present` / `present_damaged`；`Skip` 不触碰平台层。
- 曝光 `ShellRuntime::present_stats()` 供指标与 e2e 断言。
- 平台侧语义：
  - `MemoryTarget`/`CanvasTarget`：`present_damaged` 支持子矩形；
  - `MacSurface`（NSImageView）：只能整图替换，`present_damaged` 对空脏区跳过、非空退回整帧
    （语义正确，无增量收益——记录在案，不隐瞒）。

## 4. 验收

- 单测（`forma-shell`，共 6 条规划器用例 + 1 条 runtime 行为用例）：
  - 首帧 `Full`；静态帧 `Skip` 且平台零调用；小改动 `Partial` 且脏区非空；≥60% 面积 `Full`；
    >8 块 `Full`；视口变化 `Full`。
  - runtime：`present_planner_skips_static_frames_and_passes_damage_on_change` 断言首帧整帧、
    次帧跳过、改色帧局部且脏区非空、`present_stats = (1,1,1)`。
- 门禁：workspace 全量 + podman Linux + no_std + wasm32 + fmt/clippy。

## 5. 非目标

- 不做垂直同步/帧率节流（调度层职责）。
- 不做平台侧的合成器级增量（如 Metal 脏区纹理上传，超出 CPU 光栅边界）。
