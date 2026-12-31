//! 统一事件驱动宿主循环(`UnifiedHostLoop<S, W>`,SPEC-V2-01 / ADR-024)。
//!
//! 单一确定性编排器:
//! 1. 排空 [`Surface::poll`] 进入 [`Reactor`] 的 [`crate::reactor::EventCoalescer`] 并执行
//!    [`Reactor::run_once`];
//! 2. 将指针、滚轮与按键事件翻译为每窗口 [`EngineInput`] 并推进活跃动效;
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
    AccessKitTreeUpdate, CommandId, CursorIcon, EventType, FormaError, InputSource, Key,
    KeyModifiers, MouseButton, NodeId, OsShellBridge, PointerSample, ReactiveContext,
    ReactiveGraph, Rect, ScrollDelta, ScrollPhase, VirtualClock, WindowChromeSpec,
};
use forma_layout::{Point, Size};

use crate::command::{CommandContext, CommandRegistry, PayloadValue};
use crate::compute::ComputePool;
use crate::engine::{ExtendedEngineInput, FrameEngine};
use crate::hitl::HitlLedger;
use crate::platform::{ImeEvent, Modifiers, PlatformEvent, PointerKind, WindowEvent};
use crate::present::{PresentFrame, PresentTarget};
use crate::reactor::{Reactor, ReactorConfig, ReactorTickStats, ReactorWaiter, VirtualWaiter};
use crate::surface::{ShellEvent, Surface, WindowId, WindowSpec};

/// 单调纳秒时钟抽象(`SPEC-V4-01-R4`;默认使用系统单调时钟,测试可注入确定性时钟)。
pub trait MonotonicClock {
    /// 返回当前单调时间戳(纳秒)。
    fn now_ns(&self) -> u64;
}

/// 基于 [`crate::engine::monotonic_now_ns`] 的默认单调时钟。
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemMonotonicClock;

impl MonotonicClock for SystemMonotonicClock {
    fn now_ns(&self) -> u64 {
        crate::engine::monotonic_now_ns()
    }
}

impl MonotonicClock for VirtualClock {
    fn now_ns(&self) -> u64 {
        Self::now_ns(self)
    }
}

/// [`UnifiedHostLoop`] 配置参数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostLoopConfig {
    /// 六阶段反应器配置。
    pub reactor: ReactorConfig,
    /// 可选垂直同步间隔(纳秒)。
    pub vsync_interval_ns: Option<u64>,
}

/// 单轮 [`UnifiedHostLoop::step_once`] 的执行报告。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostTickReport {
    /// 反应器本轮六阶段统计。
    pub reactor: ReactorTickStats,
    /// 本轮实际驱动 `tick_with_inputs` 的窗口数。
    pub frames_ticked: usize,
    /// 本轮帧执行阶段实测单调耗时(纳秒,不含 `PollWait` 阻塞等待)。
    pub elapsed_in_frame_ns: u64,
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
    last_ime_hit_test_key: Option<crate::engine::ImeHitTestCacheKey>,
    last_cursor: CursorIcon,
    last_pointer: Point<f32>,
}

/// 统一事件驱动宿主循环(`Surface` + `Reactor` + `ComputePool` + `CommandRegistry`)。
pub struct UnifiedHostLoop<S: Surface, W: ReactorWaiter> {
    surface: S,
    reactor: Reactor<W>,
    config: HostLoopConfig,
    clock: VirtualClock,
    monotonic_clock: Box<dyn MonotonicClock>,
    last_elapsed_in_frame_ns: u64,
    last_tick_ns: Option<u64>,
    compute_pool: Arc<ComputePool>,
    commands: CommandRegistry,
    hitl_ledger: HitlLedger,
    bridge: Option<Arc<dyn OsShellBridge>>,
    windows: BTreeMap<WindowId, HostedWindow>,
}

impl<S: Surface, W: ReactorWaiter> UnifiedHostLoop<S, W> {
    /// 构造统一宿主循环并启动有界共享 [`ComputePool`]。
    ///
    /// # Errors
    /// 线程池创建失败时返回 [`FormaError::CapabilityDenied`]。
    pub fn new(
        surface: S,
        waiter: W,
        config: HostLoopConfig,
        clock: VirtualClock,
    ) -> Result<Self, FormaError> {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
        Ok(Self {
            surface,
            reactor: Reactor::new(waiter, config.reactor),
            config,
            clock,
            monotonic_clock: Box::new(SystemMonotonicClock),
            last_elapsed_in_frame_ns: 0,
            last_tick_ns: None,
            compute_pool: Arc::new(ComputePool::new(workers, 256)?),
            commands: CommandRegistry::new(),
            hitl_ledger: HitlLedger::new(),
            bridge: None,
            windows: BTreeMap::new(),
        })
    }

    /// 注入自定义单调时钟(供确定性测试或平台原生单调源替换默认时钟)。
    #[must_use]
    pub fn with_monotonic_clock(mut self, clock: Box<dyn MonotonicClock>) -> Self {
        self.monotonic_clock = clock;
        self
    }

    /// 只读访问底层平台表面。
    #[must_use]
    pub fn surface(&self) -> &S {
        &self.surface
    }

    /// 可变访问底层平台表面(供宿主执行平台桥接与原生输入排空)。
    pub fn surface_mut(&mut self) -> &mut S {
        &mut self.surface
    }

