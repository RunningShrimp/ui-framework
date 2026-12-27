//! 统一事件驱动宿主循环(`UnifiedHostLoop<S, W>`,SPEC-V2-01 / ADR-024)。
//!
//! 收敛 `ShellRuntime`、`native::FrameScheduler` 与独立轮询循环为单一确定性编排器:
//! 1. 排空 [`Surface::poll`] 进入 [`Reactor`] 的 [`crate::reactor::EventCoalescer`] 并执行
//!    [`Reactor::run_once`];
//! 2. 在 P0 阶段(`engine.tick_with_inputs` 启用 P3 写守卫之前)运行所有已注册的
//!    [`ComputeDrainHook::drain`];
//! 3. 驱动脏窗口完成帧循环并按目标能力选择 [`PresentFrame::SceneDirect`] 或 CPU 光栅化回退
//!    ([`FrameEngine::capture_rgba`]);
//! 4. 增量推送 IME 光标矩形与 AccessKit v3 增量至 [`OsShellBridge`];
//! 5. 处理延迟关闭窗口并回收资源。
//!
//! 命令执行统一经由 [`UnifiedHostLoop::invoke_command`] 委托
//! [`CommandRegistry::invoke_with_ledger`],确保破坏性命令严格执行一次性 HITL 证明核销。

use std::collections::BTreeMap;
use std::sync::Arc;

use forma_kernel::{
    AccessKitTreeUpdate, CommandContext, CommandId, CommandRegistry, FormaError, HitlLedger,
    NodeId, OsShellBridge, PayloadValue, ReactiveContext, ReactiveGraph, Rect, VirtualClock,
    WindowChromeSpec,
};
use forma_layout::Size;

use crate::compute::{CommitReport, ComputePool};
use crate::engine::FrameEngine;
use crate::platform::{ImeEvent, Modifiers, PlatformEvent, WindowEvent};
use crate::present::{PresentFrame, PresentTarget};
use crate::reactor::{Reactor, ReactorConfig, ReactorTickStats, ReactorWaiter, VirtualWaiter};
use crate::surface::{ShellEvent, Surface, WindowId, WindowSpec};

/// 默认单帧计算桥排空预算(1.5ms)。
const DEFAULT_COMPUTE_BUDGET_NS: u64 = 1_500_000;

/// P0 计算桥接排空钩子(由上层适配器包装 [`crate::compute::ComputeBridge`])。
pub trait ComputeDrainHook {
    /// 在 UI 线程 P0 相位按预算排空计算事件并返回提交报告。
    fn drain(&mut self, budget_ns: u64) -> CommitReport;
}

/// 已注册 [`ComputeDrainHook`] 的句柄(`Copy` 值句柄)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct BridgeHandle(pub u64);

/// [`UnifiedHostLoop`] 配置参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostLoopConfig {
    /// 六阶段反应器配置。
    pub reactor: ReactorConfig,
    /// 每帧 P0 计算桥接排空预算(纳秒)。
    pub compute_budget_ns: u64,
    /// 可选垂直同步间隔(纳秒)。
    pub vsync_interval_ns: Option<u64>,
}

impl Default for HostLoopConfig {
    fn default() -> Self {
        Self {
            reactor: ReactorConfig::default(),
            compute_budget_ns: DEFAULT_COMPUTE_BUDGET_NS,
            vsync_interval_ns: None,
        }
    }
}

/// 单轮 [`UnifiedHostLoop::step_once`] 的执行报告。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostTickReport {
    /// 反应器本轮六阶段统计。
    pub reactor: ReactorTickStats,
    /// 本轮 P0 提交的新鲜计算事件总数。
    pub compute_committed: usize,
    /// 本轮 P0 丢弃的过期计算事件总数。
    pub compute_dropped_stale: usize,
    /// 本轮实际驱动 `tick_with_inputs` 的窗口数。
    pub frames_ticked: usize,
    /// 是否收到窗口关闭请求(宿主据此退出 [`UnifiedHostLoop::run`])。
    pub exited: bool,
}

struct HostedWindow {
    engine: FrameEngine,
    root: NodeId,
    graph: ReactiveGraph,
    target: Box<dyn PresentTarget>,
    scale_factor: f32,
    dirty: bool,
    last_ime: Option<Rect>,
}

