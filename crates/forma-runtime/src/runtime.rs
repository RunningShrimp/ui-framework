//! 事件泵运行时(壳层 M2):把 [`Surface`] 的事件流驱动成每窗口的帧循环。
//!
//! 设计:`docs/design/PHASE-5-SHELL-M2-DETAILED-DESIGN.md`。
//! 规范锚点:core-engine §4.1(P0 输入 → P6 提交,宿主驱动)、总纲 L85/L213-216。
//!
//! 职责边界:本模块只做「事件 → 引擎」的确定性编排(排空、映射、重绘触发、
//! 关闭回收),不含平台 SDK、不含线程与真实时钟;平台后端实现 [`Surface`]
//! 后即可替换 `HeadlessShell` 获得真实窗口行为。

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{FrameEngine, TickReport};
use forma_kernel::{
    CommandTree, EnvSignalSink, FormaError, NativeBackdrop, NodeId, OsShellBridge, ReactiveGraph,
    Rect, WindowChromeSpec,
};

use crate::present::{
    PresentDecision, PresentFrame, PresentPlanner, PresentReport, PresentStats, PresentTarget,
    SCRIM_TARGET_LUMINANCE, ScrimDecision, apply_scrim_overlay, decide_scrim,
};
use crate::surface::{ShellEvent, Surface, WindowId, WindowSpec, apply_event};

/// 单次 `pump` 的编排结果(供宿主统计与退出判断)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PumpReport {
    /// 本次排空的事件数(含未附着窗口的事件)。
    pub events: usize,
    /// 因 `RedrawRequested` 实际驱动 tick 的窗口帧数。
    pub redraws: usize,
    /// 本帧被关闭并回收的窗口(按处理顺序)。
    pub closed: Vec<WindowId>,
    /// 是否收到关闭请求(宿主据此退出事件泵,§4.1)。
    pub exited: bool,
}

/// 每窗口运行时:引擎 + 根节点 + 最近一次 tick 报告 + 独立呈现规划器。
struct WindowRuntime {
    engine: FrameEngine,
    root: NodeId,
    last_report: Option<TickReport>,
    // IME 桥接去重:上一次推送给 bridge 的光标矩形(None=从未推过)。
    last_ime: Option<Rect>,
    // EI-02 呈现期遮罩决策(present 采样→decide_scrim);采样 None 时保持旧值。
    last_scrim: Option<ScrimDecision>,
    // SPEC-02-R2.5:每窗独立持有呈现规划器,严禁多窗共享历史与脏区状态。
    planner: PresentPlanner,
}

/// 事件泵运行时:`Surface` + 窗口 → 引擎 的映射与驱动。
#[deprecated(note = "use UnifiedHostLoop (Wave 11B/11E)")]
pub struct ShellRuntime<S: Surface> {
    shell: S,
    windows: BTreeMap<WindowId, WindowRuntime>,
    // §5.2 平台桥接(可选):已连接时,每帧焦点文本域 CaretRect 增量推送。
    bridge: Option<Arc<dyn OsShellBridge>>,
    // §5.2 全局菜单命令树(E-M12d 根标签 + E-M12m 完整 items;attach 时随桥接推送)。
    menu_tree: Option<CommandTree>,
    // §5.2 合成器背景意图(E-M12f);无桥接时挂起,set_bridge 补推一次。
    pending_backdrop: Option<(Rect, f32, NativeBackdrop)>,
    // §5.2 环境信号订阅意图(E-M12g);无桥接时置位待 set_bridge 补订阅(幂等)。
    env_signals_subscribed: bool,
}

#[allow(deprecated)]
impl<S: Surface> ShellRuntime<S> {
    /// 以平台表面构造运行时(尚未打开窗口)。
    #[must_use]
    pub fn new(shell: S) -> Self {
        Self {
            shell,
            windows: BTreeMap::new(),
            bridge: None,
            menu_tree: None,
            pending_backdrop: None,
            env_signals_subscribed: false,
        }
    }

    /// 连接平台桥接(§5.2):此后每个引擎 tick 后,焦点文本域 CaretRect
    /// 增量推送 `update_ime_caret_rect`(变化才推;core-engine §4.4)。
    pub fn set_bridge(&mut self, bridge: Arc<dyn OsShellBridge>) {
        // E-M12f:此前无桥接时挂起的合成器背景意图,补推一次(幂等)。
        let pending = self.pending_backdrop.take();
        self.bridge = Some(bridge.clone());
        if let Some((region, radius, material)) = pending {
            bridge.attach_compositor_backdrop(region, radius, material);
        }
        // E-M12g:此前无桥接时记录的环境信号订阅意图,补订阅一次(幂等)。
        if self.env_signals_subscribed {
            bridge.subscribe_environment_signals(EnvSignalSink { attached: true });
        }
    }

    /// 订阅环境信号(E-M12g,§5.2 / 自适应 §6.1):桥接在位即推送 `attached: true` 的
    /// 接收槽;无桥接时仅记录订阅意图,待 `set_bridge` 补订阅。订阅成败回调在 M2 落地。
    pub fn subscribe_environment_signals(&mut self) {
        self.env_signals_subscribed = true;
        if let Some(bridge) = &self.bridge {
            bridge.subscribe_environment_signals(EnvSignalSink { attached: true });
        }
    }

    /// 递送环境信号(E-M12i,自适应 §6.1 平台→运行时方向):平台后端收到系统级
    /// 偏好变化(深色模式、系统字号、减少动效)后调用,直通引擎单轴应用;与
    /// E-M12e–h 的运行时→平台推送方向互补,无桥接参与、无挂起语义。
    ///
    /// # Errors
    ///
    /// 信号携带越界值时原样透传 [`forma_kernel::FormaError::InvalidOperation`]。
    pub fn deliver_environment_signal(
        &mut self,
        signal: forma_kernel::EnvironmentSignal,
    ) -> Result<(), forma_kernel::FormaError> {
        // 预校验一次(临时环境),越界即整体拒绝、任何窗口不动;通过后广播全部窗口。
        signal.apply_to(&mut forma_kernel::AdaptiveEnvironment::default())?;
        for window in self.windows.values_mut() {
            window.engine.apply_environment_signal(signal)?;
        }
        Ok(())
    }

    /// 挂接合成器背景(E-M12f,§5.2):桥接在位即透传平台结果;无桥接时挂起意图并
    /// 返回 `false`(当前未挂接,自适应降级语义)。
    pub fn set_compositor_backdrop(
        &mut self,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool {
        self.pending_backdrop = Some((region, radius, material));
        match &self.bridge {
            Some(bridge) => bridge.attach_compositor_backdrop(region, radius, material),
            None => false,
        }
    }

    /// 泵平台环境信号(E-M12l,platform §5.2 上行通道):取走桥接累积信号逐条
    /// 走 [`ShellRuntime::deliver_environment_signal`](预校验+广播全部窗口引擎),
    /// 返回条数;无桥接为 0。
    pub fn pump_environment_signals(&mut self) -> usize {
        let Some(bridge) = self.bridge.clone() else {
            return 0;
        };
        let signals = bridge.take_environment_signals();
        let count = signals.len();
        for signal in signals {
            if let Err(err) = self.deliver_environment_signal(signal) {
                // 预校验已在桥侧 diff 产出时保证合法;防御性忽略仍继续余下信号。
                let _ = err;
            }
        }
        count
    }

    /// 打开原生文件选择器(E-M12h,§7 平台桥):桥接在位即透传请求并返回
    /// `PickerFuture`;无桥接时拒绝(系统能力无平台后端不可用,不 mock)。
    pub fn open_native_file_picker(
        &mut self,
        req: forma_kernel::FilePickerRequest,
    ) -> Result<forma_kernel::PickerFuture, forma_kernel::FormaError> {
        match &self.bridge {
            Some(bridge) => Ok(bridge.open_native_file_picker(req)),
            None => Err(forma_kernel::FormaError::CapabilityDenied {
                extension: String::from("shell.native_file_picker"),
                reason: String::from("no platform bridge attached"),
            }),
        }
    }

    /// 设置全局菜单命令树(E-M12m §2.2):覆盖式更新;窗口打开后调用且桥接
    /// 在位时立即推送一次,否则在 open/attach 时点随既有路径推送。
    pub fn set_menu_tree(&mut self, tree: CommandTree) {
        let attached_now = self.bridge.is_some() && self.menu_tree.is_some();
        self.menu_tree = Some(tree);
        // 已 attach 且此前已有树:即时重推;首次 attach 推送由既有 attach 路径负责。
        // 空表推送是 no-op,无需分支。
        if attached_now && let (Some(bridge), Some(tree)) = (&self.bridge, self.menu_tree.clone()) {
            bridge.sync_global_menu_bar(&tree);
        }
    }

    /// 打开窗口(委托平台表面;失败透传 [`FormaError::InvalidOperation`])。
    pub fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        // E-M12d:窗口标题即当前菜单栏根标签(macOS 全局菜单首项);此后 attach 推给桥接。
        if self.menu_tree.is_none() {
            self.menu_tree = Some(CommandTree {
                root_label: spec.title.clone(),
                items: Vec::new(),
            });
        }
        let id = self.shell.open(spec)?;
        // E-M12e:chrome 属于窗口本身,归属 open 时点(菜单栏是应用级,随 attach 推)。
        if let Some(bridge) = &self.bridge {
            bridge.sync_window_chrome(&WindowChromeSpec {
                title: spec.title.clone(),
            });
        }
        Ok(id)
    }