    /// 获取宿主共享计算线程池句柄。
    #[must_use]
    pub fn compute_pool(&self) -> Arc<ComputePool> {
        Arc::clone(&self.compute_pool)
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
            bridge.sync_window_chrome(&WindowChromeSpec::with_title(spec.title.clone()));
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
        engine.on_backend_resize(clamp_u16_f32(size.width), clamp_u16_f32(size.height));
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
                last_ime_hit_test_key: None,
                last_cursor: CursorIcon::Default,
                last_pointer: Point { x: 0.0, y: 0.0 },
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
        self.step_inner(false, |host, _polled, dt_seconds| {
            host.dispatch_and_present_windows(dt_seconds)
        })
    }

    /// 以外部宿主帧回调执行一轮反应式调度与单调帧耗时测量(帧执行前不阻塞等待,仅在帧末按剩余周期节流)。
    ///
    /// # Errors
    /// `run_frame` 回调返回的错误原样透传。
    pub fn step_with_host_frame(
        &mut self,
        run_frame: impl FnOnce(&mut S, &[ShellEvent]) -> Result<(usize, bool), FormaError>,
    ) -> Result<HostTickReport, FormaError> {
        self.step_inner(true, |host, polled, _dt_seconds| {
            run_frame(&mut host.surface, polled)
        })
    }

    fn step_inner(
        &mut self,
        pace_after_frame: bool,
        run: impl FnOnce(&mut Self, &[ShellEvent], f32) -> Result<(usize, bool), FormaError>,
    ) -> Result<HostTickReport, FormaError> {
        let polled = self.surface.poll();
        for event in &polled {
            if let Some((wid, platform_event)) = shell_event_to_platform(&self.surface, event) {
                self.reactor.coalescer_mut().push(wid, platform_event);
            }
        }

        let now_ns = self.clock.now_ns();
        let dt_seconds = self.last_tick_ns.map_or(0.0, |prev| {
            now_ns.saturating_sub(prev) as f32 / 1_000_000_000.0
        });
        self.last_tick_ns = Some(now_ns);
        let vsync_deadline_ns = if pace_after_frame {
            Some(now_ns)
        } else {
            self.config
                .vsync_interval_ns
                .map(|interval| now_ns.saturating_add(interval))
        };
        let reactor_stats =
            self.reactor
                .run_once(now_ns, self.last_elapsed_in_frame_ns, vsync_deadline_ns);

        // Capture active frame start after Phase 4 PollWait so idle sleep never consumes frame budget.
        let frame_start_ns = self.monotonic_clock.now_ns();
        let (frames_ticked, exited) = run(self, &polled, dt_seconds)?;
        let frame_end_ns = self.monotonic_clock.now_ns();
        let elapsed_in_frame_ns = frame_end_ns.saturating_sub(frame_start_ns);
        self.last_elapsed_in_frame_ns = elapsed_in_frame_ns;

        if pace_after_frame
            && !exited
            && let Some(interval) = self.config.vsync_interval_ns
        {
            let remaining_ns = interval.saturating_sub(elapsed_in_frame_ns);
            if remaining_ns > 0 {
                let _ = self.reactor.waiter().wait_for(Some(remaining_ns));
            }
        }

        Ok(HostTickReport {
            reactor: reactor_stats,
            frames_ticked,
            elapsed_in_frame_ns,
            exited,
        })
    }