/// 统一事件驱动宿主循环(`Surface` + `Reactor` + `ComputePool` + `CommandRegistry`)。
pub struct UnifiedHostLoop<S: Surface, W: ReactorWaiter> {
    surface: S,
    reactor: Reactor<W>,
    config: HostLoopConfig,
    clock: VirtualClock,
    compute_pool: Arc<ComputePool>,
    bridges: BTreeMap<BridgeHandle, Box<dyn ComputeDrainHook>>,
    next_bridge_id: u64,
    commands: CommandRegistry,
    hitl_ledger: HitlLedger,
    bridge: Option<Arc<dyn OsShellBridge>>,
    windows: BTreeMap<WindowId, HostedWindow>,
}

impl<S: Surface, W: ReactorWaiter> UnifiedHostLoop<S, W> {
    /// 构造统一宿主循环并启动有界共享 [`ComputePool`]。
    #[must_use]
    pub fn new(surface: S, waiter: W, config: HostLoopConfig, clock: VirtualClock) -> Self {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
        Self {
            surface,
            reactor: Reactor::new(waiter, config.reactor),
            config,
            clock,
            compute_pool: Arc::new(ComputePool::new(workers, 256)),
            bridges: BTreeMap::new(),
            next_bridge_id: 1,
            commands: CommandRegistry::new(),
            hitl_ledger: HitlLedger::new(),
            bridge: None,
            windows: BTreeMap::new(),
        }
    }

    /// 获取宿主共享计算线程池句柄。
    #[must_use]
    pub fn compute_pool(&self) -> Arc<ComputePool> {
        Arc::clone(&self.compute_pool)
    }

    /// 注册在 P0 相位排空的计算桥接钩子。
    pub fn register_compute_bridge(&mut self, hook: Box<dyn ComputeDrainHook>) -> BridgeHandle {
        let handle = BridgeHandle(self.next_bridge_id);
        self.next_bridge_id = self.next_bridge_id.saturating_add(1);
        self.bridges.insert(handle, hook);
        handle
    }

    /// 注销已注册的计算桥接钩子;返回句柄是否存在。
    pub fn unregister_compute_bridge(&mut self, handle: BridgeHandle) -> bool {
        self.bridges.remove(&handle).is_some()
    }

    /// 只读访问统一命令注册表。
    #[must_use]
    pub fn commands(&self) -> &CommandRegistry {
        &self.commands
    }

    /// 可变访问统一命令注册表。
    pub fn commands_mut(&mut self) -> &mut CommandRegistry {
        &mut self.commands
    }

    /// 可变访问一次性 HITL 审批核销台账。
    pub fn hitl_ledger_mut(&mut self) -> &mut HitlLedger {
        &mut self.hitl_ledger
    }

    /// 唯一命令调用入口:无条件委托 [`CommandRegistry::invoke_with_ledger`],
    /// 确保破坏性命令执行一次性 HITL 证明核销。
    ///
    /// # Errors
    /// 命令不存在、HITL 校验/核销失败、命令禁用或处理器执行错误。
    pub fn invoke_command(
        &mut self,
        id: &CommandId,
        rctx: &ReactiveContext,
        cmd_ctx: CommandContext,
    ) -> Result<PayloadValue, FormaError> {
        self.commands
            .invoke_with_ledger(id, rctx, cmd_ctx, &mut self.hitl_ledger)
    }

    /// 通过底层 [`Surface`] 打开新窗口。
    ///
    /// # Errors
    /// 平台表面创建窗口失败时原样透传错误。
    pub fn open_window(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let id = self.surface.open(spec)?;
        if let Some(bridge) = &self.bridge {
            bridge.sync_window_chrome(&WindowChromeSpec {
                title: spec.title.clone(),
            });
        }
        Ok(id)
    }