    /// 附着引擎与根节点到已打开窗口;视口取自窗口当前尺寸(size × scale 亦不混用,
    /// 逻辑 px 与布局单位一致)。
    ///
    /// # Errors
    /// 窗口未知/已关闭、或同一窗口重复附着 → [`FormaError::InvalidOperation`]。
    pub fn attach(
        &mut self,
        id: WindowId,
        mut engine: FrameEngine,
        root: NodeId,
    ) -> Result<(), FormaError> {
        if self.windows.contains_key(&id) {
            return Err(FormaError::InvalidOperation {
                reason: "窗口已附着运行时".to_owned(),
            });
        }
        let size = self
            .shell
            .size(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开或已关闭".to_owned(),
            })?;
        let _ = engine.set_viewport(size);
        engine.on_backend_resize(size.width as u16, size.height as u16);
        if let (Some(bridge), Some(tree)) = (&self.bridge, self.menu_tree.clone()) {
            bridge.sync_global_menu_bar(&tree);
        }
        self.windows.insert(
            id,
            WindowRuntime {
                engine,
                root,
                last_report: None,
                last_ime: None,
                last_scrim: None,
                planner: PresentPlanner::new(),
            },
        );
        Ok(())
    }

    /// 以宿主投递的输入驱动单窗口一帧(P0 派发:命中测试、审批盾、焦点路由)。
    ///
    /// 与 [`Self::pump`] 的分工:`pump` 服务「只重绘」的壳层事件循环;
    /// 本方法服务「指针/键/滚轮 → 帧」的真实宿主循环(Web `requestAnimationFrame`
    /// 等),输入顺序即派发顺序。
    ///
    /// # Errors
    /// 窗口未知/已关闭,或引擎 tick 的错误(相位守卫、布局失败等)原样透传。
    pub fn tick_with_inputs(
        &mut self,
        id: WindowId,
        graph: &ReactiveGraph,
        inputs: &[crate::EngineInput],
    ) -> Result<TickReport, FormaError> {
        let window = self
            .windows
            .get_mut(&id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未附着运行时".to_owned(),
            })?;
        let tick = window.engine.tick_with_inputs(graph, window.root, inputs)?;
        window.last_report = Some(tick.clone());
        Self::push_ime_caret_rect(self.bridge.as_ref(), &mut window.last_ime, &window.engine);
        Self::push_accesskit_update(self.bridge.as_ref(), &mut window.engine);
        Ok(tick)
    }

    /// 把焦点文本域 CaretRect 推给平台桥接(core-engine §4.4):
    /// 矩形变化才推;焦点移出后推零矩形(平台侧按零矩形隐藏候选窗)。
    /// 无桥接时整条管线零开销跳过。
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

    /// 把 P7 语义树增量(core-engine §4.1 P7)经桥接推给平台读屏(§5.2):
    /// `take_tree_update` 无增量即跳过,有增量则按确定性 v3 线格式
    /// (ADR-010:`TreeUpdate::encode_v3`,含逐节点几何尾块)打包;
    /// 无桥接时零开销跳过。
    fn push_accesskit_update(
        bridge: Option<&Arc<dyn OsShellBridge>>,
        engine: &mut crate::FrameEngine,
    ) {
        let Some(bridge) = bridge else {
            return;
        };
        if let Some(serialized) = engine.take_encoded_ax_update_v3() {
            bridge.push_accesskit_update(&forma_kernel::AccessKitTreeUpdate { serialized });
        }
    }

    /// 排空一次壳层事件并编排:尺寸事件进引擎视口,重绘事件驱动 `tick`,
    /// 关闭事件回收窗口并标记退出。
    ///
    /// # Errors
    /// 引擎 tick 的错误(相位守卫、布局失败等)原样透传。
    pub fn pump(&mut self, graph: &ReactiveGraph) -> Result<PumpReport, FormaError> {
        let events = self.shell.poll();
        // Arc 克隆一次,避免事件循环内 self 双重借用(§5.2 推送管线)。
        let bridge = self.bridge.clone();
        let mut report = PumpReport {
            events: events.len(),
            ..PumpReport::default()
        };
        let mut closed: Vec<WindowId> = Vec::new();
        for event in &events {
            let id = event_id(event);
            let exit = match self.windows.get_mut(&id) {
                Some(window) => {
                    let exit = apply_event(&mut window.engine, event);
                    // 尺寸事件须同步通知后端重建画布,否则下一帧回读仍是旧尺寸
                    // (§5.2 呈现契约:帧尺寸必须等于窗口尺寸)。
                    if let ShellEvent::Resized { width, height, .. } = event {
                        window
                            .engine
                            .on_backend_resize(*width as u16, *height as u16);
                    }
                    if matches!(event, ShellEvent::RedrawRequested { .. }) {
                        let tick = window.engine.tick(graph, window.root)?;
                        window.last_report = Some(tick);
                        report.redraws += 1;
                        Self::push_ime_caret_rect(
                            bridge.as_ref(),
                            &mut window.last_ime,
                            &window.engine,
                        );
                        Self::push_accesskit_update(bridge.as_ref(), &mut window.engine);
                    }
                    exit
                }
                // 未附着窗口的事件(如 Opened)只计数,不驱动引擎。
                None => matches!(event, ShellEvent::CloseRequested { .. }),
            };
            if exit {
                report.exited = true;
                if self.windows.remove(&id).is_some() {
                    self.shell.close(id)?;
                    closed.push(id);
                }
            }
        }
        report.closed = closed;
        Ok(report)
    }

    /// 唯一呈现路径(SPEC-02-R2.5):
    /// - 当 `target.supports_scene_direct()` 且引擎持有已录制场景帧时,直接提交
    ///   [`PresentFrame::SceneDirect`](零拷贝、零像素回读);
    /// - 否则执行回读、尺寸校验、EI-02 亮度采样与 scrim 合成、每窗独立 `PresentPlanner`
    ///   决策、显式带 `WindowId` 提交 [`PresentFrame::CpuPixels`]。
    fn present_window_to(
        window: &mut WindowRuntime,
        id: WindowId,
        target_size: (u16, u16),
        target: &mut dyn PresentTarget,
    ) -> Result<PresentReport, FormaError> {
        let (width, height) = target_size;
        let damage = window
            .engine
            .last_report()
            .as_ref()
            .map(|report| report.damage.clone())
            .unwrap_or_default();
        // R-M6:每窗独立规划器只决策一次(避免 SceneDirect 失败回退 CpuPixels 时重复变更状态与统计)。
        let planned_damage = match window
            .planner
            .decide((u32::from(width), u32::from(height)), &damage)
        {
            PresentDecision::Skip => {
                return Ok(PresentReport {
                    window: id,
                    width,
                    height,
                });
            }
            PresentDecision::Full => Vec::new(),
            PresentDecision::Partial(rects) => rects,
        };
        // 零回读 GPU 场景直通快路径:目标声明支持且视口匹配时跳过 CPU 光栅与回读。
        // 若 `present_frame(SceneDirect)` 返回错误(如设备丢失或该窗口无金属层),无缝回退下方 CPU 像素呈现路径。
        if target.supports_scene_direct()
            && let Some(scene) = window.engine.last_recorded_scene()
        {
            let sv = window.engine.last_scene_viewport();
            let viewport_matches = sv.width.round() as i64 == i64::from(width)
                && sv.height.round() as i64 == i64::from(height);
            if viewport_matches {
                let viewport = forma_layout::Size {
                    width: f32::from(width),
                    height: f32::from(height),
                };
                if target
                    .present_frame(
                        id,
                        PresentFrame::SceneDirect {
                            scene,
                            damage: planned_damage.clone(),
                            viewport,
                            scale_factor: 1.0,
                        },
                    )
                    .is_ok()
                {
                    return Ok(PresentReport {
                        window: id,
                        width,
                        height,
                    });
                }
            }
        }

        let mut frame = window.engine.capture_rgba()?;
        if frame.width != u32::from(width) || frame.height != u32::from(height) {
            return Err(FormaError::CapabilityDenied {
                extension: "shell".to_owned(),
                reason: format!(
                    "呈现目标尺寸 {width}x{height} 与帧 {}x{} 不一致",
                    frame.width, frame.height
                ),
            });
        }
        // EI-02:呈现期全帧亮度采样 → 遮罩决策;采样失败保持上一次决策。
        let frame_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: f32::from(width),
            height: f32::from(height),
        };
        if let Some(stats) = window.engine.backend().sample_luminance_stats(frame_rect) {
            let decision = decide_scrim(stats, SCRIM_TARGET_LUMINANCE, forma_kernel::SCRIM_ALPHA);
            // EI-02 M2:apply 时把黑遮罩合成进上屏帧(下帧采样即合成后亮度)。
            if decision.apply {
                apply_scrim_overlay(&mut frame, decision.alpha);
            }
            window.last_scrim = Some(decision);
        }
        let pixels = Arc::new(frame);
        let _ = target.present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels,
                damage: planned_damage,
            },
        )?;
        Ok(PresentReport {
            window: id,
            width,
            height,
        })
    }

    /// 把窗口最近一帧提交给**内部壳层**自身(壳层同时实现 `PresentTarget` 时)。
    ///
    /// 与 [`Self::present`] 共用同一呈现路径(含 EI-02 scrim 策略与每窗 `PresentPlanner`)。
    ///
    /// # Errors
    /// 窗口未附着运行时;后端不支持回读(`CapabilityDenied`);尺寸不符。
    pub fn present_in_shell(&mut self, id: WindowId) -> Result<PresentReport, FormaError>
    where
        S: PresentTarget,
    {
        let window = self
            .windows
            .get_mut(&id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未附着运行时".to_owned(),
            })?;
        // Surface 与 PresentTarget 都有 size,显式限定避免歧义。
        let size =
            <S as Surface>::size(&self.shell, id).ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未在壳层打开".to_owned(),
            })?;
        Self::present_window_to(
            window,
            id,
            (size.width as u16, size.height as u16),
            &mut self.shell,
        )
    }

    /// 把窗口最近一帧提交给呈现目标(壳层 M3)。
    ///
    /// 须先经 `RedrawRequested` 驱动过 tick(引擎后端须支持像素回读);
    /// 目标尺寸与帧不一致时拒绝而非缩放(§5.2 回读契约)。
    ///
    /// # Errors
    /// 窗口未附着运行时;后端不支持回读(`CapabilityDenied`);目标尺寸不符。
    pub fn present(
        &mut self,
        id: WindowId,
        target: &mut dyn PresentTarget,
    ) -> Result<PresentReport, FormaError> {
        let window = self
            .windows
            .get_mut(&id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未附着运行时".to_owned(),
            })?;
        let target_size = target
            .size(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("呈现目标未绑定窗口 {id:?}"),
            })?;
        let target_px = (target_size.width as u16, target_size.height as u16);
        Self::present_window_to(window, id, target_px, target)
    }

    /// 单窗口呈现规划统计(R-M6 遥测;窗口未附着或已关闭时返回 `None`)。
    #[must_use]
    pub fn window_present_stats(&self, id: WindowId) -> Option<PresentStats> {
        self.windows.get(&id).map(|w| w.planner.stats())
    }

    /// 当前已附着窗口的呈现规划统计汇总(整帧/局部/跳过计数;R-M6 遥测)。
    #[must_use]
    pub fn present_stats(&self) -> PresentStats {
        self.windows
            .values()
            .fold(PresentStats::default(), |mut acc, w| {
                let s = w.planner.stats();
                acc.frames += s.frames;
                acc.full += s.full;
                acc.partial += s.partial;
                acc.skipped += s.skipped;
                acc
            })
    }

    /// 最近一次呈现期遮罩决策(EI-02;None=从未采样成功)。
    #[must_use]
    pub fn last_scrim(&self, id: WindowId) -> Option<ScrimDecision> {
        self.windows.get(&id)?.last_scrim
    }

    /// 最近一次 tick 报告(供遥测与测试断言)。
    #[must_use]
    pub fn last_report(&self, id: WindowId) -> Option<&TickReport> {
        self.windows.get(&id).and_then(|w| w.last_report.as_ref())
    }

    /// 平台表面可变访问(测试注入事件 / 宿主查询)。
    pub fn shell_mut(&mut self) -> &mut S {
        &mut self.shell
    }

    /// 平台表面只读访问。
    #[must_use]
    pub fn shell(&self) -> &S {
        &self.shell
    }

    /// 可变的引擎引用(宿主侧快照/调试用)。
    #[must_use]
    pub fn engine_mut(&mut self, id: WindowId) -> Option<&mut FrameEngine> {
        self.windows.get_mut(&id).map(|w| &mut w.engine)
    }

    /// 引擎只读引用。
    #[must_use]
    pub fn engine(&self, id: WindowId) -> Option<&FrameEngine> {
        self.windows.get(&id).map(|w| &w.engine)
    }

    /// 当前仍附着的窗口数。
    #[must_use]
    pub fn attached(&self) -> usize {
        self.windows.len()
    }
}

