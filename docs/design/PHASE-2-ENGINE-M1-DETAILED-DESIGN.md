# Phase 2 · 引擎 M1 详设：`forma-engine` 帧循环总编

- 状态：已批准（对应 ADR-005）
- 日期：2026-12-09
- 规范锚点：core-engine §4.1（八相位帧循环与 120Hz 预算）、§4.2（Push-Pull Signals）、§4.3（内核表）、§4.4（布局）、§7.3（@eN）；ADR-005。

## 1. 目标与 M1 范围

把 `forma-kernel`（守卫 + Signals + 事件 + 语义树 + @eN）与 `forma-layout`（taffy 适配 + 裁剪）、`forma-text`（parley 测量）组装为**单线程确定性 `tick()`**：

- **M1 交付**：`FrameEngine::tick` 主链 P0→P1→P2→P3→P4(占位)→P7；`TextBridgeAdapter`；`NullBackend`；`TickReport`。
- **M1 不做**：真渲染（vello_cpu，随 `forma-render`）；P5/P6 命中回执接线（`hit_test` 已在 forma-layout 提供，M2 接输入回执）；多窗口/异步事件队列。

## 2. FrameEngine 结构（`engine.rs`）

```rust
pub struct FrameEngine {
    pub tree: NodeArena,
    pub styles: StyleTable,
    pub cache: LayoutCacheTable,
    pub text: TextEngine,
    pub scheduler: FrameScheduler,
    pub bus: EventBus,
    pub ax: AccessibilityTree,
    pub backend: Box<dyn RenderBackend>,
    viewport: Size,
    prev_snapshot: Option<CompactSnapshot>,
}
```

- 所有权聚合，字段全 `pub`（组合根直改，测试友好）；引擎不额外建锁。
- 构造 `FrameEngine::new(viewport: Size) -> Self`：各子系统 `new()` 初始化，backend 默认 `NullBackend`。

## 3. tick 流水线（`tick(&mut self, owner: &Owner, root: NodeId) -> Result<TickReport, FormaError>`）

| 相位 | 动作（内核 API） | 契约 |
| --- | --- | --- |
| 进入 | `scheduler.begin_frame()` | 相位机回 P0；重复 begin 报错由守卫承担 |
| P0 | 无入参事件（M1 事件由外部 `bus.dispatch` 直调） | `tick` 只负责相位推进；输入派发留组合根（见 §8） |
| P1 | `owner.flush()` | Signal 收敛；熔断错误原样上抛终止本帧 |
| P1→P3 | `owner.set_write_guard(Some(FramePhase::P3))`（经 ReactiveContext） | 布局起禁写业务 Signal（§4.1） |
| P2 | `ax` 已由应用侧维护；引擎不做校验（内核 P2 守卫在建表时强制） | 语义树与树一致性由 `register/unregister` 保证 |
| P3 | `run_layout_passes(\|pass\| …)` 闭包内调 `forma_layout::run_layout_with_text(&tree, root?, &viewport, &styles, &mut cache, Some(&mut TextBridgeAdapter::new(&mut self.text)), dirty)` | 迟滞收敛判据见 §3.1；轮数入报告 |
| P4 | `self.backend.render(frame_index)` | 占位渲染；后端错误上抛 |
| P7 | `render_compact(&ax)` → 与 `prev_snapshot` 做 `render_diff`，暂存新快照 | 首帧无 Diff（`prev=None`） |
| 收尾 | `scheduler.end_frame()` | 返回 `TickReport` |

- 布局根由组合根每帧经 `tick(…, root)` 显式传入（引擎不做根推断，无状态原则）；无父节点校验交由 `run_layout_with_text` 内部（根必须存在于树）。
- 引擎不持 `leaf_texts` 表校验：`leaf_text` 缺位时回退 L-M1 样式驱动路径（forma-layout 既有行为）。

### 3.1 迟滞收敛判据（P3 闭包内）

- 每轮对**根节点**取 `cache.final_layout(root)` 尺寸；与上一轮比较，宽高差均 `≤ LAYOUT_HYSTERESIS_DP(4.0)` 判 `PassOutcome::Converged`，否则 `Split` 继续；轮数由内核守卫封顶 `MAX_LAYOUT_PASSES=4`。
- 第一轮无条件继续（无基准）。dirty 集来自上一帧记录的尺寸变化节点（M1 简化：每帧 `dirty=None` 全树；§6 裁剪能力已在 layout 层就绪，接入随 M2 的变更追踪）。

## 4. TextBridgeAdapter（`bridge.rs`）

```rust
pub struct TextBridgeAdapter<'a> { text: &'a mut TextEngine }
impl LeafTextBridge for TextBridgeAdapter<'_> {
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText>;       // 从 StyleTable? 否——见下
    fn measure(&mut self, text: &str, font_size: f32, weight: u16, max_width: Option<f32>) -> (f32, f32);
}
```

- 叶子文本载荷不属 `StyleTable`；M1 采用**引擎侧载荷表** `leaf_texts: BTreeMap<NodeId, LeafText>`（`FrameEngine` 字段，`set_leaf_text` 公开），`leaf_text` 从该表取——与应用状态解耦，等 Forma-TS/前端 DSL 落地后改由组合根注入。
- `measure` 直通 `TextEngine::measure`（签名以 forma-text 现状为准）。

## 5. RenderBackend（`render.rs`）

```rust
pub trait RenderBackend {
    fn render(&mut self, frame: u64) -> Result<(), FormaError>;
}
pub struct NullBackend { pub frames: u64 }   // 只计数,验证 P4 被调
```

- Trait 对象经 `Box<dyn RenderBackend>` 持有；`set_backend` 替换。vello_cpu 后端属 `forma-render`（不在本 crate）。

## 6. TickReport（`engine.rs`）

```rust
pub struct TickReport {
    pub frame: u64,                  // 引擎自增帧号
    pub layout_passes: u32,          // P3 实际轮数
    pub compact_rendered: String,    // P7 @eN 文本
    pub compact_diff: Option<String>,// P7 增量 Diff 文本(首帧 None)
}
```

## 7. 测试矩阵（`#[cfg(test)]`，行为化命名）

1. `tick_drives_phases_in_order_and_ends_frame`：spy 记录 begin→flush→布局→render→compact→end 次序。
2. `layout_converges_within_max_passes`：嵌套盒两轮收敛，`layout_passes == 2`。
3. `hysteresis_split_continues_until_cap`：构造振荡尺寸，验证第 4 轮封顶（守卫错误或返回轮数=4）。
4. `write_guard_blocks_signal_set_after_layout`：P3 后 `signal.set` 应得 `ReactiveWriteGuard` 类错误（内核守卫）。
5. `compact_diff_empty_between_identical_frames`：连续两 tick 无变化 → `diff` 为空/None，文本相等。
6. `text_bridge_adapter_measures_via_text_engine`：Mock/真 `TextEngine` 度量一致（bridge_round_trips 同型断言）。
7. `null_backend_counts_frames`：`frames` 逐帧 +1。

## 8. 与后续里程碑的接口

- **M2**：`bus.dispatch` 输入队列接入 `tick(inputs)`（事件由组合根投递）、P5/P6 命中回执（`forma_layout::hit_test`）、dirty 变更追踪接 §6 裁剪。
- **forma-ax**：`TickReport.compact_rendered/compact_diff` 即 @eN 快照源；引擎不内嵌 MCP（L6 职责）。