    fn dispatch_and_present_windows(
        &mut self,
        dt_seconds: f32,
    ) -> Result<(usize, bool), FormaError> {
        let mut closing: Vec<WindowId> = Vec::new();
        let mut pending_extended: BTreeMap<WindowId, Vec<ExtendedEngineInput>> = BTreeMap::new();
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
                        win.engine.on_backend_resize(
                            u16::try_from(physical.0).unwrap_or(u16::MAX),
                            u16::try_from(physical.1).unwrap_or(u16::MAX),
                        );
                        win.scale_factor = *scale;
                        if scale.is_finite() && *scale > 0.0 {
                            let _ = win.engine.set_scale_factor(*scale);
                        }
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
                    key,
                    text,
                    modifiers,
                    pressed,
                } => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        let km: KeyModifiers = forma_kernel::Modifiers::from(*modifiers).into();
                        let is_shortcut = (km.contains(KeyModifiers::CTRL)
                            || km.contains(KeyModifiers::META))
                            && !km.contains(KeyModifiers::ALT);
                        if is_shortcut && let Some(text) = text {
                            pending_extended.entry(*wid).or_default().push(
                                ExtendedEngineInput::Key {
                                    key: *key,
                                    key_name: Some(text.clone()),
                                    modifiers: km,
                                    pressed: *pressed,
                                    source: InputSource::Human,
                                },
                            );
                            win.dirty = true;
                        } else {
                            // Skip text insertion for Space/Enter so apply_key_action does not double-trigger alongside insert_text.
                            if *pressed
                                && !matches!(key, Some(Key::Space | Key::Enter))
                                && let Some(text) = text
                            {
                                let _ = win.engine.insert_text_to_focus(text);
                                win.dirty = true;
                            }
                            if let Some(key) = key {
                                pending_extended.entry(*wid).or_default().push(
                                    ExtendedEngineInput::Key {
                                        key: Some(*key),
                                        key_name: None,
                                        modifiers: km,
                                        pressed: *pressed,
                                        source: InputSource::Human,
                                    },
                                );
                                win.dirty = true;
                            }
                        }
                    }
                }
                PlatformEvent::Pointer {
                    id: pointer_id,
                    kind,
                    button,
                    x,
                    y,
                    ..
                } => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        let at = Point { x: *x, y: *y };
                        win.last_pointer = at;
                        // Ignore out-of-range u64 IDs instead of colliding with pointer 0.
                        let Ok(pid) = u32::try_from(*pointer_id) else {
                            continue;
                        };
                        let event_type = match kind {
                            PointerKind::Down => Some(EventType::PointerDown),
                            PointerKind::Up => Some(EventType::PointerUp),
                            PointerKind::Move => Some(EventType::PointerMove),
                            // Enqueue CancelPointer in arrival order so same-tick [Down, Cancel] cannot reorder.
                            PointerKind::Cancel => {
                                pending_extended
                                    .entry(*wid)
                                    .or_default()
                                    .push(ExtendedEngineInput::CancelPointer { pointer_id: pid });
                                win.dirty = true;
                                None
                            }
                        };
                        if let Some(event_type) = event_type {
                            let mapped_btn = match button {
                                1 => MouseButton::Middle,
                                2 => MouseButton::Secondary,
                                3 => MouseButton::Back,
                                4 => MouseButton::Forward,
                                _ => MouseButton::Primary,
                            };
                            let sample = PointerSample {
                                pointer_id: pid,
                                kind: forma_kernel::PointerKind::Mouse,
                                button: if matches!(
                                    event_type,
                                    EventType::PointerDown | EventType::PointerUp
                                ) {
                                    Some(mapped_btn)
                                } else {
                                    None
                                },
                                buttons_mask: if event_type == EventType::PointerDown {
                                    1u16 << u16::from((*button).min(15))
                                } else {
                                    0
                                },
                                x: *x,
                                y: *y,
                                pressure: if event_type == EventType::PointerDown {
                                    1.0
                                } else {
                                    0.0
                                },
                                tilt_x: 0.0,
                                tilt_y: 0.0,
                                twist: 0.0,
                            };
                            pending_extended.entry(*wid).or_default().push(
                                ExtendedEngineInput::PointerEvent {
                                    event_type,
                                    sample,
                                    modifiers: forma_kernel::Modifiers::NONE,
                                    source: InputSource::Human,
                                },
                            );
                            win.dirty = true;
                        }
                    }
                }
                PlatformEvent::Wheel { dx, dy } => {
                    if let Some(win) = self.windows.get_mut(wid) {
                        pending_extended.entry(*wid).or_default().push(
                            ExtendedEngineInput::Scroll {
                                at: win.last_pointer,
                                delta: ScrollDelta {
                                    dx: *dx,
                                    dy: *dy,
                                    phase: ScrollPhase::Update,
                                },
                                modifiers: forma_kernel::Modifiers::NONE,
                                source: InputSource::Human,
                            },
                        );
                        win.dirty = true;
                    }
                }
                PlatformEvent::Window(
                    WindowEvent::Focused(_) | WindowEvent::Suspended | WindowEvent::Resumed,
                ) => {}
            }
        }

        for &wid in &closing {
            self.reactor.defer_close(wid.0);
        }

        let mut frames_ticked = 0usize;
        for (&id, win) in &mut self.windows {
            if win.engine.motion_active()
                && dt_seconds > 0.0
                && win.engine.step_motion(dt_seconds) > 0
            {
                win.dirty = true;
            }
            if !win.dirty {
                sync_cursor(
                    self.bridge.as_ref(),
                    &mut self.surface,
                    id,
                    &mut win.last_cursor,
                    &win.engine,
                );
                sync_clipboard_write(self.bridge.as_mut(), &mut win.engine);
                continue;
            }
            let extended = pending_extended.remove(&id).unwrap_or_default();
            if extended.iter().any(is_paste_shortcut)
                && let Some(bridge_ref) = self.bridge.as_ref()
                && let Some(payload) = bridge_ref.read_clipboard_payload()
            {
                win.engine.set_text_clipboard(payload);
            }
            let tick =
                win.engine
                    .tick_with_extended_inputs(&win.graph, win.root, &[], &extended)?;
            win.dirty = false;
            frames_ticked = frames_ticked.saturating_add(1);

            let damage = tick.damage;
            if win.target.supports_scene_direct()
                && let Some(scene) = win.engine.last_recorded_scene()
            {
                win.engine.sync_fonts_to_target(win.target.as_mut())?;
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

            sync_clipboard_write(self.bridge.as_mut(), &mut win.engine);
            sync_cursor(
                self.bridge.as_ref(),
                &mut self.surface,
                id,
                &mut win.last_cursor,
                &win.engine,
            );
            push_ime_caret_rect(self.bridge.as_ref(), &mut win.last_ime, &win.engine);
            push_ime_hit_test(
                &mut self.surface,
                id,
                &mut win.last_ime_hit_test_key,
                &mut win.engine,
            );
            push_accesskit_update(self.bridge.as_ref(), &mut win.engine);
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

        Ok((frames_ticked, exited))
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
    ///
    /// # Errors
    /// 线程池创建失败时返回 [`FormaError::CapabilityDenied`]。
    pub fn headless(surface: S, start_ns: u64, config: HostLoopConfig) -> Result<Self, FormaError> {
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
            let scale = if scale_factor.is_finite() && *scale_factor > 0.0 {
                *scale_factor
            } else {
                1.0
            };
            Some((
                *id,
                PlatformEvent::Window(WindowEvent::Resized {
                    logical: size,
                    physical: (
                        scaled_physical_dim(size.width, scale),
                        scaled_physical_dim(size.height, scale),
                    ),
                    scale,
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

fn clamp_u16_f32(value: f32) -> u16 {
    if !value.is_finite() || value <= 0.0 {
        0
    } else {
        value.round().clamp(0.0, f32::from(u16::MAX)) as u16
    }
}

fn scaled_physical_dim(logical: f32, scale: f32) -> u32 {
    let scaled = logical * scale;
    if !scaled.is_finite() || scaled <= 0.0 {
        0
    } else {
        scaled.round().clamp(0.0, u32::MAX as f32) as u32
    }
}

fn is_paste_shortcut(input: &ExtendedEngineInput) -> bool {
    matches!(
        input,
        ExtendedEngineInput::Key {
            key_name: Some(name),
            modifiers,
            pressed: true,
            source: InputSource::Human,
            ..
        } if name.eq_ignore_ascii_case("v")
            && (modifiers.contains(KeyModifiers::CTRL) || modifiers.contains(KeyModifiers::META))
            && !modifiers.contains(KeyModifiers::ALT)
            && !modifiers.contains(KeyModifiers::SHIFT)
    )
}

fn sync_clipboard_write(bridge: Option<&mut Arc<dyn OsShellBridge>>, engine: &mut FrameEngine) {
    let Some(bridge_arc) = bridge else {
        return;
    };
    let Some(bridge_mut) = Arc::get_mut(bridge_arc) else {
        return;
    };
    let Some(payload) = engine.drain_pending_clipboard_write() else {
        return;
    };
    // Gracefully fall back on CapabilityDenied or transient OS clipboard failures.
    let _ = bridge_mut.write_clipboard_payload(&payload);
}

fn sync_cursor(
    bridge: Option<&Arc<dyn OsShellBridge>>,
    surface: &mut impl Surface,
    id: WindowId,
    last_cursor: &mut CursorIcon,
    engine: &FrameEngine,
) {
    let next = engine.active_cursor();
    if next == *last_cursor {
        return;
    }
    let surf_res = surface.set_cursor(id, next);
    if let Some(bridge) = bridge {
        let _ = bridge.set_cursor(next);
    }
    // Advance on success or permanent CapabilityDenied; retry on transient errors.
    if matches!(surf_res, Ok(()) | Err(FormaError::CapabilityDenied { .. })) {
        *last_cursor = next;
    }
}

fn push_ime_hit_test(
    surface: &mut impl Surface,
    id: WindowId,
    last_key: &mut Option<crate::engine::ImeHitTestCacheKey>,
    engine: &mut FrameEngine,
) {
    let next_key = engine.ime_hit_test_cache_key();
    if next_key == *last_key {
        return;
    }
    let snapshot = if next_key.is_some() {
        engine.focused_ime_hit_test_snapshot()
    } else {
        None
    };
    surface.update_ime_hit_test(id, snapshot);
    *last_key = next_key;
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
    if let Some(serialized) = engine.take_encoded_ax_update() {
        bridge.push_accesskit_update(&AccessKitTreeUpdate { serialized });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::Cell;
    use std::rc::Rc;

    use forma_kernel::{
        BackendKind, EventPhase, FrameStats, InsertPos, LuminanceStats, PixelBuffer,
        RecordedSceneFrame, RenderBackend, RenderCapabilities, RiskTier, Role,
    };

    use super::*;
    use crate::command::{CommandHandler, CommandOutcome, CommandSpec};
    use crate::engine::{OverlayEntry, OverlayKind};
    use crate::headless::HeadlessShell;
    use crate::hitl::HitlApprovalProof;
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
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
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
        let other_serial = other_proof.serial();
        assert!(matches!(
            host.invoke_command(&id, &rctx, agent_ctx(Some(other_proof))),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        assert!(host.hitl_ledger_mut().is_outstanding(other_serial));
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
        let proof_ledger = proof.ledger_id();
        let proof_serial = proof.serial();
        assert!(
            host.invoke_command(&id, &rctx, agent_ctx(Some(proof)))
                .is_ok()
        );
        assert_eq!(runs.get(), 1);
        let replayed =
            HitlApprovalProof::new(proof_ledger, proof_serial, String::from("workspace.delete"));
        let replay = host
            .invoke_command(&id, &rctx, agent_ctx(Some(replayed)))
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(
            runs.get(),
            1,
            "replayed proof must never execute destructive handler"
        );
    }

    #[test]
    fn unified_host_loop_runs_reactor_and_presents_scene_direct() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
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

        let report = host.step_once().unwrap();
        assert_eq!(report.frames_ticked, 1);
        assert!(!report.exited);
        assert_eq!(presented.get(), 1);
    }

    #[test]
    fn unified_host_loop_dispatches_pointer_click_and_key_to_engine_listeners() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
        let win = host
            .open_window(&WindowSpec::new("input", 200, 120))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 120.0,
        });
        engine.set_locale("en-US");
        let root = engine.create_node();
        let button = engine.create_node();
        engine
            .insert_child(root, button, InsertPos::Append)
            .unwrap();
        for (node, w, h) in [(root, 200.0, 120.0), (button, 80.0, 40.0)] {
            engine
                .set_style(
                    node,
                    forma_layout::Style {
                        size: Size {
                            width: forma_layout::Dimension::length(w),
                            height: forma_layout::Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                )
                .unwrap();
        }
        engine.register_ax(button, Role::Button, "Submit").unwrap();
        engine.set_focus(Some(button)).unwrap();

        let clicks = Rc::new(Cell::new(0u32));
        let keys = Rc::new(Cell::new(0u32));
        let clicks_sink = Rc::clone(&clicks);
        let keys_sink = Rc::clone(&keys);
        engine
            .add_listener(button, EventType::Click, EventPhase::Target, move |_| {
                clicks_sink.set(clicks_sink.get() + 1);
            })
            .unwrap();
        engine
            .add_listener(button, EventType::KeyDown, EventPhase::Target, move |_| {
                keys_sink.set(keys_sink.get() + 1);
            })
            .unwrap();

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
                    width: 200.0,
                    height: 120.0,
                },
                presented,
            }),
        )
        .unwrap();

        // First frame computes layout so GeometryIndex contains the button rect.
        let _ = host.step_once().unwrap();
        assert_eq!(clicks.get(), 0);
        assert_eq!(keys.get(), 0);

        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Down,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Up,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: Some(Key::Escape),
                text: None,
                modifiers: Modifiers::NONE,
                pressed: true,
            },
        );

        let report = host.step_once().unwrap();
        assert_eq!(report.frames_ticked, 1);
        assert_eq!(clicks.get(), 1);
        assert_eq!(keys.get(), 1);

        // Cancel must clear capture so a subsequent PointerUp emits no spurious Click.
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Down,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        let _ = host.step_once().unwrap();
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Cancel,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        let _ = host.step_once().unwrap();
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Up,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        let _ = host.step_once().unwrap();
        assert_eq!(clicks.get(), 1);
    }

    #[test]
    fn unified_host_loop_steps_active_motion_when_clock_advances() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
        let win = host
            .open_window(&WindowSpec::new("motion", 100, 100))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 100.0,
        });
        let root = engine.create_node();
        engine.begin_enter_transition(root);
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
                    width: 100.0,
                    height: 100.0,
                },
                presented,
            }),
        )
        .unwrap();

        assert_eq!(host.step_once().unwrap().frames_ticked, 1);
        assert_eq!(host.advance_clock_ns(16_000_000).unwrap().frames_ticked, 1);
    }

    #[test]
    fn unified_host_loop_cpu_fallback_uses_capture_rgba() {
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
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
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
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

    #[test]
    fn unified_host_loop_syncs_fonts_before_scene_direct() {
        struct FontRecordingTarget {
            window: WindowId,
            size: Size<f32>,
            registered: Rc<Cell<usize>>,
            seen_at_present: Rc<Cell<usize>>,
        }

        impl PresentTarget for FontRecordingTarget {
            fn size(&self, window: WindowId) -> Option<Size<f32>> {
                (window == self.window).then_some(self.size)
            }

            fn supports_scene_direct(&self) -> bool {
                true
            }

            fn register_font_bytes(
                &mut self,
                _font_id: u64,
                _bytes: Arc<[u8]>,
            ) -> Result<(), FormaError> {
                self.registered.set(self.registered.get() + 1);
                Ok(())
            }

            fn present_frame(
                &mut self,
                window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                assert_eq!(window, self.window);
                assert!(matches!(frame, PresentFrame::SceneDirect { .. }));
                self.seen_at_present.set(self.registered.get());
                Ok(PresentOutcome::PresentedFull)
            }
        }

        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
        let win = host
            .open_window(&WindowSpec::new("fonts", 160, 60))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 160.0,
            height: 60.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Text, "Label").unwrap();
        engine.set_leaf_text(root, "Hello Forma", 14.0, 400, None);
        engine.bind_ink_color_role(root, Some(forma_kernel::ColorRole::Text));
        let graph = ReactiveGraph::new();
        let registered = Rc::new(Cell::new(0usize));
        let seen_at_present = Rc::new(Cell::new(0usize));
        host.attach_window(
            win,
            engine,
            root,
            graph,
            Box::new(FontRecordingTarget {
                window: win,
                size: Size {
                    width: 160.0,
                    height: 60.0,
                },
                registered: Rc::clone(&registered),
                seen_at_present: Rc::clone(&seen_at_present),
            }),
        )
        .unwrap();

        let report = host.step_once().unwrap();
        assert_eq!(report.frames_ticked, 1);
        assert!(
            seen_at_present.get() > 0,
            "expected registered fonts to be synced before SceneDirect present_frame"
        );
    }

    struct AdvancingPresentTarget {
        window: WindowId,
        size: Size<f32>,
        clock: VirtualClock,
        advance_ns: u64,
    }

    impl PresentTarget for AdvancingPresentTarget {
        fn size(&self, window: WindowId) -> Option<Size<f32>> {
            (window == self.window).then_some(self.size)
        }

        fn supports_scene_direct(&self) -> bool {
            true
        }

        fn present_frame(
            &mut self,
            window: WindowId,
            _frame: PresentFrame,
        ) -> Result<PresentOutcome, FormaError> {
            assert_eq!(window, self.window);
            let _ = self.clock.advance_ns(self.advance_ns);
            Ok(PresentOutcome::PresentedFull)
        }
    }

    #[test]
    fn unified_host_loop_reports_measured_elapsed_frame_ns() {
        let fake_clock = VirtualClock::new(10_000);
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default())
                .unwrap()
                .with_monotonic_clock(Box::new(fake_clock.clone()));
        let win = host
            .open_window(&WindowSpec::new("timing", 120, 80))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 120.0,
            height: 80.0,
        });
        let root = engine.create_node();
        let graph = ReactiveGraph::new();
        host.attach_window(
            win,
            engine,
            root,
            graph,
            Box::new(AdvancingPresentTarget {
                window: win,
                size: Size {
                    width: 120.0,
                    height: 80.0,
                },
                clock: fake_clock,
                advance_ns: 1_500_000,
            }),
        )
        .unwrap();

        let report = host.step_once().unwrap();
        assert_eq!(report.frames_ticked, 1);
        assert_eq!(report.elapsed_in_frame_ns, 1_500_000);
    }

    #[test]
    fn unified_host_loop_feeds_measured_elapsed_ns_into_next_reactor_budget() {
        let fake_clock = VirtualClock::new(0);
        let config = HostLoopConfig {
            reactor: ReactorConfig {
                frame_budget_ns: 1_500_000,
                idle_budget_ns: 500_000,
            },
            vsync_interval_ns: None,
        };
        let mut host = UnifiedHostLoop::headless(HeadlessShell::new(), 0, config)
            .unwrap()
            .with_monotonic_clock(Box::new(fake_clock.clone()));
        let win = host
            .open_window(&WindowSpec::new("budget", 120, 80))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 120.0,
            height: 80.0,
        });
        let root = engine.create_node();
        let graph = ReactiveGraph::new();
        host.attach_window(
            win,
            engine,
            root,
            graph,
            Box::new(AdvancingPresentTarget {
                window: win,
                size: Size {
                    width: 120.0,
                    height: 80.0,
                },
                clock: fake_clock,
                advance_ns: 1_500_000,
            }),
        )
        .unwrap();

        let r1 = host.step_once().unwrap();
        assert_eq!(r1.elapsed_in_frame_ns, 1_500_000);

        let ran = Rc::new(Cell::new(false));
        let ran_sink = Rc::clone(&ran);
        host.reactor.push_microtask(move || {
            ran_sink.set(true);
        });

        // Tick 2 receives last_elapsed_in_frame_ns == 1_500_000, exhausting frame_budget_ns.
        let r2 = host.step_once().unwrap();
        assert_eq!(r2.reactor.microtasks_ran, 0);
        assert!(!ran.get());
        assert_eq!(r2.elapsed_in_frame_ns, 0);

        // Tick 3 receives 0 elapsed ns and drains the deferred microtask (no permanent starvation).
        let r3 = host.step_once().unwrap();
        assert_eq!(r3.reactor.microtasks_ran, 1);
        assert!(ran.get());
    }

    #[test]
    fn unified_host_loop_step_with_host_frame_measures_elapsed_ns() {
        let fake_clock = VirtualClock::new(500);
        let config = HostLoopConfig {
            reactor: ReactorConfig::default(),
            vsync_interval_ns: Some(8_000_000),
        };
        let mut host = UnifiedHostLoop::headless(HeadlessShell::new(), 0, config)
            .unwrap()
            .with_monotonic_clock(Box::new(fake_clock.clone()));
        let win = host
            .open_window(&WindowSpec::new("ext-frame", 120, 80))
            .unwrap();
        host.surface
            .push_event(ShellEvent::RedrawRequested { id: win });

        let mut saw_redraw = false;
        let report = host
            .step_with_host_frame(|_surface, polled| {
                saw_redraw = polled
                    .iter()
                    .any(|ev| matches!(ev, ShellEvent::RedrawRequested { id } if *id == win));
                let _ = fake_clock.advance_ns(1_500_000);
                Ok((1, true))
            })
            .unwrap();
        assert!(saw_redraw);
        assert_eq!(report.frames_ticked, 1);
        assert_eq!(report.elapsed_in_frame_ns, 1_500_000);
        assert!(report.exited);
    }

    struct CursorRecordingSurface {
        inner: HeadlessShell,
        calls: Rc<std::cell::RefCell<Vec<forma_kernel::CursorIcon>>>,
        fail_kind: Cell<u8>, // 0 = Ok, 1 = CapabilityDenied, 2 = InvalidOperation
    }

    impl Surface for CursorRecordingSurface {
        fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
            self.inner.open(spec)
        }
        fn poll(&mut self) -> Vec<ShellEvent> {
            self.inner.poll()
        }
        fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
            self.inner.close(id)
        }
        fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
            self.inner.set_title(id, title)
        }
        fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
            self.inner.request_redraw(id)
        }
        fn size(&self, id: WindowId) -> Option<Size<f32>> {
            self.inner.size(id)
        }
        fn scale_factor(&self, id: WindowId) -> Option<f32> {
            self.inner.scale_factor(id)
        }
        fn is_open(&self, id: WindowId) -> bool {
            self.inner.is_open(id)
        }
        fn set_cursor(
            &mut self,
            _id: WindowId,
            cursor: forma_kernel::CursorIcon,
        ) -> Result<(), FormaError> {
            self.calls.borrow_mut().push(cursor);
            match self.fail_kind.get() {
                1 => Err(crate::platform::capability_denied("cursor", "unsupported")),
                2 => Err(FormaError::InvalidOperation {
                    reason: "transient".to_owned(),
                }),
                _ => Ok(()),
            }
        }
    }

    struct CursorRecordingBridge(Arc<std::sync::Mutex<Vec<forma_kernel::CursorIcon>>>);

    impl OsShellBridge for CursorRecordingBridge {
        fn sync_window_chrome(&self, _spec: &WindowChromeSpec) {}
        fn attach_compositor_backdrop(
            &self,
            _region: Rect,
            _radius: f32,
            _material: forma_kernel::NativeBackdrop,
        ) -> bool {
            false
        }
        fn sync_global_menu_bar(&self, _commands: &forma_kernel::CommandTree) {}
        fn open_native_file_picker(
            &self,
            _req: forma_kernel::FilePickerRequest,
        ) -> forma_kernel::PickerFuture {
            forma_kernel::PickerFuture { request_id: 0 }
        }
        fn update_ime_caret_rect(&self, _rect: Rect) {}
        fn push_accesskit_update(&self, _update: &AccessKitTreeUpdate) {}
        fn subscribe_environment_signals(&self, _sink: forma_kernel::EnvSignalSink) {}
        fn set_cursor(&self, cursor: forma_kernel::CursorIcon) -> Result<(), FormaError> {
            self.0.lock().unwrap().push(cursor);
            Ok(())
        }
    }

    #[test]
    fn host_loop_syncs_engine_cursor_to_surface_and_bridge_with_dedup() {
        use forma_kernel::CursorIcon;
        use forma_layout::Dimension;

        let surf_calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let bridge_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let surface = CursorRecordingSurface {
            inner: HeadlessShell::new(),
            calls: Rc::clone(&surf_calls),
            fail_kind: Cell::new(0),
        };
        let mut host = UnifiedHostLoop::headless(surface, 0, HostLoopConfig::default()).unwrap();
        host.set_bridge(Arc::new(CursorRecordingBridge(Arc::clone(&bridge_calls))));

        let win = host.open_window(&WindowSpec::new("cur", 200, 120)).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 120.0,
        });
        engine.set_locale("en-US");
        let root = engine.create_node();
        let link = engine.create_node();
        engine.insert_child(root, link, InsertPos::Append).unwrap();
        engine.register_ax(root, Role::Generic, "root").unwrap();
        engine.register_ax(link, Role::Link, "link").unwrap();
        engine
            .set_style(
                root,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(200.0),
                        height: Dimension::length(120.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine
            .set_style(
                link,
                forma_layout::Style {
                    size: Size {
                        width: Dimension::length(80.0),
                        height: Dimension::length(40.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine.set_cursor(link, Some(CursorIcon::Pointer));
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
                    width: 200.0,
                    height: 120.0,
                },
                presented,
            }),
        )
        .unwrap();

        host.step_once().unwrap();
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Move,
                button: 0,
                x: 10.0,
                y: 10.0,
                scale: 1.0,
            },
        );
        host.step_once().unwrap();
        host.step_once().unwrap();
        assert_eq!(*surf_calls.borrow(), vec![CursorIcon::Pointer]);
        assert_eq!(*bridge_calls.lock().unwrap(), vec![CursorIcon::Pointer]);

        // Changing cursor directly on engine must sync even when !win.dirty.
        host.windows
            .get_mut(&win)
            .unwrap()
            .engine
            .set_cursor(link, Some(CursorIcon::Text));
        host.step_once().unwrap();
        assert_eq!(
            *surf_calls.borrow(),
            vec![CursorIcon::Pointer, CursorIcon::Text]
        );

        // Transient error must NOT advance last_cursor, so the next step retries.
        host.surface.fail_kind.set(2);
        host.windows
            .get_mut(&win)
            .unwrap()
            .engine
            .set_cursor(link, Some(CursorIcon::Grab));
        host.step_once().unwrap();
        host.surface.fail_kind.set(0);
        host.step_once().unwrap();
        assert_eq!(
            *surf_calls.borrow(),
            vec![
                CursorIcon::Pointer,
                CursorIcon::Text,
                CursorIcon::Grab,
                CursorIcon::Grab
            ]
        );

        // CapabilityDenied advances last_cursor and stops per-frame retries.
        host.surface.fail_kind.set(1);
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Move,
                button: 0,
                x: 190.0,
                y: 110.0,
                scale: 1.0,
            },
        );
        host.step_once().unwrap();
        host.step_once().unwrap();
        assert_eq!(
            *surf_calls.borrow(),
            vec![
                CursorIcon::Pointer,
                CursorIcon::Text,
                CursorIcon::Grab,
                CursorIcon::Grab,
                CursorIcon::Default
            ]
        );
    }

    #[test]
    fn host_loop_preserves_same_tick_down_cancel_order() {
        use forma_layout::Dimension;

        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
        let win = host
            .open_window(&WindowSpec::new("cancel-order", 200, 120))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 200.0,
            height: 120.0,
        });
        let root = engine.create_node();
        let btn = engine.create_node();
        engine.insert_child(root, btn, InsertPos::Append).unwrap();
        for (node, w, h) in [(root, 200.0, 120.0), (btn, 80.0, 40.0)] {
            engine
                .set_style(
                    node,
                    forma_layout::Style {
                        size: Size {
                            width: Dimension::length(w),
                            height: Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                )
                .unwrap();
        }
        engine.register_ax(btn, Role::Button, "Submit").unwrap();
        let clicks = Rc::new(Cell::new(0u32));
        let clicks_cb = Rc::clone(&clicks);
        engine
            .add_listener(btn, EventType::Click, EventPhase::Target, move |_| {
                clicks_cb.set(clicks_cb.get() + 1);
            })
            .unwrap();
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
                    width: 200.0,
                    height: 120.0,
                },
                presented,
            }),
        )
        .unwrap();
        host.step_once().unwrap();

        // Down and Cancel in the SAME tick must execute in arrival order so pointer 1 is not left captured.
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Down,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Cancel,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        host.step_once().unwrap();
        assert!(
            !host.windows.get_mut(&win).unwrap().engine.cancel_pointer(1),
            "same-tick Cancel after Down must release capture for pointer 1"
        );

        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Up,
                button: 0,
                x: 20.0,
                y: 20.0,
                scale: 1.0,
            },
        );
        host.step_once().unwrap();
        assert_eq!(clicks.get(), 0, "canceled pointer must not emit Click");
    }

    struct ClipboardRecordingBridge {
        stored: Arc<std::sync::Mutex<Option<forma_kernel::ClipboardPayload>>>,
        reads: Arc<std::sync::atomic::AtomicUsize>,
        writes: Arc<std::sync::Mutex<Vec<forma_kernel::ClipboardPayload>>>,
        fail_write: bool,
    }

    impl OsShellBridge for ClipboardRecordingBridge {
        fn sync_window_chrome(&self, _spec: &WindowChromeSpec) {}
        fn attach_compositor_backdrop(
            &self,
            _region: Rect,
            _radius: f32,
            _material: forma_kernel::NativeBackdrop,
        ) -> bool {
            false
        }
        fn sync_global_menu_bar(&self, _commands: &forma_kernel::CommandTree) {}
        fn open_native_file_picker(
            &self,
            _req: forma_kernel::FilePickerRequest,
        ) -> forma_kernel::PickerFuture {
            forma_kernel::PickerFuture { request_id: 0 }
        }
        fn update_ime_caret_rect(&self, _rect: Rect) {}
        fn push_accesskit_update(&self, _update: &AccessKitTreeUpdate) {}
        fn subscribe_environment_signals(&self, _sink: forma_kernel::EnvSignalSink) {}
        fn read_clipboard_payload(&self) -> Option<forma_kernel::ClipboardPayload> {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.stored.lock().unwrap().clone()
        }
        fn write_clipboard_payload(
            &mut self,
            payload: &forma_kernel::ClipboardPayload,
        ) -> Result<(), FormaError> {
            if self.fail_write {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("clipboard"),
                    reason: String::from("denied in test"),
                });
            }
            self.writes.lock().unwrap().push(payload.clone());
            *self.stored.lock().unwrap() = Some(payload.clone());
            Ok(())
        }
    }

    #[test]
    fn host_loop_syncs_os_clipboard_payload_roundtrip_and_handles_denied_write() {
        use forma_layout::Dimension;
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let stored = Arc::new(Mutex::new(None));
        let reads = Arc::new(AtomicUsize::new(0));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let mut host =
            UnifiedHostLoop::headless(HeadlessShell::new(), 0, HostLoopConfig::default()).unwrap();
        host.set_bridge(Arc::new(ClipboardRecordingBridge {
            stored: Arc::clone(&stored),
            reads: Arc::clone(&reads),
            writes: Arc::clone(&writes),
            fail_write: false,
        }));
        let win = host
            .open_window(&WindowSpec::new("clip-sync", 240, 120))
            .unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 240.0,
            height: 120.0,
        });
        let root = engine.create_node();
        let input = engine.create_node();
        engine.insert_child(root, input, InsertPos::Append).unwrap();
        for (node, w, h) in [(root, 240.0, 120.0), (input, 200.0, 60.0)] {
            engine
                .set_style(
                    node,
                    forma_layout::Style {
                        size: Size {
                            width: Dimension::length(w),
                            height: Dimension::length(h),
                        },
                        ..forma_layout::Style::default()
                    },
                )
                .unwrap();
        }
        engine
            .register_ax(input, Role::TextInput, "Editor")
            .unwrap();
        engine.set_leaf_rich_text(
            input,
            "Hello <world>",
            14.0,
            400,
            None,
            vec![forma_layout::LeafSpan::plain(0, 5, 700, 14.0)],
        );
        engine.set_focus(Some(input)).unwrap();
        host.attach_window(
            win,
            engine,
            root,
            ReactiveGraph::new(),
            Box::new(SceneDirectTarget {
                window: win,
                size: Size {
                    width: 240.0,
                    height: 120.0,
                },
                presented: Rc::new(Cell::new(0)),
            }),
        )
        .unwrap();
        host.step_once().unwrap();

        let ctrl = Modifiers::CTRL;
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: None,
                text: Some(String::from("a")),
                modifiers: ctrl,
                pressed: true,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: None,
                text: Some(String::from("c")),
                modifiers: ctrl,
                pressed: true,
            },
        );
        host.step_once().unwrap();
        {
            let recorded = writes.lock().unwrap();
            assert_eq!(recorded.len(), 1, "Ctrl+C must drain into OS clipboard");
            assert_eq!(recorded[0].plain_text.as_deref(), Some("Hello <world>"));
            assert!(
                recorded[0]
                    .html
                    .as_deref()
                    .is_some_and(|h| h.contains("&lt;world&gt;"))
            );
        }

        // External OS clipboard update is read before Ctrl+V paste.
        *stored.lock().unwrap() = Some(forma_kernel::ClipboardPayload::from_plain_text(
            "OS-CLIPBOARD",
        ));
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: Some(Key::End),
                text: None,
                modifiers: Modifiers::NONE,
                pressed: true,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: None,
                text: Some(String::from("v")),
                modifiers: ctrl,
                pressed: true,
            },
        );
        host.step_once().unwrap();
        assert!(reads.load(Ordering::Relaxed) >= 1);
        assert_eq!(
            host.windows
                .get(&win)
                .unwrap()
                .engine
                .leaf_text(input)
                .map(|l| l.content.as_str()),
            Some("Hello <world>OS-CLIPBOARD")
        );

        // CapabilityDenied on write fails gracefully without aborting step_once.
        host.set_bridge(Arc::new(ClipboardRecordingBridge {
            stored: Arc::clone(&stored),
            reads: Arc::clone(&reads),
            writes: Arc::clone(&writes),
            fail_write: true,
        }));
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: None,
                text: Some(String::from("a")),
                modifiers: ctrl,
                pressed: true,
            },
        );
        host.reactor.coalescer_mut().push(
            win,
            PlatformEvent::Key {
                key: None,
                text: Some(String::from("c")),
                modifiers: ctrl,
                pressed: true,
            },
        );
        assert!(host.step_once().is_ok());
        assert_eq!(writes.lock().unwrap().len(), 1);
    }
}
