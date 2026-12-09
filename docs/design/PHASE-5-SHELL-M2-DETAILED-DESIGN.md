# PHASE-5 · 壳层 M2(事件泵运行时)实现设计

> 状态:实现级设计(M2) | 真相源:总纲 L85/L213-216(壳层 L1)、core-engine §4.1(P0 输入 → P6 提交的宿主驱动侧)、M1 详设(`PHASE-5-SHELL-M1-DETAILED-DESIGN.md`,「后端在 M2 以 Surface 实现方接入」)。

## 1. 目标

M1 定义了「窗口是什么、事件怎么来」(`Surface` + `HeadlessShell`),但没有**驱动**:事件躺在队列里不会变成帧。M2 补上事件泵运行时 `ShellRuntime<S: Surface>`,把「排空事件 → 映射到引擎 → 触发重绘 → 回收窗口」编排成确定性循环;平台后端只实现 `Surface` 即可接入,CI 用 `HeadlessShell` 全链路可测。

## 2. 契约

```rust
pub struct ShellRuntime<S: Surface> { /* shell + windows */ }

impl<S: Surface> ShellRuntime<S> {
    pub fn new(shell: S) -> Self;
    pub fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError>;
    pub fn attach(&mut self, id: WindowId, engine: FrameEngine, root: NodeId) -> Result<(), FormaError>;
    pub fn pump(&mut self, graph: &ReactiveGraph) -> Result<PumpReport, FormaError>;
    pub fn last_report(&self, id: WindowId) -> Option<&TickReport>;
    pub fn engine(&self, id: WindowId) -> Option<&FrameEngine>;
    pub fn attached(&self) -> usize;
    pub fn shell(&self) -> &S; pub fn shell_mut(&mut self) -> &mut S;
}

pub struct PumpReport {
    pub events: usize,      // 本次排空事件数(含未附着窗口)
    pub redraws: usize,     // 实际驱动 tick 的窗口帧数
    pub closed: Vec<WindowId>,
    pub exited: bool,       // 收到关闭请求 → 宿主退出事件泵
}
```

## 3. 语义

1. **attach 先决**:窗口必须已 `open` 且未关闭、且不重复附着;引擎 `viewport` 取窗口当前逻辑尺寸(布局单位 px,缩放因子不参与,与 M1 `WindowSpec::size` 一致)。
2. **pump 顺序**:单次 `poll` 排空 → 按发生顺序逐事件 `apply_event`(Resized 更新 viewport)→ `RedrawRequested` 立即 `tick`(同一帧内 Resized 先于重绘生效)→ `CloseRequested` 回收到期窗口并置 `exited`。
3. **未附着窗口的事件**:只计数,不驱动引擎、不报错(Opened 常先于 attach 到达)。
4. **关闭回收**:`ShellRuntime` 移除窗口并调 `Surface::close`(幂等);`close` 出错则透传。
5. **错误透传**:`tick` 的相位守卫/布局错误原样返回;宿主可重试或终止。

## 4. 测试(7)

`runtime.rs`:`pump_ticks_attached_window_on_redraw_event`、`resize_event_updates_viewport_before_next_tick`、`close_request_reclaims_window_and_reports_exit`、`unattached_window_events_are_counted_without_ticking`、`two_windows_tick_independently`、`attach_to_unknown_window_fails`、`attach_twice_is_rejected`。

## 5. 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`;podman Linux(rust:1.99-trixie)全量测试;`no_std` 内核构建不受影响(本 crate 仅 std)。

## 6. 后续(M3)

平台后端以 `Surface` 实现接入(Web Canvas / Cocoa / Wayland 其一),`ShellRuntime` 不变;`pump` 之上加宿主循环(至 `exited`)+ 呈现 FPS/丢帧统计。