fn event_id(event: &ShellEvent) -> WindowId {
    match event {
        ShellEvent::Opened { id }
        | ShellEvent::Resized { id, .. }
        | ShellEvent::ScaleChanged { id, .. }
        | ShellEvent::FocusChanged { id, .. }
        | ShellEvent::RedrawRequested { id }
        | ShellEvent::CloseRequested { id }
        | ShellEvent::CompositionBegan { id }
        | ShellEvent::CompositionUpdated { id, .. }
        | ShellEvent::CompositionEnded { id, .. }
        | ShellEvent::CompositionCancelled { id }
        | ShellEvent::TextInput { id, .. } => *id,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, deprecated)]

    use super::*;
    use crate::present::PresentOutcome;
    use forma_kernel::{
        BackendKind, FrameStats, InsertPos, LuminanceStats, PixelBuffer, RecordedSceneFrame, Rect,
        RenderBackend, RenderCapabilities,
    };
    use forma_layout::{Dimension, Size, Style};

    /// 测试后端:任意场景都回读同一帧(验证呈现管线而非光栅)。
    struct FilledBackend {
        frame: PixelBuffer,
    }

    impl RenderBackend for FilledBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Custom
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
            Ok(self.frame.clone())
        }

        fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
            None
        }
    }

    /// 采样假件:亮度统计可配置,验证呈现期决策接线(EI-02)。
    struct SampledBackend {
        frame: PixelBuffer,
        stats: Option<LuminanceStats>,
    }

    impl RenderBackend for SampledBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Custom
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
            Ok(self.frame.clone())
        }

        fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
            self.stats
        }
    }

    fn engine_with_sampled_backend(stats: Option<LuminanceStats>) -> (FrameEngine, NodeId) {
        let (mut engine, root) = engine_with_tree();
        let frame = PixelBuffer {
            width: 480,
            height: 320,
            rgba: vec![0; 480 * 320 * 4],
        };
        engine.set_backend(Box::new(SampledBackend { frame, stats }));
        (engine, root)
    }

    fn engine_with_filled_backend() -> (FrameEngine, NodeId) {
        let (mut engine, root) = engine_with_tree();
        let mut frame = PixelBuffer {
            width: 480,
            height: 320,
            rgba: vec![0; 480 * 320 * 4],
        };
        for pixel in frame.rgba.as_chunks_mut::<4>().0 {
            *pixel = [255, 0, 0, 255];
        }
        engine.set_backend(Box::new(FilledBackend { frame }));
        (engine, root)
    }

    fn window_spec() -> WindowSpec {
        WindowSpec::new("主窗", 480, 320)
    }

    /// 单盒树:root(100×100) 下挂一个固定尺寸盒子,保证 tick 有可布局内容。
    fn engine_with_tree() -> (FrameEngine, NodeId) {
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        let child = engine.create_node();
        engine.insert_child(root, child, InsertPos::Append).unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (child, 50.0, 50.0)] {
            let _ = engine.set_style(
                id,
                Style {
                    size: Size {
                        width: Dimension::length(w),
                        height: Dimension::length(h),
                    },
                    ..Style::default()
                },
            );
        }
        (engine, root)
    }

    fn graph() -> ReactiveGraph {
        ReactiveGraph::new()
    }

    #[test]
    fn pump_ticks_attached_window_on_redraw_event() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll(); // open 自带 Opened,先排空
        runtime.shell_mut().push_event(ShellEvent::Opened { id });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        let report = runtime.pump(&graph()).unwrap();
        assert_eq!(report.events, 2);
        assert_eq!(report.redraws, 1);
        assert!(report.closed.is_empty());
        assert!(!report.exited);
        assert_eq!(runtime.last_report(id).unwrap().frame, 0);
    }

    // 文本 M8.4:组合事件经泵应用到焦点叶子,提交后整体可撤销。
    #[test]
    fn composition_events_apply_to_focused_text_node() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        let text = engine.create_node();
        engine.insert_child(root, text, InsertPos::Append).unwrap();
        let _ = engine.set_style(
            text,
            Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(60.0),
                },
                ..Style::default()
            },
        );
        engine.set_leaf_text(text, "", 14.0, 400, Some(20.0));
        engine
            .register_ax(text, forma_kernel::Role::TextInput, "留言")
            .unwrap();
        engine.set_focus(Some(text)).unwrap();
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .push_event(ShellEvent::CompositionBegan { id });
        runtime
            .shell_mut()
            .push_event(ShellEvent::CompositionUpdated {
                id,
                text: "ni".to_owned(),
            });
        runtime
            .shell_mut()
            .push_event(ShellEvent::CompositionUpdated {
                id,
                text: "你好".to_owned(),
            });
        runtime
            .shell_mut()
            .push_event(ShellEvent::CompositionEnded {
                id,
                text: "你好".to_owned(),
            });
        let report = runtime.pump(&graph()).unwrap();
        assert_eq!(report.events, 4);
        let engine = runtime.engine(id).unwrap();
        assert_eq!(engine.leaf_text(text).unwrap().content, "你好");
        assert!(engine.can_undo_text(text), "组合提交应可整体撤销");
    }

    // IME 桥接桩(§5.2):记录 update_ime_caret_rect 收到的矩形序列。
    #[derive(Default)]
    struct RecordingBridge {
        rects: std::sync::Mutex<Vec<forma_kernel::Rect>>,
        updates: std::sync::Mutex<Vec<Vec<u8>>>,
        menus: std::sync::Mutex<Vec<String>>,
        chromes: std::sync::Mutex<Vec<String>>,
        backdrops: std::sync::Mutex<Vec<(forma_kernel::Rect, f32, forma_kernel::NativeBackdrop)>>,
        env_sinks: std::sync::Mutex<Vec<forma_kernel::EnvSignalSink>>,
        menu_trees: std::sync::Mutex<Vec<forma_kernel::CommandTree>>,
        picker_requests: std::sync::Mutex<Vec<bool>>,
        signals: std::sync::Mutex<Vec<forma_kernel::EnvironmentSignal>>,
    }
    impl OsShellBridge for RecordingBridge {
        fn attach_compositor_backdrop(
            &self,
            region: forma_kernel::Rect,
            radius: f32,
            material: forma_kernel::NativeBackdrop,
        ) -> bool {
            self.backdrops
                .lock()
                .unwrap()
                .push((region, radius, material));
            true
        }
        fn sync_window_chrome(&self, spec: &forma_kernel::WindowChromeSpec) {
            self.chromes.lock().unwrap().push(spec.title.clone());
        }
        fn sync_global_menu_bar(&self, commands: &forma_kernel::CommandTree) {
            self.menus.lock().unwrap().push(commands.root_label.clone());
            self.menu_trees.lock().unwrap().push(commands.clone());
        }
        fn open_native_file_picker(
            &self,
            req: forma_kernel::FilePickerRequest,
        ) -> forma_kernel::PickerFuture {
            let mut q = self.picker_requests.lock().unwrap();
            q.push(req.allow_multiple);
            forma_kernel::PickerFuture {
                request_id: q.len() as u64,
            }
        }
        fn update_ime_caret_rect(&self, rect: forma_kernel::Rect) {
            self.rects.lock().unwrap().push(rect);
        }
        fn push_accesskit_update(&self, update: &forma_kernel::AccessKitTreeUpdate) {
            self.updates.lock().unwrap().push(update.serialized.clone());
        }
        fn subscribe_environment_signals(&self, sink: forma_kernel::EnvSignalSink) {
            self.env_sinks.lock().unwrap().push(sink);
        }

        fn take_environment_signals(&self) -> Vec<forma_kernel::EnvironmentSignal> {
            std::mem::take(&mut *self.signals.lock().unwrap())
        }
    }

    #[test]
    fn pumped_environment_signals_are_drained_once_and_delivered() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let bridge = Arc::new(RecordingBridge::default());
        bridge
            .signals
            .lock()
            .unwrap()
            .push(forma_kernel::EnvironmentSignal::TextScaleChanged(1.5));
        runtime.set_bridge(bridge.clone());
        // 泵返回条数,信号队列清空(第二次为 0)。
        assert_eq!(runtime.pump_environment_signals(), 1);
        assert_eq!(runtime.pump_environment_signals(), 0);
        // 无桥接:泵为 0。
        let mut bare = ShellRuntime::new(crate::HeadlessShell::new());
        assert_eq!(bare.pump_environment_signals(), 0);
    }

    #[test]
    fn environment_signals_subscribed_with_attached_sink_when_bridge_present() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime.subscribe_environment_signals();
        assert_eq!(bridge.env_sinks.lock().unwrap().len(), 1);
        assert!(bridge.env_sinks.lock().unwrap()[0].attached);
    }

    #[test]
    fn environment_signals_intent_recorded_without_bridge() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.subscribe_environment_signals();
        assert!(runtime.env_signals_subscribed);
        assert!(runtime.bridge.is_none());
    }

    #[test]
    fn environment_signals_subscribed_on_late_bridge() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.subscribe_environment_signals();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        assert_eq!(bridge.env_sinks.lock().unwrap().len(), 1);
        assert!(bridge.env_sinks.lock().unwrap()[0].attached);
    }

    #[test]
    fn file_picker_future_returned_with_bridge_present() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        let future = runtime
            .open_native_file_picker(forma_kernel::FilePickerRequest {
                allow_multiple: true,
            })
            .expect("桥接在位时应返回 PickerFuture");
        assert_eq!(future.request_id, 1);
        assert_eq!(*bridge.picker_requests.lock().unwrap(), [true]);
    }

    #[test]
    fn file_picker_denied_without_bridge() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let err = runtime
            .open_native_file_picker(forma_kernel::FilePickerRequest {
                allow_multiple: false,
            })
            .expect_err("无桥接时应拒绝");
        match err {
            forma_kernel::FormaError::CapabilityDenied { extension, .. } => {
                assert_eq!(extension, "shell.native_file_picker");
            }
            other => panic!("应为 CapabilityDenied,得到 {other:?}"),
        }
    }

    #[test]
    fn file_picker_requests_forwarded_verbatim() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .open_native_file_picker(forma_kernel::FilePickerRequest {
                allow_multiple: false,
            })
            .unwrap();
        let future = runtime
            .open_native_file_picker(forma_kernel::FilePickerRequest {
                allow_multiple: true,
            })
            .unwrap();
        assert_eq!(future.request_id, 2);
        assert_eq!(*bridge.picker_requests.lock().unwrap(), [false, true]);
    }

    fn ime_runtime_with_focused_text() -> (ShellRuntime<crate::HeadlessShell>, WindowId, NodeId) {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        let text = engine.create_node();
        engine.insert_child(root, text, InsertPos::Append).unwrap();
        let _ = engine.set_style(
            text,
            Style {
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(60.0),
                },
                ..Style::default()
            },
        );
        engine.set_leaf_text(text, "你好", 14.0, 400, Some(20.0));
        engine
            .register_ax(text, forma_kernel::Role::TextInput, "留言")
            .unwrap();
        engine.set_text_caret(text, 0);
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        (runtime, id, text)
    }

    // E-M12b:tick 后焦点文本域 CaretRect 推送到桥接(§4.4)。
    #[test]
    fn ime_caret_rect_pushed_to_bridge_on_tick() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let rects = bridge.rects.lock().unwrap();
        assert_eq!(rects.len(), 1, "首个 tick 应推送一次光标矩形");
        assert!(rects[0].width > 0.0 && rects[0].height > 0.0);
    }

    // E-M12b:矩形未变化时不重复推送(增量语义)。
    #[test]
    fn ime_caret_rect_not_repushed_when_unchanged() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        assert_eq!(
            bridge.rects.lock().unwrap().len(),
            1,
            "同一矩形第二次 tick 不应再推"
        );
    }

    // E-M12b:焦点移出文本域后推零矩形(平台据此隐藏候选窗)。
    #[test]
    fn ime_caret_rect_zero_pushed_when_focus_lost() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.engine_mut(id).unwrap().set_focus(None).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let rects = bridge.rects.lock().unwrap();
        assert_eq!(rects.len(), 2, "失焦后应再推一次零矩形");
        assert_eq!(
            rects[1],
            forma_kernel::Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0
            }
        );
    }

    // E-M12c:tick 后 P7 语义树增量经桥接推送(§4.1 P7 + §5.2)。
    fn decode_v1_node(bytes: &[u8], i: &mut usize) -> forma_kernel::NodeId {
        let index = u32::from_le_bytes(bytes[*i..*i + 4].try_into().unwrap());
        let generation = u32::from_le_bytes(bytes[*i + 4..*i + 8].try_into().unwrap());
        *i += 8;
        forma_kernel::NodeId { index, generation }
    }

    fn decode_v3_focus(bytes: &[u8]) -> Option<forma_kernel::NodeId> {
        let mut i = 1usize;
        let changed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        // v3 changed 段:每节点 8 字节标识 + 语义载荷(role+label+rect)+ 几何
        // 尾块(presence u8 + rect)。本测试只关心焦点段,故整段跳跃。
        for _ in 0..changed_n {
            i += 8 + 1;
            let label_len = u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) as usize;
            i += 2 + label_len + 2 + 1;
            let presence = bytes[i];
            i += 1;
            if presence == 1 {
                i += 16;
            }
        }
        let removed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4 + removed_n * 8;
        assert_eq!(bytes[i], 1, "本测试均带焦点变更");
        i += 1;
        Some(decode_v1_node(bytes, &mut i))
    }

    #[test]
    fn accesskit_update_pushed_with_changed_and_focus_after_tick() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let updates = bridge.updates.lock().unwrap();
        assert_eq!(updates.len(), 1, "登记+焦点变更应合并为一个增量包");
        let bytes = &updates[0];
        assert_eq!(bytes[0], 3, "v3 线格式(ADR-010)");
        assert_eq!(decode_v3_focus(bytes), Some(text));
    }

    #[test]
    fn accesskit_update_skipped_when_semantics_unchanged() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        assert_eq!(
            bridge.updates.lock().unwrap().len(),
            1,
            "无语义变更的第二个 tick 不应再推"
        );
    }

    #[test]
    fn accesskit_update_reports_removed_nodes() {
        let (mut runtime, id, text) = ime_runtime_with_focused_text();
        let bridge = Arc::new(RecordingBridge::default());
        runtime.set_bridge(bridge.clone());
        runtime
            .engine_mut(id)
            .unwrap()
            .set_focus(Some(text))
            .unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.engine_mut(id).unwrap().unregister_ax(text).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let updates = bridge.updates.lock().unwrap();
        assert_eq!(updates.len(), 2);
        // 第二包:changed 0 + removed 1 + 无焦点变更。
        let bytes = &updates[1];
        let mut i = 1usize;
        let changed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4 + changed_n * 8;
        let removed_n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(removed_n, 1, "注销应进入 removed");
        i += 4;
        assert_eq!(decode_v1_node(bytes, &mut i), text);
    }

    /// 记录 resize 通知的后端桩(验证 §5.2 尺寸同步)。
    struct RecordingBackend {
        sizes: std::sync::Arc<std::sync::Mutex<Vec<(u16, u16)>>>,
    }

    impl RenderBackend for RecordingBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Custom
        }

        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities {
                supports_readback: false,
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
            Err(FormaError::InvalidOperation {
                reason: "stub backend".to_owned(),
            })
        }

        fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
            None
        }

        fn on_resize(&mut self, width: u16, height: u16) {
            if let Ok(mut sizes) = self.sizes.lock() {
                sizes.push((width, height));
            }
        }
    }

    #[test]
    fn resize_notifies_backend_with_new_pixel_size() {
        let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (mut engine, root) = engine_with_tree();
        engine.set_backend(Box::new(RecordingBackend {
            sizes: std::sync::Arc::clone(&sizes),
        }));
        runtime.attach(id, engine, root).unwrap();
        runtime.shell_mut().push_event(ShellEvent::Resized {
            id,
            width: 640,
            height: 480,
            scale_factor: 1.0,
        });
        runtime.pump(&graph()).unwrap();
        let engine = runtime.engine(id).unwrap();
        assert_eq!(engine.viewport().width, 640.0);
        assert_eq!(engine.viewport().height, 480.0);
        assert_eq!(sizes.lock().unwrap().last().copied(), Some((640, 480)));
    }

    #[test]
    fn resize_event_updates_viewport_before_next_tick() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        runtime.shell_mut().push_event(ShellEvent::Resized {
            id,
            width: 640,
            height: 480,
            scale_factor: 1.0,
        });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let engine = runtime.engine(id).unwrap();
        assert_eq!(engine.viewport().width, 640.0);
        assert_eq!(engine.viewport().height, 480.0);
        assert_eq!(engine.last_report().as_ref().unwrap().frame, 0);
    }

    #[test]
    fn close_request_reclaims_window_and_reports_exit() {
        let mut shell = crate::HeadlessShell::new();
        let id = shell.open(&window_spec()).unwrap();
        shell.push_event(ShellEvent::CloseRequested { id });
        let mut runtime = ShellRuntime::new(shell);
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        let report = runtime.pump(&graph()).unwrap();
        assert!(report.exited);
        assert_eq!(report.closed, vec![id]);
        assert_eq!(runtime.attached(), 0);
        assert!(runtime.last_report(id).is_none());
    }

    #[test]
    fn present_blits_last_frame_into_target() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_filled_backend();
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let mut target = crate::MemoryTarget::new(480, 320);
        let report = runtime.present(id, &mut target).unwrap();
        assert_eq!(report.window, id);
        assert_eq!((report.width, report.height), (480, 320));
        assert_eq!(target.presents(), 1);
        let frame = target.last_frame().unwrap();
        assert_eq!(
            &frame.rgba[0..4],
            &[255, 0, 0, 255],
            "blit preserves pixels"
        );
    }

    #[test]
    fn present_records_scrim_decision_from_luminance_sampling() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_sampled_backend(Some(LuminanceStats {
            mean: 0.0,
            contrast: 1.0,
        }));
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let mut target = crate::MemoryTarget::new(480, 320);
        runtime.present(id, &mut target).unwrap();
        let decision = runtime.last_scrim(id).expect("采样成功必留决策");
        // 填充后端全黑帧:mean=0,触上限回退 alpha=SCRIM_ALPHA_CEILING。
        let expected = crate::present::decide_scrim(
            forma_kernel::LuminanceStats {
                mean: 0.0,
                contrast: 1.0,
            },
            crate::present::SCRIM_TARGET_LUMINANCE,
            forma_kernel::SCRIM_ALPHA,
        );
        assert_eq!(decision.apply, expected.apply);
        assert!((decision.alpha - expected.alpha).abs() < 1e-6);
    }

    /// R-M5/R-M6:首帧整帧、静态帧跳过、可视变化按脏区局部提交。
    #[test]
    fn present_planner_skips_static_frames_and_passes_damage_on_change() {
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct DamageTarget {
            full: Arc<Mutex<u32>>,
            damaged: Arc<Mutex<Vec<Vec<Rect>>>>,
        }
        impl crate::PresentTarget for DamageTarget {
            fn size(&self, _window: WindowId) -> Option<forma_layout::Size<f32>> {
                Some(forma_layout::Size {
                    width: 480.0,
                    height: 320.0,
                })
            }
            fn present_frame(
                &mut self,
                _window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                match frame {
                    PresentFrame::CpuPixels { damage, .. } if damage.is_empty() => {
                        *self.full.lock().unwrap() += 1;
                        Ok(PresentOutcome::PresentedFull)
                    }
                    PresentFrame::CpuPixels { damage, .. } => {
                        let rects = damage.len() as u32;
                        self.damaged.lock().unwrap().push(damage);
                        Ok(PresentOutcome::PresentedPartial { rects })
                    }
                    PresentFrame::SceneDirect { .. } => Err(FormaError::InvalidOperation {
                        reason: "DamageTarget only accepts CpuPixels".to_owned(),
                    }),
                }
            }
        }

        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_filled_backend();
        runtime.attach(id, engine, root).unwrap();
        runtime
            .engine_mut(id)
            .unwrap()
            .set_color(root, [255, 0, 0, 255]);
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();

        let mut target = DamageTarget::default();
        runtime.present(id, &mut target).unwrap();
        assert_eq!(*target.full.lock().unwrap(), 1, "首帧必须整帧上屏");
        assert!(target.damaged.lock().unwrap().is_empty());

        // 无任何变化:规划器跳过,不再触发任何平台拷贝。
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.present(id, &mut target).unwrap();
        assert_eq!(*target.full.lock().unwrap(), 1);
        assert!(target.damaged.lock().unwrap().is_empty(), "静态帧不应上屏");

        // 改色产生可视变化:走局部提交且脏区非空。
        runtime
            .engine_mut(id)
            .unwrap()
            .set_color(root, [0, 0, 255, 255]);
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.present(id, &mut target).unwrap();
        let damaged = target.damaged.lock().unwrap();
        assert_eq!(damaged.len(), 1);
        assert!(!damaged[0].is_empty(), "可视变化必须带脏区");
        let stats = runtime.present_stats();
        assert_eq!((stats.full, stats.partial, stats.skipped), (1, 1, 1));
    }

    #[test]
    fn present_rejects_mismatched_target_size() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_filled_backend();
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        let mut target = crate::MemoryTarget::new(100, 100);
        let err = runtime.present(id, &mut target).unwrap_err();
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn present_unknown_window_is_rejected() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let mut target = crate::MemoryTarget::new(10, 10);
        let err = runtime.present(WindowId(99), &mut target).unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
    }

    /// SPEC-02-AC9:两扇同尺寸窗口分别绘红/蓝,交替焦点、跳过/最小化、关闭首窗后
    /// 次窗像素仍纯蓝,首窗从未收到蓝、次窗从未收到红;且每窗独立持有 PresentPlanner。
    #[test]
    fn two_windows_same_size_never_cross_present() {
        const W: u32 = 100;
        const H: u32 = 100;
        const RED: [u8; 4] = [255, 0, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];

        struct MultiWindowTarget {
            width: u16,
            height: u16,
            buffers: BTreeMap<WindowId, PixelBuffer>,
            history: BTreeMap<WindowId, Vec<PixelBuffer>>,
        }

        impl crate::PresentTarget for MultiWindowTarget {
            fn size(&self, _window: WindowId) -> Option<forma_layout::Size<f32>> {
                Some(forma_layout::Size {
                    width: f32::from(self.width),
                    height: f32::from(self.height),
                })
            }

            fn present_frame(
                &mut self,
                window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                let (pixels, damage) = match frame {
                    PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
                    PresentFrame::SceneDirect { .. } => {
                        return Err(FormaError::InvalidOperation {
                            reason: "MultiWindowTarget only accepts CpuPixels".to_owned(),
                        });
                    }
                };
                let frame = (*pixels).clone();
                if damage.is_empty() {
                    self.buffers.insert(window, frame.clone());
                    self.history.entry(window).or_default().push(frame);
                    return Ok(PresentOutcome::PresentedFull);
                }
                let entry = self.buffers.entry(window).or_insert_with(|| frame.clone());
                let width = usize::try_from(frame.width).unwrap_or(0);
                let height = usize::try_from(frame.height).unwrap_or(0);
                for rect in &damage {
                    let x0 = (rect.x.max(0.0) as usize).min(width);
                    let y0 = (rect.y.max(0.0) as usize).min(height);
                    let x1 = ((rect.x + rect.width).max(0.0) as usize).min(width);
                    let y1 = ((rect.y + rect.height).max(0.0) as usize).min(height);
                    for y in y0..y1 {
                        let start = (y * width + x0) * 4;
                        let end = (y * width + x1) * 4;
                        entry.rgba[start..end].copy_from_slice(&frame.rgba[start..end]);
                    }
                }
                self.history.entry(window).or_default().push(frame);
                Ok(PresentOutcome::PresentedPartial {
                    rects: damage.len() as u32,
                })
            }
        }

        fn solid_engine(color: [u8; 4]) -> (FrameEngine, NodeId) {
            let mut engine = FrameEngine::new(Size {
                width: W as f32,
                height: H as f32,
            });
            let root = engine.create_node();
            let _ = engine.set_style(
                root,
                Style {
                    size: Size {
                        width: Dimension::length(W as f32),
                        height: Dimension::length(H as f32),
                    },
                    ..Style::default()
                },
            );
            let mut rgba = vec![0u8; (W * H * 4) as usize];
            for px in rgba.as_chunks_mut::<4>().0 {
                *px = color;
            }
            engine.set_backend(Box::new(FilledBackend {
                frame: PixelBuffer {
                    width: W,
                    height: H,
                    rgba,
                },
            }));
            (engine, root)
        }

        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let win1 = runtime.open(&WindowSpec::new("窗1", W, H)).unwrap();
        let win2 = runtime.open(&WindowSpec::new("窗2", W, H)).unwrap();
        let (eng1, root1) = solid_engine(RED);
        let (eng2, root2) = solid_engine(BLUE);
        runtime.attach(win1, eng1, root1).unwrap();
        runtime.attach(win2, eng2, root2).unwrap();
        let _ = runtime.shell_mut().poll();

        let mut target = MultiWindowTarget {
            width: W as u16,
            height: H as u16,
            buffers: BTreeMap::new(),
            history: BTreeMap::new(),
        };

        // 首帧分别呈现两窗:独立 PresentPlanner 确保两窗都走 Full。
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: win1 });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: win2 });
        runtime.pump(&graph()).unwrap();
        runtime.present(win1, &mut target).unwrap();
        runtime.present(win2, &mut target).unwrap();
        assert_eq!(runtime.window_present_stats(win1).unwrap().full, 1);
        assert_eq!(runtime.window_present_stats(win2).unwrap().full, 1);

        // 交替焦点。
        runtime.shell_mut().push_event(ShellEvent::FocusChanged {
            id: win1,
            focused: true,
        });
        runtime.shell_mut().push_event(ShellEvent::FocusChanged {
            id: win2,
            focused: false,
        });
        runtime.pump(&graph()).unwrap();
        runtime.shell_mut().push_event(ShellEvent::FocusChanged {
            id: win1,
            focused: false,
        });
        runtime.shell_mut().push_event(ShellEvent::FocusChanged {
            id: win2,
            focused: true,
        });
        runtime.pump(&graph()).unwrap();

        // 最小化/跳过窗1:仅重绘并呈现窗2。
        // 注:FilledBackend 恒产出纯蓝像素;切换节点色仅用于触发 DirtyFlags 与非空脏区。
        runtime
            .engine_mut(win2)
            .unwrap()
            .set_color(root2, [0, 0, 254, 255]);
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: win2 });
        runtime.pump(&graph()).unwrap();
        runtime.present(win2, &mut target).unwrap();

        // 关闭窗1后再次变更并呈现窗2。
        runtime
            .shell_mut()
            .push_event(ShellEvent::CloseRequested { id: win1 });
        let report = runtime.pump(&graph()).unwrap();
        assert!(report.closed.contains(&win1));
        assert!(runtime.window_present_stats(win1).is_none());

        let w2_presents_before = target.history.get(&win2).map_or(0, Vec::len);
        runtime.engine_mut(win2).unwrap().set_color(root2, BLUE);
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: win2 });
        runtime.pump(&graph()).unwrap();
        runtime.present(win2, &mut target).unwrap();
        assert_eq!(
            target.history.get(&win2).map_or(0, Vec::len),
            w2_presents_before + 1,
            "关闭窗1后窗2变更必须实际重呈到窗2缓冲"
        );

        // 已关闭的窗1不得再提交。
        assert!(matches!(
            runtime.present(win1, &mut target),
            Err(FormaError::InvalidOperation { .. })
        ));

        // 断言:窗2 后备缓冲每个像素均为纯蓝,且从未收到红色。
        let w2_buf = target.buffers.get(&win2).expect("窗2必须存在缓冲");
        assert!(
            w2_buf.rgba.as_chunks::<4>().0.iter().all(|px| *px == BLUE),
            "窗2像素必须全部保持纯蓝"
        );
        for frame in target.history.get(&win2).expect("窗2必有提交记录") {
            assert!(
                frame.rgba.as_chunks::<4>().0.iter().all(|px| *px != RED),
                "窗2历史帧严禁出现红色"
            );
        }
        // 断言:窗1 从未收到蓝色。
        for frame in target.history.get(&win1).expect("窗1必有提交记录") {
            assert!(
                frame.rgba.as_chunks::<4>().0.iter().all(|px| *px != BLUE),
                "窗1历史帧严禁出现蓝色"
            );
        }

        // 断言:单窗 MemoryTarget 拒绝跨窗提交(先置脏确保真正走到目标提交)。
        runtime
            .engine_mut(win2)
            .unwrap()
            .set_color(root2, [0, 0, 253, 255]);
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: win2 });
        runtime.pump(&graph()).unwrap();
        let mut bound = crate::MemoryTarget::new(W as u16, H as u16).with_window(win1);
        let err = runtime.present(win2, &mut bound).unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn present_in_shell_uses_unified_scrim_path() {
        struct ScrimShell {
            inner: crate::HeadlessShell,
            last_window: Option<WindowId>,
            last_frame: Option<PixelBuffer>,
        }
        impl Surface for ScrimShell {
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
        }
        impl crate::PresentTarget for ScrimShell {
            fn size(&self, _window: WindowId) -> Option<forma_layout::Size<f32>> {
                Some(forma_layout::Size {
                    width: 480.0,
                    height: 320.0,
                })
            }
            fn present_frame(
                &mut self,
                window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                match frame {
                    PresentFrame::CpuPixels { pixels, .. } => {
                        self.last_window = Some(window);
                        self.last_frame = Some((*pixels).clone());
                        Ok(PresentOutcome::PresentedFull)
                    }
                    PresentFrame::SceneDirect { .. } => Err(FormaError::InvalidOperation {
                        reason: "ScrimShell only accepts CpuPixels".to_owned(),
                    }),
                }
            }
        }

        let shell = ScrimShell {
            inner: crate::HeadlessShell::new(),
            last_window: None,
            last_frame: None,
        };
        let mut runtime = ShellRuntime::new(shell);
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_sampled_backend(Some(LuminanceStats {
            mean: 0.0,
            contrast: 1.0,
        }));
        runtime.attach(id, engine, root).unwrap();
        let _ = runtime.shell_mut().poll();
        runtime
            .shell_mut()
            .inner
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.present_in_shell(id).unwrap();

        assert_eq!(runtime.shell().last_window, Some(id));
        assert!(runtime.shell().last_frame.is_some());
        assert!(
            runtime.last_scrim(id).is_some(),
            "present_in_shell 必须复用统一路径执行 EI-02 scrim 决策"
        );
    }

    #[test]
    fn unattached_window_events_are_counted_without_ticking() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let _ = runtime.shell_mut().poll(); // open 自带 Opened,先排空
        runtime.shell_mut().push_event(ShellEvent::Opened { id });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        let report = runtime.pump(&graph()).unwrap();
        assert_eq!(report.events, 2);
        assert_eq!(report.redraws, 0);
        assert_eq!(runtime.attached(), 0);
    }

    #[test]
    fn two_windows_tick_independently() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let a = runtime.open(&window_spec()).unwrap();
        let b = runtime.open(&window_spec()).unwrap();
        let (engine_a, root_a) = engine_with_tree();
        let (engine_b, root_b) = engine_with_tree();
        runtime.attach(a, engine_a, root_a).unwrap();
        runtime.attach(b, engine_b, root_b).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: a });
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id: b });
        let report = runtime.pump(&graph()).unwrap();
        assert_eq!(report.redraws, 2);
        assert!(runtime.last_report(a).is_some());
        assert!(runtime.last_report(b).is_some());
    }

    #[test]
    fn attach_to_unknown_window_fails() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let (engine, root) = engine_with_tree();
        let err = runtime
            .attach(WindowId(99), engine, root)
            .expect_err("未知窗口应失败");
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn tick_with_inputs_dispatches_pointer_to_target_listener() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (mut engine, root) = engine_with_tree();
        // 追加第二个子项使「右半」可命中;taffy 0.9 默认子流为横向。
        let second = engine.create_node();
        engine
            .insert_child(root, second, forma_kernel::InsertPos::Append)
            .unwrap();
        let _ = engine.set_style(
            second,
            Style {
                size: Size {
                    width: Dimension::length(50.0),
                    height: Dimension::length(50.0),
                },
                ..Style::default()
            },
        );
        let hits = Rc::new(RefCell::new(0u32));
        let sink = hits.clone();
        engine
            .add_listener(
                second,
                forma_kernel::EventType::Click,
                forma_kernel::EventPhase::Target,
                move |_event| {
                    *sink.borrow_mut() += 1;
                },
            )
            .unwrap();
        runtime.attach(id, engine, root).unwrap();
        let graph = graph();
        // 预热一帧建立布局(P0 基于上一帧布局命中)。
        runtime.tick_with_inputs(id, &graph, &[]).unwrap();
        *hits.borrow_mut() = 0;
        let click = crate::EngineInput {
            event_type: forma_kernel::EventType::Click,
            source: forma_kernel::InputSource::Human,
            at: forma_layout::Point { x: 60.0, y: 10.0 },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let report = runtime.tick_with_inputs(id, &graph, &[click]).unwrap();
        assert_eq!(report.frame, 1);
        assert_eq!(*hits.borrow(), 1, "P0 应把点击派发给目标监听器");
    }

    #[test]
    fn tick_with_inputs_on_unknown_window_fails() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let err = runtime
            .tick_with_inputs(WindowId(99), &graph(), &[])
            .expect_err("未知窗口应失败");
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
    }

    #[test]
    fn attach_twice_is_rejected() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        let (engine, root) = engine_with_tree();
        let err = runtime
            .attach(id, engine, root)
            .expect_err("重复附着应失败");
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
    }

    /// E-M12m:set_menu_tree 后 attach → 桥接收到的树携带完整 items。
    #[test]
    fn menu_tree_items_reach_bridge() {
        let bridge = Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        });
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.set_menu_tree(forma_kernel::CommandTree {
            root_label: "App".to_owned(),
            items: vec![
                forma_kernel::CommandItem::leaf("about", "About", true),
                forma_kernel::CommandItem::submenu(
                    "File",
                    vec![forma_kernel::CommandItem::leaf(
                        "close",
                        "Close Window",
                        false,
                    )],
                ),
            ],
        });
        runtime.set_bridge(bridge.clone());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        let trees = bridge.menu_trees.lock().unwrap();
        assert_eq!(trees.len(), 1, "attach 应推送一次完整树");
        assert_eq!(trees[0].items.len(), 2);
        assert!(
            trees[0].items[1]
                .children
                .iter()
                .any(|c| c.id == "close" && !c.enabled)
        );
    }

    /// E-M12e:open 时桥接在位 → 窗口 chrome(标题)恰好推送一次。
    #[test]
    fn window_chrome_synced_to_bridge_on_open() {
        let bridge = Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        });
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.set_bridge(bridge.clone());
        runtime.open(&window_spec()).unwrap();
        let chromes = bridge.chromes.lock().unwrap();
        assert_eq!(chromes.len(), 1, "窗口 chrome 应恰推送一次");
        assert_eq!(chromes[0], "主窗", "chrome 标题应取窗口标题");
    }

    /// E-M12e:桥接后置(open 之后才 set_bridge)→ 不追溯推送窗口 chrome。
    #[test]
    fn window_chrome_not_synced_without_bridge_at_open() {
        let bridge = Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        });
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.open(&window_spec()).unwrap();
        runtime.set_bridge(bridge.clone());
        assert!(
            bridge.chromes.lock().unwrap().is_empty(),
            "open 时无桥接则不应有 chrome 推送"
        );
    }

    /// E-M12d:attach 时桥接在位 → 菜单栏根标签(窗口标题)恰好推送一次。
    #[test]
    fn menu_bar_synced_to_bridge_on_attach() {
        let bridge = Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        });
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.set_bridge(bridge.clone());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        let menus = bridge.menus.lock().unwrap();
        assert_eq!(menus.len(), 1, "菜单栏应恰推送一次");
        assert_eq!(menus[0], "主窗", "根标签应取窗口标题");
    }

    /// E-M12d:桥接后置(attach 之后才 set_bridge)→ 不追溯推送菜单栏。
    #[test]
    fn menu_bar_not_synced_without_bridge_at_attach() {
        let bridge = Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        });
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let (engine, root) = engine_with_tree();
        runtime.attach(id, engine, root).unwrap();
        runtime.set_bridge(bridge.clone());
        assert!(
            bridge.menus.lock().unwrap().is_empty(),
            "attach 时无桥接则不应有菜单栏推送"
        );
    }

    fn recording_bridge() -> Arc<RecordingBridge> {
        Arc::new(RecordingBridge {
            rects: std::sync::Mutex::new(Vec::new()),
            updates: std::sync::Mutex::new(Vec::new()),
            menus: std::sync::Mutex::new(Vec::new()),
            chromes: std::sync::Mutex::new(Vec::new()),
            backdrops: std::sync::Mutex::new(Vec::new()),
            env_sinks: std::sync::Mutex::new(Vec::new()),
            menu_trees: std::sync::Mutex::new(Vec::new()),
            picker_requests: std::sync::Mutex::new(Vec::new()),
            signals: std::sync::Mutex::new(Vec::new()),
        })
    }

    /// E-M12f:桥接在位 → 背景意图以 (region, radius, material) 恰推送一次并透传 `true`。
    #[test]
    fn compositor_backdrop_attached_with_args_when_bridge_present() {
        let bridge = recording_bridge();
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        runtime.set_bridge(bridge.clone());
        let region = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        let ok = runtime.set_compositor_backdrop(region, 12.0, NativeBackdrop::Acrylic);
        assert!(ok, "平台支持时应返回 true");
        let backdrops = bridge.backdrops.lock().unwrap();
        assert_eq!(backdrops.len(), 1, "背景意图应恰推送一次");
        assert_eq!(
            backdrops[0],
            (region, 12.0, NativeBackdrop::Acrylic),
            "推送参数应原样透传"
        );
    }

    /// E-M12f:无桥接 → 挂起意图,返回 `false`(当前未挂接)。
    #[test]
    fn compositor_backdrop_returns_false_without_bridge() {
        let bridge = recording_bridge();
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let region = Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert!(
            !runtime.set_compositor_backdrop(region, 8.0, NativeBackdrop::Mica),
            "无桥接时应返回 false"
        );
        assert!(
            bridge.backdrops.lock().unwrap().is_empty(),
            "无桥接不应有平台调用"
        );
    }

    /// E-M12f:桥接后置(set_bridge 在 set_compositor_backdrop 之后)→ 挂起意图补推恰一次。
    #[test]
    fn compositor_backdrop_flushed_on_late_bridge() {
        let bridge = recording_bridge();
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let region = Rect {
            x: 4.0,
            y: 4.0,
            width: 100.0,
            height: 40.0,
        };
        assert!(!runtime.set_compositor_backdrop(region, 6.0, NativeBackdrop::None));
        runtime.set_bridge(bridge.clone());
        let backdrops = bridge.backdrops.lock().unwrap();
        assert_eq!(backdrops.len(), 1, "挂起背景应补推恰一次");
        assert_eq!(backdrops[0], (region, 6.0, NativeBackdrop::None));
    }
    #[test]
    fn delivered_environment_signal_reaches_engine() {
        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        // 无窗口时信号应用成功(无处广播,预校验通过即成功)。
        runtime
            .deliver_environment_signal(forma_kernel::EnvironmentSignal::TextScaleChanged(1.5))
            .unwrap();
        let id = runtime.open(&window_spec()).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let root = engine.create_node();
        runtime.attach(id, engine, root).unwrap();
        runtime
            .deliver_environment_signal(forma_kernel::EnvironmentSignal::TextScaleChanged(2.0))
            .unwrap();
        assert_eq!(
            runtime
                .engine(id)
                .unwrap()
                .adaptive_environment()
                .text_scale,
            2.0
        );
        // 越界信号整体拒绝,任何窗口不动。
        assert!(
            runtime
                .deliver_environment_signal(forma_kernel::EnvironmentSignal::GlassOpacityChanged(
                    2.0
                ))
                .is_err()
        );
        assert_eq!(
            runtime
                .engine(id)
                .unwrap()
                .adaptive_environment()
                .glass_opacity,
            0.6
        );
    }

    #[test]
    fn present_uses_direct_scene_fast_path_and_falls_back_on_error() {
        struct DirectTarget {
            width: u16,
            height: u16,
            fail_scene: bool,
            scene_calls: usize,
            pixel_calls: usize,
        }
        impl PresentTarget for DirectTarget {
            fn size(&self, _window: WindowId) -> Option<Size<f32>> {
                Some(Size {
                    width: f32::from(self.width),
                    height: f32::from(self.height),
                })
            }
            fn supports_scene_direct(&self) -> bool {
                true
            }
            fn present_frame(
                &mut self,
                _window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                match frame {
                    PresentFrame::SceneDirect { damage, .. } => {
                        self.scene_calls += 1;
                        if self.fail_scene {
                            return Err(FormaError::CapabilityDenied {
                                extension: "gpu".into(),
                                reason: "device lost".into(),
                            });
                        }
                        if damage.is_empty() {
                            Ok(PresentOutcome::PresentedFull)
                        } else {
                            Ok(PresentOutcome::PresentedPartial {
                                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                            })
                        }
                    }
                    PresentFrame::CpuPixels { damage, .. } => {
                        self.pixel_calls += 1;
                        if damage.is_empty() {
                            Ok(PresentOutcome::PresentedFull)
                        } else {
                            Ok(PresentOutcome::PresentedPartial {
                                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                            })
                        }
                    }
                }
            }
        }

        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        engine.set_backend(Box::new(FilledBackend {
            frame: PixelBuffer {
                width: 480,
                height: 320,
                rgba: vec![255; 480 * 320 * 4],
            },
        }));
        let root = engine.create_node();
        engine
            .set_style(
                root,
                forma_layout::Style {
                    size: Size {
                        width: forma_layout::Dimension::length(480.0),
                        height: forma_layout::Dimension::length(320.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .unwrap();
        engine.set_color(root, [20, 40, 80, 255]);
        runtime.attach(id, engine, root).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();

        let mut target = DirectTarget {
            width: 480,
            height: 320,
            fail_scene: false,
            scene_calls: 0,
            pixel_calls: 0,
        };
        runtime.present(id, &mut target).unwrap();
        assert_eq!(target.scene_calls, 1);
        assert_eq!(target.pixel_calls, 0, "direct scene skips CPU pixel blit");

        // Trigger a dirty frame with failing direct scene -> seamless fallback to CPU present.
        target.fail_scene = true;
        runtime
            .engine_mut(id)
            .unwrap()
            .set_color(root, [80, 40, 20, 255]);
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        runtime.present(id, &mut target).unwrap();
        assert_eq!(target.scene_calls, 2);
        assert_eq!(target.pixel_calls, 1, "falls back cleanly to CPU present");
        let stats = runtime.window_present_stats(id).unwrap();
        assert_eq!(
            stats.frames, 2,
            "planner must count fallback frame only once"
        );
    }

    #[test]
    fn scene_direct_fallback_on_first_frame_decides_once_and_presents_full() {
        struct FailingFirstFrameDirectTarget {
            width: u16,
            height: u16,
            scene_calls: usize,
            pixel_calls: usize,
            last_pixel_damage_empty: Option<bool>,
        }
        impl PresentTarget for FailingFirstFrameDirectTarget {
            fn size(&self, _window: WindowId) -> Option<Size<f32>> {
                Some(Size {
                    width: f32::from(self.width),
                    height: f32::from(self.height),
                })
            }
            fn supports_scene_direct(&self) -> bool {
                true
            }
            fn present_frame(
                &mut self,
                _window: WindowId,
                frame: PresentFrame,
            ) -> Result<PresentOutcome, FormaError> {
                match frame {
                    PresentFrame::SceneDirect { .. } => {
                        self.scene_calls += 1;
                        Err(FormaError::CapabilityDenied {
                            extension: "gpu".into(),
                            reason: "device lost".into(),
                        })
                    }
                    PresentFrame::CpuPixels { damage, .. } => {
                        self.pixel_calls += 1;
                        self.last_pixel_damage_empty = Some(damage.is_empty());
                        if damage.is_empty() {
                            Ok(PresentOutcome::PresentedFull)
                        } else {
                            Ok(PresentOutcome::PresentedPartial {
                                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                            })
                        }
                    }
                }
            }
        }

        let mut runtime = ShellRuntime::new(crate::HeadlessShell::new());
        let id = runtime.open(&window_spec()).unwrap();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        engine.set_backend(Box::new(FilledBackend {
            frame: PixelBuffer {
                width: 480,
                height: 320,
                rgba: vec![255; 480 * 320 * 4],
            },
        }));
        let root = engine.create_node();
        runtime.attach(id, engine, root).unwrap();
        runtime
            .shell_mut()
            .push_event(ShellEvent::RedrawRequested { id });
        runtime.pump(&graph()).unwrap();
        assert!(
            runtime
                .engine(id)
                .unwrap()
                .last_report()
                .unwrap()
                .damage
                .is_empty(),
            "first frame has empty damage for empty scene"
        );

        let mut target = FailingFirstFrameDirectTarget {
            width: 480,
            height: 320,
            scene_calls: 0,
            pixel_calls: 0,
            last_pixel_damage_empty: None,
        };
        runtime.present(id, &mut target).unwrap();
        assert_eq!(target.scene_calls, 1);
        assert_eq!(
            target.pixel_calls, 1,
            "first-frame fallback must not be skipped"
        );
        assert_eq!(
            target.last_pixel_damage_empty,
            Some(true),
            "first-frame fallback must present Full"
        );
        let stats = runtime.window_present_stats(id).unwrap();
        assert_eq!(stats.frames, 1);
        assert_eq!(stats.full, 1);
        assert_eq!(stats.skipped, 0);
    }
}