    /// 将引擎、根节点、响应式图与呈现目标附着到已打开窗口。
    ///
    /// # Errors
    /// 窗口重复附着或未打开时返回 [`FormaError::InvalidOperation`]。
    pub fn attach_window(
        &mut self,
        id: WindowId,
        mut engine: FrameEngine,
        root: NodeId,
        graph: ReactiveGraph,
        target: Box<dyn PresentTarget>,
    ) -> Result<(), FormaError> {
        if self.windows.contains_key(&id) {
            return Err(FormaError::InvalidOperation {
                reason: "window already attached to UnifiedHostLoop".to_owned(),
            });
        }
        let size = self
            .surface
            .size(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "window is not open or has closed".to_owned(),
            })?;
        let scale_factor = self.surface.scale_factor(id).unwrap_or(1.0);
        let _ = engine.set_viewport(size);
        engine.on_backend_resize(size.width as u16, size.height as u16);
        self.windows.insert(
            id,
            HostedWindow {
                engine,
                root,
                graph,
                target,
                scale_factor,
                dirty: true,
                last_ime: None,
            },
        );
        Ok(())
    }

    /// 连接平台壳层桥接(用于窗口标题、IME 光标矩形与 AccessKit 增量推送)。
    pub fn set_bridge(&mut self, bridge: Arc<dyn OsShellBridge>) {
        self.bridge = Some(bridge);
    }

    /// 单步执行一轮宿主循环。
    ///
    /// # Errors
    /// 窗口 tick、呈现提交(含 [`FrameEngine::capture_rgba`])或关窗错误原样透传。
    pub fn step_once(&mut self) -> Result<HostTickReport, FormaError> {
        let polled = self.surface.poll();
        for event in &polled {
            if let Some((wid, platform_event)) = shell_event_to_platform(&self.surface, event) {
                self.reactor.coalescer_mut().push(wid, platform_event);
            }
        }

        let now_ns = self.clock.now_ns();
        let vsync_deadline_ns = self
            .config
            .vsync_interval_ns
            .map(|interval| now_ns.saturating_add(interval));
        let reactor_stats = self.reactor.run_once(now_ns, 0, vsync_deadline_ns);

        let mut closing: Vec<WindowId> = Vec::new();
        for (wid, event) in self.reactor.last_events() {
            match event {
                PlatformEvent::Window(WindowEvent::CloseRequested) => {
                    closing.push(*wid);
                }
                PlatformEvent::Window(WindowEvent::Resized {
                    logical,
                    physical,
                    scale,
                }) => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        let _ = win.engine.set_viewport(*logical);
                        win.engine
                            .on_backend_resize(physical.0 as u16, physical.1 as u16);
                        win.scale_factor = *scale;
                        win.dirty = true;
                    }
                }
                PlatformEvent::Window(WindowEvent::Redraw) => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        win.dirty = true;
                    }
                }
                PlatformEvent::Ime(ime) => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        match ime {
                            ImeEvent::Begin => {
                                let _ = win.engine.begin_composition_to_focus();
                            }
                            ImeEvent::Preedit(text) => {
                                let _ = win.engine.update_composition_to_focus(text);
                            }
                            ImeEvent::Commit(text) => {
                                let _ = win.engine.commit_composition_to_focus(text);
                            }
                            ImeEvent::Cancel => {
                                let _ = win.engine.cancel_composition_to_focus();
                            }
                        }
                        win.dirty = true;
                    }
                }
                PlatformEvent::Key {
                    text: Some(text),
                    pressed: true,
                    ..
                } => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        let _ = win.engine.insert_text_to_focus(text);
                        win.dirty = true;
                    }
                }
                PlatformEvent::Window(
                    WindowEvent::Focused(_) | WindowEvent::Suspended | WindowEvent::Resumed,
                )
                | PlatformEvent::Key { .. }
                | PlatformEvent::Pointer { .. }
                | PlatformEvent::Wheel { .. } => {}
            }
        }

        for &wid in &closing {
            self.reactor.defer_close(wid.0);
        }

        // P0:在任何窗口启动 P3 写守卫之前排空全部已注册计算桥接。
        let mut compute_committed = 0usize;
        let mut compute_dropped_stale = 0usize;
        let budget = self.config.compute_budget_ns;
        for hook in self.bridges.values_mut() {
            let commit = hook.drain(budget);
            compute_committed = compute_committed.saturating_add(commit.committed);
            compute_dropped_stale = compute_dropped_stale.saturating_add(commit.dropped_stale);
        }
        if compute_committed > 0 {
            for win in self.windows.values_mut() {
                win.dirty = true;
            }
        }

        let mut frames_ticked = 0usize;
        let bridge = self.bridge.clone();
        for (&id, win) in &mut self.windows {
            if !win.dirty {
                continue;
            }
            let tick = win.engine.tick_with_inputs(&win.graph, win.root, &[])?;
            win.dirty = false;
            frames_ticked = frames_ticked.saturating_add(1);

            let damage = tick.damage;
            if win.target.supports_scene_direct()
                && let Some(scene) = win.engine.last_recorded_scene()
            {
                let viewport = win.engine.viewport();
                let _ = win.target.present_frame(
                    id,
                    PresentFrame::SceneDirect {
                        scene,
                        damage,
                        viewport,
                        scale_factor: win.scale_factor,
                    },
                )?;
            } else {
                let pixels = win.engine.capture_rgba()?;
                let _ = win.target.present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(pixels),
                        damage,
                    },
                )?;
            }

            push_ime_caret_rect(bridge.as_ref(), &mut win.last_ime, &win.engine);
            push_accesskit_update(bridge.as_ref(), &mut win.engine);
        }

        // 延迟关闭窗口:本轮帧循环结束后再移除与回收表面(含未附着窗口)。
        let closed_any = !closing.is_empty();
        for id in closing {
            let _ = self.windows.remove(&id);
            if self.surface.is_open(id) {
                self.surface.close(id)?;
            }
        }
        let exited = closed_any && self.windows.is_empty();

        Ok(HostTickReport {
            reactor: reactor_stats,
            compute_committed,
            compute_dropped_stale,
            frames_ticked,
            exited,
        })
    }

    /// 持续驱动宿主循环直至收到窗口关闭请求。
    ///
    /// # Errors
    /// 任一轮 [`Self::step_once`] 的错误原样透传。
    pub fn run(&mut self) -> Result<(), FormaError> {
        loop {
            let report = self.step_once()?;
            if report.exited {
                return Ok(());
            }
        }
    }
}

impl<S: Surface> UnifiedHostLoop<S, VirtualWaiter> {
    /// 构造带确定性 [`VirtualWaiter`] 与 [`VirtualClock`] 的无头宿主循环。
    #[must_use]
    pub fn headless(surface: S, start_ns: u64, config: HostLoopConfig) -> Self {
        Self::new(
            surface,
            VirtualWaiter::new(start_ns),
            config,
            VirtualClock::new(start_ns),
        )
    }

    /// 推进虚拟时钟 `delta_ns` 并执行一轮 [`Self::step_once`]。
    ///
    /// # Errors
    /// 同 [`Self::step_once`]。
    pub fn advance_clock_ns(&mut self, delta_ns: u64) -> Result<HostTickReport, FormaError> {
        let _ = self.clock.advance_ns(delta_ns);
        self.step_once()
    }
}

fn shell_event_to_platform(
    surface: &impl Surface,
    event: &ShellEvent,
) -> Option<(WindowId, PlatformEvent)> {
    match event {
        ShellEvent::Opened { .. } => None,
        ShellEvent::Resized {
            id,
            width,
            height,
            scale_factor,
        } => Some((
            *id,
            PlatformEvent::Window(WindowEvent::Resized {
                logical: Size {
                    width: *width as f32,
                    height: *height as f32,
                },
                physical: (*width, *height),
                scale: *scale_factor,
            }),
        )),
        ShellEvent::ScaleChanged { id, scale_factor } => {
            let size = surface.size(*id)?;
            Some((
                *id,
                PlatformEvent::Window(WindowEvent::Resized {
                    logical: size,
                    physical: (size.width as u32, size.height as u32),
                    scale: *scale_factor,
                }),
            ))
        }
        ShellEvent::FocusChanged { id, focused } => {
            Some((*id, PlatformEvent::Window(WindowEvent::Focused(*focused))))
        }
        ShellEvent::RedrawRequested { id } => {
            Some((*id, PlatformEvent::Window(WindowEvent::Redraw)))
        }
        ShellEvent::CloseRequested { id } => {
            Some((*id, PlatformEvent::Window(WindowEvent::CloseRequested)))
        }
        ShellEvent::CompositionBegan { id } => Some((*id, PlatformEvent::Ime(ImeEvent::Begin))),
        ShellEvent::CompositionUpdated { id, text } => {
            Some((*id, PlatformEvent::Ime(ImeEvent::Preedit(text.clone()))))
        }
        ShellEvent::CompositionEnded { id, text } => {
            Some((*id, PlatformEvent::Ime(ImeEvent::Commit(text.clone()))))
        }
        ShellEvent::CompositionCancelled { id } => {
            Some((*id, PlatformEvent::Ime(ImeEvent::Cancel)))
        }
        ShellEvent::TextInput { id, text } => Some((
            *id,
            PlatformEvent::Key {
                key: None,
                text: Some(text.clone()),
                modifiers: Modifiers::NONE,
                pressed: true,
            },
        )),
    }
}

fn push_ime_caret_rect(
    bridge: Option<&Arc<dyn OsShellBridge>>,
    last_ime: &mut Option<Rect>,
    engine: &FrameEngine,
) {
    let Some(bridge) = bridge else {
        return;
    };
    let next = engine.focused_caret_rect().map(|(_, rect)| rect);
    match next {
        Some(rect) if last_ime != &Some(rect) => {
            bridge.update_ime_caret_rect(rect);
            *last_ime = Some(rect);
        }
        None if last_ime.is_some() => {
            bridge.update_ime_caret_rect(Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            });
            *last_ime = None;
        }
        _ => {}
    }
}

fn push_accesskit_update(bridge: Option<&Arc<dyn OsShellBridge>>, engine: &mut FrameEngine) {
    let Some(bridge) = bridge else {
        return;
    };
    if let Some(serialized) = engine.take_encoded_ax_update_v3() {
        bridge.push_accesskit_update(&AccessKitTreeUpdate { serialized });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::{Arc, Condvar, Mutex};

    use forma_kernel::{
        BackendKind, CommandHandler, CommandOutcome, CommandSpec, FrameStats, HitlApprovalProof,
        InputSource, InsertPos, LuminanceStats, PixelBuffer, RecordedSceneFrame, RenderBackend,
        RenderCapabilities, RiskTier, Role,
    };

    use super::*;
    use crate::compute::{ComputeBridge, ComputeEvent, TaskPriority};
    use crate::engine::{OverlayEntry, OverlayKind};
    use crate::headless::HeadlessShell;
    use crate::present::{MemoryTarget, PresentOutcome};

    struct CountingHandler(Rc<Cell<u32>>);

    impl CommandHandler for CountingHandler {
        fn execute(&mut self, _ctx: &CommandContext) -> Result<CommandOutcome, FormaError> {
            self.0.set(self.0.get() + 1);
            Ok(CommandOutcome::Done(PayloadValue::Num(f64::from(
                self.0.get(),
            ))))
        }
    }

    fn destructive_spec(id: CommandId, name: &str) -> CommandSpec {
        CommandSpec {
            id,
            name: String::from(name),
            title: String::from(name),
            description: String::from("destructive test command"),
            input_schema: None,
            category: None,
            shortcut: None,
            risk_tier: RiskTier::Destructive,
            enabled: None,
            disabled_reason: None,
            supports_undo: false,
        }
    }

    fn agent_ctx(approval: Option<HitlApprovalProof>) -> CommandContext {
        CommandContext {
            source: InputSource::Agent,
            approval,
            payload: PayloadValue::Null,
            target_node: None,
        }
    }

    struct SceneDirectTarget {
        window: WindowId,
        size: Size<f32>,
        presented: Rc<Cell<usize>>,
    }

    impl PresentTarget for SceneDirectTarget {
        fn size(&self, window: WindowId) -> Option<Size<f32>> {
            (window == self.window).then_some(self.size)
        }

        fn supports_scene_direct(&self) -> bool {
            true
        }

        fn present_frame(
            &mut self,
            window: WindowId,
            frame: PresentFrame,
        ) -> Result<PresentOutcome, FormaError> {
            if window != self.window {
                return Err(FormaError::InvalidOperation {
                    reason: "window mismatch".to_owned(),
                });
            }
            match frame {
                PresentFrame::SceneDirect { .. } => {
                    self.presented.set(self.presented.get() + 1);
                    Ok(PresentOutcome::PresentedFull)
                }
                PresentFrame::CpuPixels { .. } => Err(FormaError::CapabilityDenied {
                    extension: "present".to_owned(),
                    reason: "expected SceneDirect".to_owned(),
                }),
            }
        }
    }

    struct TestComputeHook {
        bridge: ComputeBridge<u32>,
        values: Rc<RefCell<Vec<u32>>>,
    }

    impl ComputeDrainHook for TestComputeHook {
        fn drain(&mut self, budget_ns: u64) -> CommitReport {
            let values = Rc::clone(&self.values);
            self.bridge.drain_budgeted(budget_ns, |ev| {
                if let ComputeEvent::Completed { value, .. } = ev {
                    values.borrow_mut().push(value);
                }
            })
        }
    }

    struct FilledReadbackBackend {
        width: u32,
        height: u32,
    }

    impl RenderBackend for FilledReadbackBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::VelloCpuHeadless
        }

        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities {
                supports_readback: true,
                max_layers: 1,
            }
        }

        fn submit_frame(&mut self, _frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
            Ok(FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            })
        }

        fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            Ok(PixelBuffer {
                width: self.width,
                height: self.height,
                rgba: vec![255; (self.width * self.height * 4) as usize],
            })
        }

        fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
            None
        }
    }

    #[test]
    fn unified_host_loop_enforces_single_use_hitl_ledger_redeem() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default());
        let graph = ReactiveGraph::new();
        let rctx = graph.context();
        let runs = Rc::new(Cell::new(0u32));
        let id = CommandId::from_name("workspace.delete");
        host.commands_mut()
            .register(
                destructive_spec(id, "workspace.delete"),
                CountingHandler(runs.clone()),
            )
            .unwrap();
        // 1. Missing proof rejected, handler never runs.
        let err = host
            .invoke_command(&id, &rctx, agent_ctx(None))
            .unwrap_err();
        assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(runs.get(), 0);
        // 2. Wrong-tool proof rejected without burning the other tool's valid proof.
        let req_other = host
            .hitl_ledger_mut()
            .request_approval("other.tool")
            .unwrap();
        let other_proof = host
            .hitl_ledger_mut()
            .confirm(req_other, InputSource::Human)
            .unwrap();
        assert!(matches!(
            host.invoke_command(&id, &rctx, agent_ctx(Some(other_proof.clone()))),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        assert!(host.hitl_ledger_mut().is_outstanding(other_proof.serial()));
        assert_eq!(runs.get(), 0);
        // 3. Valid proof succeeds exactly once; replay MUST fail without re-executing handler!
        let req = host
            .hitl_ledger_mut()
            .request_approval("workspace.delete")
            .unwrap();
        let proof = host
            .hitl_ledger_mut()
            .confirm(req, InputSource::Human)
            .unwrap();
        assert!(
            host.invoke_command(&id, &rctx, agent_ctx(Some(proof.clone())))
                .is_ok()
        );
        assert_eq!(runs.get(), 1);
        let replay = host
            .invoke_command(&id, &rctx, agent_ctx(Some(proof)))
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(
            runs.get(),
            1,
            "replayed proof must never execute destructive handler"
        );
    }

    #[test]
    fn unified_host_loop_runs_reactor_and_drains_compute_in_p0() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default());
        let win = host
            .open_window(&WindowSpec::new("main", 320, 200))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let graph = ReactiveGraph::new();
        let presented = Rc::new(Cell::new(0usize));
        host.attach_window(
            win,
            engine,
            root,
            graph,
            Box::new(SceneDirectTarget {
                window: win,
                size: Size {
                    width: 320.0,
                    height: 200.0,
                },
                presented: Rc::clone(&presented),
            }),
        )
        .unwrap();

        let done_pair = Arc::new((Mutex::new(0usize), Condvar::new()));
        let mut bridge = ComputeBridge::<u32>::new(None);
        let pool = host.compute_pool();
        for idx in 1..=3u32 {
            let pair = Arc::clone(&done_pair);
            bridge
                .submit_on(&pool, TaskPriority::Normal, move |_, _| {
                    let (lock, cv) = &*pair;
                    let mut guard = lock.lock().unwrap();
                    *guard += 1;
                    cv.notify_all();
                    idx * 10
                })
                .unwrap();
        }
        // Synchronize deterministically on pool completion without thread::sleep.
        let (lock, cv) = &*done_pair;
        let mut finished = lock.lock().unwrap();
        while *finished < 3 {
            let (guard, timeout) = cv
                .wait_timeout(finished, std::time::Duration::from_secs(5))
                .unwrap();
            finished = guard;
            assert!(!timeout.timed_out(), "compute jobs did not finish in time");
        }
        drop(finished);

        let values = Rc::new(RefCell::new(Vec::new()));
        let handle = host.register_compute_bridge(Box::new(TestComputeHook {
            bridge,
            values: Rc::clone(&values),
        }));

        let report = host.step_once().unwrap();
        assert_eq!(report.compute_committed, 3);
        assert_eq!(report.compute_dropped_stale, 0);
        assert!(report.frames_ticked >= 1);
        assert!(!report.exited);
        assert_eq!(presented.get(), 1);
        assert_eq!(values.borrow().len(), 3);
        assert!(host.unregister_compute_bridge(handle));
        assert!(!host.unregister_compute_bridge(handle));
    }

    #[test]
    fn unified_host_loop_cpu_fallback_uses_capture_rgba() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default());
        let win = host.open_window(&WindowSpec::new("cpu", 64, 48)).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 64.0,
            height: 48.0,
        });
        engine.set_backend(Box::new(FilledReadbackBackend {
            width: 64,
            height: 48,
        }));
        let root = engine.create_node();
        let graph = ReactiveGraph::new();
        let target = MemoryTarget::new(64, 48).with_window(win);
        host.attach_window(win, engine, root, graph, Box::new(target))
            .unwrap();

        let report = host.advance_clock_ns(16_000_000).unwrap();
        assert_eq!(report.frames_ticked, 1);
        assert!(!report.exited);
    }

    #[test]
    fn scoped_responder_respects_modal_trap_and_unmount() {
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 200.0,
        });
        let root = engine.create_node();
        let modal = engine.create_node();
        let modal_child = engine.create_node();
        engine.insert_child(root, modal, InsertPos::Append).unwrap();
        engine
            .insert_child(modal, modal_child, InsertPos::Append)
            .unwrap();
        engine.register_ax(root, Role::Dialog, "root").unwrap();
        engine
            .register_ax(modal_child, Role::Button, "confirm")
            .unwrap();
        engine.set_focus(Some(root)).unwrap();

        let cmd = CommandId::from_name("app.save");
        let cmd_root_only = CommandId::from_name("app.root_only");
        engine.bind_command_handler(root, cmd).unwrap();
        engine.bind_command_handler(modal, cmd).unwrap();
        engine.bind_command_handler(root, cmd_root_only).unwrap();

        engine
            .push_overlay(OverlayEntry {
                node: modal,
                kind: OverlayKind::Modal,
                anchor: None,
                dismiss_on_outside: false,
                modal_scrim: true,
            })
            .unwrap();
        engine.set_focus(Some(modal_child)).unwrap();

        // (a) Command bound on both root and modal resolves to modal.
        assert_eq!(engine.resolve_command_responder(cmd), Some(modal));
        // (b) Root-only command is trapped by modal and returns None while modal is open.
        assert_eq!(engine.resolve_command_responder(cmd_root_only), None);

        // After unmounting modal, focus restores to root and root-only command resolves.
        engine.unmount_subtree(modal).unwrap();
        assert_eq!(engine.resolve_command_responder(cmd_root_only), Some(root));
    }

    #[test]
    fn unified_host_loop_multi_window_and_unattached_close_requested() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default());
        let w1 = host.open_window(&WindowSpec::new("one", 100, 80)).unwrap();
        let w2 = host.open_window(&WindowSpec::new("two", 100, 80)).unwrap();
        let unattached = host
            .open_window(&WindowSpec::new("unattached", 64, 64))
            .unwrap();

        for w in [w1, w2] {
            let mut engine = FrameEngine::new(Size {
                width: 100.0,
                height: 80.0,
            });
            engine.set_backend(Box::new(FilledReadbackBackend {
                width: 100,
                height: 80,
            }));
            let root = engine.create_node();
            let graph = ReactiveGraph::new();
            let target = MemoryTarget::new(100, 80).with_window(w);
            host.attach_window(w, engine, root, graph, Box::new(target))
                .unwrap();
        }

        // Closing an unattached window closes the surface without exiting the loop.
        host.surface
            .push_event(ShellEvent::CloseRequested { id: unattached });
        let r0 = host.step_once().unwrap();
        assert!(!r0.exited);
        assert!(!host.surface.is_open(unattached));

        // Closing window 1 keeps window 2 running with exited == false.
        host.surface
            .push_event(ShellEvent::CloseRequested { id: w1 });
        let r1 = host.step_once().unwrap();
        assert!(!r1.exited);
        assert!(!host.surface.is_open(w1));
        assert!(host.surface.is_open(w2));

        // Closing window 2 leaves no attached windows and exits the loop.
        host.surface
            .push_event(ShellEvent::CloseRequested { id: w2 });
        let r2 = host.step_once().unwrap();
        assert!(r2.exited);
        assert!(!host.surface.is_open(w2));
    }
}
